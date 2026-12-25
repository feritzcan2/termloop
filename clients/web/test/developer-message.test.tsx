// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PlaybookStepActionDto } from "@termloop/contract/current";
import { projectChanges } from "../src/renderer/model/change-model.js";
import { contactWords, messagesDevelopers, messagesSent, recipientWords, sentTo } from "../src/renderer/model/developer-message.js";
import { sideActions } from "../src/renderer/model/flow-actions.js";
import { lineCounts } from "../src/renderer/model/line-changes.js";
import { attentionLabel, proposalAttention } from "../src/renderer/model/workflow-proposal.js";
import { ProjectionStore } from "../src/renderer/state/projection-store.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { createFixtureTransport } from "../src/renderer/transport/fixture/fixture-transport.js";
import { App } from "../src/renderer/ui/App.js";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = Date.UTC(2026, 11, 24, 12, 0);
const SNAPSHOT = demoSnapshot(NOW);
const ORDERS = SNAPSHOT.projects.find((value) => value.project.id === "proj-orders")!;
const SLACK = "mcp__claude_ai_Slack__send_message";
const message = (more: Partial<PlaybookStepActionDto> = {}): PlaybookStepActionDto => ({ kind: "agent", name: "Message the developer", recipient: "developer", tools: [SLACK], ...more });

describe("a message to the developer", () => {
  it("says whom it goes to and through what", () => {
    expect(recipientWords(message())).toBe("whoever opened the pull request, via Slack");
    expect(recipientWords(message({ tools: [], repository: true }))).toBe("whoever opened the pull request, on the pull request");
    expect(recipientWords(message({ tools: [], outsideServices: ["Team Chat"] }))).toBe("whoever opened the pull request, via Team Chat");
    expect(sentTo({ sentTo: { login: "dana", service: "GitHub" } })).toEqual({ name: "dana", where: "on the pull request" });
    expect(sentTo({})).toBeNull();
    expect(contactWords([{ service: "slack", name: "Dana Kaya", source: "found" }])).toBe("Slack: Dana Kaya");
    expect(contactWords(undefined)).toBe("");
  });

  it("has its own card, named when the server sent no name", () => {
    const { name: _name, ...unnamed } = message();
    const step = { ...ORDERS.playbook!.milestones[0]!, onYesActions: [unnamed] };
    expect(sideActions(step, "yes", null, [])).toMatchObject([{ title: "Message the developer", who: "Default agent", continues: null, recipient: "To the PR author, via Slack", recipientTitle: "whoever opened the pull request, via Slack", tools: [] }]);
    expect(messagesDevelopers(ORDERS.playbook)).toBe(true);
    expect(messagesDevelopers(null)).toBe(false);
  });

  it("is counted as sent, with the same messages behind the number", () => {
    const changes = projectChanges(ORDERS);
    expect(lineCounts(changes).actions.get("merged-dev:yes:agent")).toEqual([{ text: "3 sent", sent: true }, { text: "1 technical error", tone: "error" }]);
    const sent = messagesSent(changes, "merged-dev", "yes", { kind: null });
    expect(sent.map(({ to, taskId }) => [to.name, taskId])).toEqual([["Mira Koch", "task-orders-limit"], ["Devon Reyes", "task-orders-index"], ["Devon Reyes", "task-orders-refund"]]);
  });

  it("is told in a proposal with the service it goes through", () => {
    const playbook = ORDERS.playbook!;
    const { milestones, ...rest } = playbook;
    const steps = milestones.map(({ routineId: _routineId, ...step }) => ({ ...step, onYesActions: [message()], onNoActions: [] }));
    const proposal = { id: "p", title: "Tell them", state: "open" as const, movedOn: false, attention: [], content: { workflow: { name: rest.activePipelineName, maxStepEntries: null, changePath: null, steps: steps.slice(0, 1) } } };
    expect(proposalAttention(proposal, null).map(attentionLabel)).toEqual(['Writes to whoever opened the pull request, via Slack, when "PR review" is answered yes.']);
  });
});

