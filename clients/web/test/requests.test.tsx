// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { READ_ONLY_METHODS, TermLoopControlError } from "@termloop/contract/current";
import type { ControlConnection } from "../src/renderer/access/access-connection.js";
import { requestFailure, requestGroups, requestStanding } from "../src/renderer/model/request-model.js";
import type { ConnectionIdentity } from "../src/renderer/state/decision.js";
import { changeTextProblem, type Request, type RequestsPort } from "../src/renderer/state/requests.js";
import type { SlackStatus } from "../src/renderer/state/slack.js";
import { daemonRequests, REQUEST_ADMIN_METHODS, REQUEST_READ_METHODS, requestAllowed } from "../src/renderer/transport/daemon/requests.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { fixtureRequests, fixtureRequestsPort } from "../src/renderer/transport/fixture/fixture-requests.js";
import { FIXTURE_SLACK, fixtureSlack } from "../src/renderer/transport/fixture/fixture-slack.js";
import { RequestPage } from "../src/renderer/ui/Request.js";
import { RequestsView } from "../src/renderer/ui/Requests.js";

const NOW = Date.UTC(2026, 11, 22, 12, 0);
const SNAPSHOT = demoSnapshot(NOW);
const project = (id: string) => SNAPSHOT.projects.find((value) => value.project.id === id)!;
const ALL = fixtureRequests(NOW);
const request = (id: string) => ALL.find((value) => value.id === id)!;
const WAITING = request("req-partial-refunds");
const ADMIN: ConnectionIdentity = { origin: "device", scope: "full", device: { deviceId: "a".repeat(32), deviceName: "Dana" } };
const VIEWER: ConnectionIdentity = { origin: "device", scope: "readOnly", device: { deviceId: "b".repeat(32), deviceName: "Laptop" } };

describe("the request methods", () => {
  it("let a viewer read and only a full-scope connection decide", () => {
    for (const method of REQUEST_READ_METHODS) {
      expect(READ_ONLY_METHODS as readonly string[]).toContain(method);
      expect(requestAllowed(method, "readOnly", VIEWER)).toBe(true);
    }
    for (const method of REQUEST_ADMIN_METHODS) {
      expect(READ_ONLY_METHODS as readonly string[]).not.toContain(method);
      expect(requestAllowed(method, "full", ADMIN)).toBe(true);
      for (const [scope, identity] of [["readOnly", ADMIN], ["full", VIEWER], ["full", null]] as const) expect(requestAllowed(method, scope, identity)).toBe(false);
    }
  });

  it("name the definition that was read, and tell a refusal from an answer", async () => {
    const call = vi.fn(async (): Promise<unknown> => ({ request: WAITING }));
    const requests = daemonRequests(() => ({ connection: { scope: "full", call } as unknown as ControlConnection, identity: ADMIN }));
    expect(await requests.decide("r1", "d1", "approve")).toEqual({ ok: true, value: WAITING });
    expect(call).toHaveBeenLastCalledWith("request.decide", { requestId: "r1", definitionId: "d1", decision: "approve" });
    await requests.decide("r1", "d1", "change", " More detail ");
    expect(call).toHaveBeenLastCalledWith("request.decide", { requestId: "r1", definitionId: "d1", decision: "change", text: "More detail" });
    call.mockResolvedValue({ request: WAITING, refusal: "definitionReplaced" });
    expect(await requests.decide("r1", "d1", "approve")).toEqual({ ok: false, message: expect.stringContaining("new definition"), standing: WAITING });
    for (const refusal of ["notOpen", "busy", "agentUnavailable", "someday", undefined]) {
      call.mockResolvedValue({ refusal });
      expect(await requests.cancel("r1")).toEqual({ ok: false, message: expect.any(String) });
    }
    call.mockRejectedValue(new TermLoopControlError("no such method", "methodNotFound", undefined));
    expect(await requests.list("p1")).toEqual({ ok: false, message: "This server runs an older version without requests." });
  });
});

