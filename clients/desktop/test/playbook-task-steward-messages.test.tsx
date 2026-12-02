// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { CompanionMessageDto } from "@termloop/contract/current";
import type { Task } from "../src/renderer/model.js";
import { AssistantTaskRow, type PlaybookTaskStewardFeed } from "../src/renderer/ui/AssistantTaskRows.js";
import {
  STEWARD_MESSAGE_FRESH_MS, stewardMessagesByTask, useStewardMessagesSeen,
} from "../src/renderer/ui/PlaybookTaskStewardMessages.js";

const NOW = 10 * STEWARD_MESSAGE_FRESH_MS;
function message(
  sequence: number, kind: CompanionMessageDto["kind"], content: string,
  refs?: CompanionMessageDto["refs"], author: CompanionMessageDto["author"] = "steward", createdAtEpochMs = NOW - 1000,
): CompanionMessageDto {
  return { id: `m${sequence}`, projectId: "p", sequence, author, kind, content, createdAtEpochMs, ...(refs ? { refs } : {}) };
}

it("groups Steward messages by Task reference and finding, newest first, folding repeats", () => {
  const byTask = stewardMessagesByTask([
    message(1, "update", "Waiting at Live in production.", { taskId: "t1" }),
    message(2, "update", "Waiting at Live in production.", { taskId: "t1" }),
    message(3, "problem", "Jira estimate missing.", { routineFindingIds: ["f1"] }),
    message(4, "reply", "Thanks", { taskId: "t1" }, "user"),
    message(5, "update", "Unrelated project note."),
    message(6, "action", "Dismissed finding: DLQ is waiting at “Live in production”.", { taskId: "t1" }),
    message(7, "action", "Dismissed a finding.", { taskId: "t3" }),
  ], (findingId) => findingId === "f1" ? ["t1", "t2"] : []);
  expect(byTask.get("t1")!.map((entry) => [entry.message.id, entry.repeats])).toEqual([["m3", 1], ["m2", 2]]);
  expect(byTask.get("t2")!.map((entry) => entry.message.id)).toEqual(["m3"]);
  expect(byTask.size).toBe(2);
});

let host: HTMLDivElement;
let root: Root;
const task = { id: "t1", title: "Fix search", status: "open" } as Task;
const openSteward = vi.fn();
beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  host = document.createElement("div"); document.body.append(host); root = createRoot(host);
  openSteward.mockReset();
});
afterEach(async () => {
  await act(async () => root.unmount()); host.remove();
  delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT;
});

function Row(props: { transcript: CompanionMessageDto[] }) {
  const seen = useStewardMessagesSeen("p", props.transcript, () => NOW);
  const feed: PlaybookTaskStewardFeed = { byTask: stewardMessagesByTask(props.transcript, () => []), transcript: props.transcript, seen };
  return <AssistantTaskRow task={task} processingTaskIds={[]} openTask={() => undefined} stewardFeed={feed} openSteward={openSteward} />;
}
const toggle = () => host.querySelector<HTMLButtonElement>(".playbook-steward-toggle");

it("lights up for recent Task messages, opens them in place, and clears once read", async () => {
  const old = message(1, "update", "Merged to master last week.", { taskId: "t1" }, "steward", NOW - 2 * STEWARD_MESSAGE_FRESH_MS);
  const fresh = message(2, "problem", "Jira estimate missing.", { taskId: "t1" });
  await act(async () => root.render(<Row transcript={[old, fresh]} />));
  expect(toggle()!.classList.contains("unread")).toBe(true);
  expect(toggle()!.getAttribute("aria-label")).toBe("1 new Steward message for Fix search");
  expect(host.textContent).not.toContain("Jira estimate missing.");

  await act(async () => toggle()!.click());
  expect(toggle()!.classList.contains("unread")).toBe(false);
  const text = host.querySelector(".playbook-task-steward")!.textContent;
  expect(text).toContain("Jira estimate missing.");
  expect(text).toContain("Evidence problem");
  expect(text).toContain("Merged to master last week.");
  await act(async () => [...host.querySelectorAll("button")].find((value) => value.textContent === "Open Steward")!.click());
  expect(openSteward).toHaveBeenCalledOnce();

  await act(async () => root.render(<Row transcript={[old, fresh, message(3, "update", "Moved to Ready.", { taskId: "t1" })]} />));
  expect(toggle()!.getAttribute("aria-label")).toBe("1 new Steward message for Fix search");
});

it("shows nothing for a Task the Steward never mentioned", async () => {
  await act(async () => root.render(<Row transcript={[message(1, "update", "Other.", { taskId: "t9" })]} />));
  expect(toggle()).toBeNull();
});