describe("on the pages", () => {
  let host: HTMLElement;
  let root: Root | null = null;
  const settle = () => act(async () => { await vi.advanceTimersByTimeAsync(1_000); });
  const main = () => host.querySelector("main")!;
  async function open(scenario: "admin" | "viewer", hash: string) {
    window.history.replaceState(null, "", hash);
    const store = new ProjectionStore(createFixtureTransport({ scenario }));
    host = document.body.appendChild(document.createElement("div"));
    root = createRoot(host);
    act(() => { store.start(); root!.render(createElement(App, { source: store })); });
    await settle();
  }
  const type = (input: HTMLInputElement, value: string) => act(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  const row = (login: string) => [...main().querySelectorAll<HTMLElement>(".developer-rows > li")].find((value) => value.textContent!.startsWith(login))!;
  const press = (within: Element, name: string) => act(() => [...within.querySelectorAll("button")].find((value) => value.textContent === name)!.click());

  beforeEach(() => {
    vi.useFakeTimers({ now: NOW });
    window.matchMedia ??= (() => ({ matches: false, addEventListener() {}, removeEventListener() {} })) as never;
  });
  afterEach(() => { act(() => root?.unmount()); root = null; host.remove(); vi.useRealTimers(); });

  it("opens the list of messages from the card", async () => {
    await open("viewer", "#/projects/proj-orders/workflow");
    const card = [...main().querySelectorAll(".line-act")].find((value) => value.querySelector("h4")!.textContent === "Message the developer")!;
    // Its agent first, as on a step; then whom it writes to.
    const step = [...main().querySelectorAll(".line-card")].find((value) => value.querySelector("h4")!.textContent === "PR review")!;
    expect(card.querySelector(".line-who span:not(.face)")!.textContent).toBe(step.querySelector(".line-who span:not(.face)")!.textContent);
    expect(card.querySelector(".face")!.className).toBe(step.querySelector(".face")!.className);
    const under = [...card.querySelectorAll<HTMLElement>(".line-under:not(.line-reach)")];
    expect(under.map((value) => value.textContent)).toEqual(['continues from "PR review"', "To the PR author, via Slack"]);
    expect(under[1]!.title).toBe("whoever opened the pull request, via Slack");
    press(card, "3 sent");
    const list = main().querySelector(".workflow-side")!;
    expect(list.querySelectorAll("li")).toHaveLength(3);
    expect(list.querySelector("li")!.textContent).toMatch(/^Mira Koch in Slack.*Limit order size per customer1\dm ago$/);
  });

  it("says on the change whom it was sent to", async () => {
    await open("viewer", "#/projects/proj-orders/changes/task-orders-limit");
    expect(main().textContent).toContain("Sent to Mira Koch in Slack");
  });

  it("shows contacts to everyone, and lets an admin set and clear one", async () => {
    await open("viewer", "#/projects/proj-catalog/developers");
    expect(row("Dana-K").textContent).toContain("Slack: Dana Kaya");
    expect(row("lea").textContent).not.toContain("Slack");
    expect(main().querySelector(".developer-known button")).toBeNull();
    act(() => root!.unmount());
    host.remove();
    await open("admin", "#/projects/proj-catalog/developers");
    expect(row("renovate[bot]").querySelector(".developer-known")).toBeNull();
    press(main(), "Edit contacts");
    expect(main().querySelector(".developer-rows.contacts")).not.toBeNull();
    press(main(), "Done");
    press(row("lea"), "Add contact");
    type(row("lea").querySelector<HTMLInputElement>('form input[id$="name"]')!, "Lea Moreau");
    press(row("lea"), "Save");
    await settle();
    expect(row("lea").querySelector("form")).toBeNull();
    expect(row("lea").textContent).toContain("Slack: Lea Moreau");
    press(row("lea"), "Change");
    press(row("lea"), "Remove");
    await settle();
    expect(row("lea").textContent).not.toContain("Slack");
  });

  it("lists who gets messages where agents work for everyone, without switches", async () => {
    await open("admin", "#/projects/proj-orders/developers");
    expect(row("mira-k").textContent).toContain("Slack: Mira Koch");
    expect(row("mira-k").textContent).not.toMatch(/On$|Off$/);
    expect(main().querySelector('[role="switch"]')).toBeNull();
  });
});