describe("where a request stands", () => {
  const people = (count: number) => Array.from({ length: count }, (_, index) => ({ id: `U${index}`, name: `P${index}` }));
  it("says for whom it waits", () => {
    expect(requestStanding(request("req-reminders"), null).label).toBe("Waits for an answer from Dana Kessler");
    expect(requestStanding(WAITING, null).label).toBe("Waits for approval by an admin");
    expect(requestStanding(WAITING, people(1)).label).toBe("Waits for approval by P0 or an admin");
    expect(requestStanding(WAITING, people(2)).label).toBe("Waits for approval by P0, P1 or an admin");
    expect(requestStanding(WAITING, people(9)).label).toBe("Waits for approval by P0, P1 or 8 others");
  });

  it("puts what waits for a person first and survives an unknown state", () => {
    const odd = { ...WAITING, state: "dreaming" } as unknown as Request;
    const groups = requestGroups([odd, ...ALL].map((value) => ({ value, standing: requestStanding(value, null) })));
    expect(groups.map((group) => [group.id, group.requests.length])).toEqual([["person", 4], ["agent", 5], ["over", 3]]);
    expect(requestFailure({ ...odd, failure: "solarFlare" } as unknown as Request)).toBe("The agent could not finish.");
  });

  it("wants words for a change", () => {
    expect(changeTextProblem("  ")).not.toBeNull();
    expect(changeTextProblem("é".repeat(2_049))).not.toBeNull();
    expect(changeTextProblem("Cover refunds")).toBeNull();
  });
});

describe("the request pages", () => {
  let host: HTMLElement;
  let root: Root;
  beforeEach(() => {
    vi.useFakeTimers();
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    host = document.body.appendChild(document.createElement("div"));
    root = createRoot(host);
  });
  afterEach(async () => {
    await act(async () => root.unmount());
    host.remove();
    vi.useRealTimers();
  });

  const pass = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
  type Shown = Readonly<{ admin?: boolean; port?: Partial<RequestsPort>; slack?: SlackStatus }>;
  const accessOf = ({ admin = true, port, slack = FIXTURE_SLACK }: Shown) => ({ port: { ...fixtureRequestsPort(admin, () => NOW), ...port }, slack: fixtureSlack(admin, () => NOW, slack), admin, connected: true });
  const showList = async (projectId: string, shown: Shown = {}) => {
    await act(async () => root.render(createElement(RequestsView, { key: projectId, project: project(projectId), access: accessOf(shown), changed: 0, now: NOW })));
    await pass(300);
  };
  const showOne = async (requestId: string, shown: Shown = {}) => {
    const access = accessOf(shown);
    await act(async () => root.render(createElement(RequestPage, { key: requestId, project: project("proj-payments"), requestId, access, changed: 0, now: NOW })));
    await pass(300);
    return access.port;
  };
  const buttons = () => [...host.querySelectorAll("button")];
  const click = async (text: string) => { await act(async () => buttons().find((entry) => entry.textContent === text)!.click()); await pass(300); };
  const reads = (...answers: readonly Request[]) => {
    let at = 0;
    return vi.fn(async () => ({ ok: true as const, value: answers[Math.min(at++, answers.length - 1)]! }));
  };

  it("lists a Project's requests, and says how to start one where there is none", async () => {
    await showList("proj-payments");
    expect([...host.querySelectorAll(".group-head h3")].map((head) => head.textContent)).toEqual(["Waiting for a person", "With the agent", "Finished"]);
    expect(host.textContent).toContain("Approval by Mira Okafor, Sam Ortiz or an admin");
    await showList("proj-storefront");
    expect(host.textContent).toContain("Mention @termloop in #storefront with an idea to start one.");
    await showList("proj-mobile");
    expect(host.querySelector(".state-panel a")!.getAttribute("href")).toBe("#/slack");
    await showList("proj-infra", { slack: { ...FIXTURE_SLACK, state: "notConnected", links: [] } });
    expect(host.querySelector(".state-panel a")!.textContent).toBe("Connect Slack");
    await showList("proj-billing", { admin: false });
    expect(host.querySelector(".state-panel a")).toBeNull();
  });

  it("finds the approvers by the channel's id, never by its name", async () => {
    const { channelId, ...source } = WAITING.source;
    expect(channelId).toBe("C0IDEAS");
    await showOne(WAITING.id, { port: { get: reads({ ...WAITING, source: { ...source, channelId: "C0IDEAS", channelName: "renamed" } }) } });
    expect(host.querySelector(".request-standing")!.textContent).toBe("Waits for approval by Mira Okafor, Sam Ortiz or an admin");
    await act(async () => root.unmount());
    root = createRoot(host);
    await showOne(WAITING.id, { port: { get: reads({ ...WAITING, source }) } });
    expect(host.querySelector(".request-standing")!.textContent).toBe("Waits for approval by an admin");
  });

  it("shows an older server's answer instead of a list", async () => {
    await showList("proj-payments", { port: { list: async () => ({ ok: false, message: "This server runs an older version without requests." }) } });
    expect(host.querySelector("[role=alert]")!.textContent).toBe("This server runs an older version without requests.");
  });

  it("approves exactly the definition on screen, after a second yes", async () => {
    const port = await showOne(WAITING.id);
    const decide = vi.spyOn(port, "decide");
    await click("Approve and build");
    expect(decide).not.toHaveBeenCalled();
    await click("Yes, approve and build");
    expect(decide).toHaveBeenCalledExactlyOnceWith(WAITING.id, "def-partial-2", "approve", undefined);
    expect(host.textContent).toContain("Approved by Ayşe Demir (admin)");
    expect(buttons().map((entry) => entry.textContent)).toEqual([]);
  });

  it("takes the yes back when the agent replaced the definition meanwhile", async () => {
    const replaced: Request = { ...WAITING, definition: { ...WAITING.definition!, id: "def-partial-3", goal: "Something else" } };
    await showOne(WAITING.id, { port: { get: reads(WAITING, replaced) } });
    await click("Approve and build");
    expect(host.textContent).toContain("Yes, approve and build");
    await pass(15_000);
    expect(host.textContent).toContain("Something else");
    expect(host.textContent).not.toContain("Yes, approve and build");
    expect(host.textContent).toContain("while you were deciding");
  });

  it("asks for a change with text, and keeps the text when the server refuses", async () => {
    const decide = vi.fn<RequestsPort["decide"]>(async () => ({ ok: false, message: "The agent is working on this request." }));
    await showOne(WAITING.id, { port: { decide } });
    await click("Ask for a change");
    await click("Ask the agent");
    expect(decide).not.toHaveBeenCalled();
    const box = host.querySelector("textarea")!;
    await act(async () => { Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(box, "Cover fees"); box.dispatchEvent(new Event("input", { bubbles: true })); });
    await click("Ask the agent");
    expect(decide).toHaveBeenCalledExactlyOnceWith(WAITING.id, "def-partial-2", "change", "Cover fees");
    expect(host.querySelector("textarea")!.value).toBe("Cover fees");
    expect(host.textContent).toContain("The agent is working on this request.");
  });

  it("cancels after a second yes and tries again only after a failure", async () => {
    await showOne("req-reminders");
    expect(host.textContent).not.toContain("Try again");
    await click("Cancel request");
    await click("Yes, cancel it");
    expect(host.querySelector(".request-standing")!.textContent).toContain("Cancelled");
    const port = await showOne("req-webhook");
    const retry = vi.spyOn(port, "retry");
    expect(host.textContent).toContain("The usage limit of the agent's account was reached.");
    await click("Try again");
    expect(retry).toHaveBeenCalledOnce();
    expect(host.querySelector(".request-standing")!.textContent).toContain("Waits for the agent");
  });

  it("offers a viewer everything to read and nothing to do", async () => {
    for (const { id } of ALL) {
      await showOne(id, { admin: false });
      expect(host.querySelector("#request-title")).not.toBeNull();
      expect(buttons()).toHaveLength(0);
    }
  });

  it("shows text from outside as text and links only slack.com", async () => {
    const hostile = "<img src=x onerror=alert(1)> [x](https://evil.example) \u202Egnp";
    const odd = {
      ...WAITING, title: hostile, source: { ...WAITING.source, channelName: hostile, permalink: "https://acme.slack.com.evil.example/x" },
      messages: [{ ...WAITING.messages[0]!, text: hostile }, { ...WAITING.messages[1]!, author: { kind: "robot" }, questions: [hostile], delivery: "teleported" }],
      definition: { ...WAITING.definition!, goal: hostile, acceptanceCriteria: [hostile], state: "folded" },
    } as unknown as Request;
    await showOne(WAITING.id, { port: { get: reads(odd) } });
    expect(host.querySelector("img")).toBeNull();
    expect(host.textContent).not.toContain("\u202E");
    expect([...host.querySelectorAll("a")].map((link) => link.getAttribute("href")).filter((href) => !href?.startsWith("#/"))).toEqual([]);
    expect(host.textContent).not.toContain("Approve");
    await showOne("req-reminders");
    expect(host.querySelector("a[href^='https://acme.slack.com/']")!.getAttribute("rel")).toBe("noopener noreferrer nofollow");
  });

  it("reads again by itself, and keeps what is shown when a read fails", async () => {
    const [working, asking] = [request("req-statement"), { ...request("req-statement"), state: "waitingForPerson" } as Request];
    const get = vi.fn<RequestsPort["get"]>().mockResolvedValueOnce({ ok: true, value: working }).mockResolvedValueOnce({ ok: false, message: "The server did not answer." }).mockResolvedValue({ ok: true, value: asking });
    await showOne("req-statement", { port: { get } });
    await pass(4_000);
    expect(host.textContent).toContain("Agent at work");
    await pass(4_000);
    expect(host.textContent).toContain("Waits for an answer from Dana Kessler");
  });
});
