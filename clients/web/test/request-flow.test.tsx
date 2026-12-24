// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { WorkflowAssistantDto, WorkflowProposalDto } from "@termloop/contract/current";
import { approverLines, builders, heldReasons, proposedBuild, requestCounts, requestPart } from "../src/renderer/model/request-flow.js";
import { requestStanding } from "../src/renderer/model/request-model.js";
import { parseRoute, routeHref } from "../src/renderer/state/route.js";
import type { Request, RequestBuild, RequestFlow, RequestsPort } from "../src/renderer/state/requests.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { fixtureRequestFlows, fixtureRequests, fixtureRequestsPort } from "../src/renderer/transport/fixture/fixture-requests.js";
import { fixtureBuildProposal, fixtureWorkflow } from "../src/renderer/transport/fixture/fixture-workflow.js";
import { RequestPage } from "../src/renderer/ui/Request.js";
import { RequestsView } from "../src/renderer/ui/Requests.js";
import { WorkflowView } from "../src/renderer/ui/Workflow.js";

const NOW = Date.UTC(2026, 11, 22, 12, 0);
const SNAPSHOT = demoSnapshot(NOW);
const project = (id: string) => SNAPSHOT.projects.find((value) => value.project.id === id)!;
const ALL = fixtureRequests(NOW);
const request = (id: string) => ALL.find((value) => value.id === id)!;
const ON = fixtureRequestFlows().of("proj-payments");
const { build: BUILD, ...OFF } = ON;
const built = (build: Partial<RequestBuild>): Request => ({ ...request("req-reference"), build: { teamAgentName: "Code Fixer", baseBranch: "development", ...build } });

describe("the way of a request", () => {
  it("counts what is open at each step", () => {
    const { open, steps } = requestCounts(ALL);
    expect(open).toBe(8);
    expect(steps).toEqual({
      define: [{ part: "answer", count: 1 }, { part: "agent", count: 2 }, { part: "failed", count: 1 }],
      approve: [{ part: "approval", count: 1 }],
      build: [{ part: "building", count: 2 }, { part: "buildFailed", count: 1 }],
    });
  });

  it("ends with the approval unless the request builds", () => {
    expect(requestPart(request("req-export"))).toBeNull();
    expect(requestPart(built({}))).toBe("building");
    expect(requestPart(built({ waitReason: "tooManyOpen" }))).toBe("building");
    expect(requestPart(built({ state: "queued", waitReason: "projectLimit" }))).toBe("building");
    expect(requestPart(built({ state: "working" }))).toBe("building");
    for (const state of ["pushedAndOpened", "nothingToSubmit", "cancelled"] as const) {
      expect(requestPart(built({ state }))).toBeNull();
      expect(requestStanding(built({ state }), null).group).toBe("over");
    }
    expect(requestPart({ state: "dreaming" as Request["state"] })).toBeNull();
    // Before the approval nothing is being built yet.
    expect(requestPart(request("req-partial-refunds"))).toBe("approval");
  });

  it("names the approvers once when they are the same in every channel", () => {
    const flow = (...names: readonly string[][]): RequestFlow => ({ ...OFF, channels: names.map((approverNames, index) => ({ channelId: `C${index}`, channelName: `c${index}`, approverNames })) });
    expect(approverLines(flow(["Mira"], ["Mira"]))).toEqual([{ channels: null, who: "Mira or an admin" }]);
    expect(approverLines(flow(["Mira"], [], ["Mira"]))).toEqual([{ channels: "#c0, #c2", who: "Mira or an admin" }, { channels: "#c1", who: "An admin" }]);
    expect(approverLines(flow())).toEqual([{ channels: null, who: "An admin" }]);
  });

  it("still tells who builds earlier requests once Build is off", () => {
    expect(builders(ON, [])).toBe("Code Fixer");
    expect(builders(OFF, [])).toBeNull();
    expect(builders(OFF, [built({ state: "failed" }), built({ state: "pushedAndOpened", teamAgentName: "Other" })])).toBe("Code Fixer");
  });

  it("does not call a build under way that a person has to help first", () => {
    const held = built({ state: "queued", waitReason: "runEnvironmentMissing" });
    expect(requestPart(held)).toBe("buildHeld");
    expect(requestStanding(held, null)).toMatchObject({ group: "person", label: "Approved, but the build cannot start" });
    expect(heldReasons([held, held, built({ state: "queued", waitReason: "projectLimit" })])).toEqual([{ text: "This Project has no run environment turned on. An admin sets it up in the Project's settings.", remedy: "runEnvironment" }]);
  });

  it("tells what a proposal does to Build", () => {
    const after = { teamAgentId: "agent-other", teamAgentName: "Other", baseBranch: "main" };
    expect(proposedBuild({}, ON)).toBeNull();
    expect(proposedBuild({ requestFlow: { build: BUILD! } }, ON)).toBeNull();
    expect(proposedBuild({ requestFlow: {} }, OFF)).toBeNull();
    expect(proposedBuild({ requestFlow: {} }, ON)?.mark).toBe("removed");
    expect(proposedBuild({ requestFlow: {} }, null)?.mark).toBe("removed");
    expect(proposedBuild({ requestFlow: { build: after } }, OFF)?.mark).toBe("added");
    expect(proposedBuild({ requestFlow: { build: after } }, ON)).toMatchObject({ mark: "changed", before: { teamAgentName: "Code Fixer" }, build: { teamAgentName: "Other" } });
  });

  it("has a link for each number", () => {
    expect(routeHref({ view: "requests", projectId: "p", only: "buildFailed" })).toBe("#/projects/p/requests?only=buildFailed");
    expect(parseRoute("#/projects/p/requests?only=buildFailed")).toEqual({ view: "requests", projectId: "p", only: "buildFailed" });
    expect(parseRoute("#/projects/p/requests?only=nonsense")).toEqual({ view: "requests", projectId: "p" });
  });
});

describe("the pages", () => {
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
  type Shown = Readonly<{ admin?: boolean; port?: Partial<RequestsPort>; proposal?: WorkflowProposalDto; taskId?: string }>;
  const showFlow = async (projectId: string, { admin = true, port, proposal, taskId }: Shown = {}) => {
    const of = project(projectId);
    const flows = fixtureRequestFlows();
    const workflow = fixtureWorkflow({ admin, actor: { kind: "local" }, playbookOf: () => of.playbook, putPlaybook: () => {}, putAgents: () => {}, flows, now: () => NOW });
    const talk: WorkflowAssistantDto = { projectId, messages: [], ...(proposal ? { proposal } : {}) };
    const requests = { port: { ...fixtureRequestsPort(admin, () => NOW, flows), ...port }, slack: null, admin, connected: true };
    await act(async () => root.render(createElement(WorkflowView, { key: `${projectId}-${taskId}`, project: of, agents: SNAPSHOT.teamAgents!.agents, access: { port: { ...workflow, assistant: async () => ({ ok: true as const, value: talk }) }, admin, connected: true }, requests, taskId, now: NOW })));
    await pass(300);
  };
  const texts = (selector: string) => [...host.querySelectorAll(selector)].map((value) => value.textContent);
  const cards = () => texts(".lines-section + section.line .line-card.plain h4");

  it("show requests over the lines, each number a link to what it counts", async () => {
    for (const admin of [true, false]) {
      await showFlow("proj-payments", { admin });
      expect(texts(".lines-section")).toEqual(["Requests 8 open", expect.stringMatching(/^Pull requests \d+ open$/)]);
      expect(host.querySelector(".line-event h3")!.textContent).toBe("#payments-ideas, #payments-leads");
      expect(cards()).toEqual(["Define", "Approve", "Build"]);
      expect([...host.querySelectorAll(".line-answer a")].map((link) => link.getAttribute("href")!.split("=")[1])).toEqual(["answer", "agent", "failed", "approval", "building", "buildFailed"]);
      expect(host.textContent).toContain("Code Fixer, from development");
      expect(texts(".line-on")).toEqual(["Its pull request goes on below"]);
    }
  });

  it("end with the approval while Build is off", async () => {
    await showFlow("proj-storefront");
    expect(cards()).toEqual(["Define", "Approve"]);
    expect(host.querySelector(".line-on")).toBeNull();
  });

  it("are as before without a channel and requests, on an older server, and following one change", async () => {
    await showFlow("proj-mobile");
    expect(host.querySelector(".workflow")).not.toBeNull();
    expect(host.querySelector(".lines-section")).toBeNull();
    await showFlow("proj-payments", { port: { flow: async () => ({ ok: false, message: "older" }) } });
    expect(host.querySelector(".lines-section")).toBeNull();
    expect(host.querySelector(".access-error")).toBeNull();
    await showFlow("proj-payments", { taskId: project("proj-payments").tasks[0]!.id });
    expect(host.querySelector(".lines-section")).toBeNull();
  });

  it("keep showing open requests once no channel is linked", async () => {
    await showFlow("proj-payments", { port: { flow: async () => ({ ok: true, value: { ...OFF, channels: [] } }) } });
    expect(host.textContent).toContain("No channel is linked any more");
    expect(cards()).toEqual(["Define", "Approve", "Build"]);
    expect(host.textContent).toContain("Turned off for new requests");
  });

  it("say what a proposal does to requests before it is applied", async () => {
    await showFlow("proj-storefront", { proposal: fixtureBuildProposal(true) });
    expect(texts(".proposal-attention li")).toEqual(["New requests are built once a person approves them: Code Fixer writes the code from main, and TermLoop opens a pull request, which it never merges. Requests made before stay as they are."]);
    expect(texts(".proposal-changes li")).toEqual([expect.stringMatching(/Added.*Build after the approval.*Code Fixer.*main/)]);
    expect(host.querySelector(".line-card.is-added h4")!.textContent).toBe("Build");
    await act(async () => [...host.querySelectorAll("button")].find((value) => value.textContent === "Current")!.click());
    expect(cards()).toEqual(["Define", "Approve"]);
    await showFlow("proj-payments", { proposal: { ...fixtureBuildProposal(false), movedOn: true } });
    expect(host.querySelector(".proposal-attention")!.textContent).toContain("nothing is built from them");
    expect(texts(".proposal button")).not.toContain("Apply");
  });

  const access = (admin: boolean, port: Partial<RequestsPort> = {}) => ({ port: { ...fixtureRequestsPort(admin, () => NOW), ...port }, slack: null, admin, connected: true });
  const showOne = async (value: Request, admin = true, port: Partial<RequestsPort> = {}) => {
    await act(async () => root.render(createElement(RequestPage, { key: JSON.stringify(value.build), project: project("proj-payments"), requestId: value.id, access: access(admin, { get: async () => ({ ok: true, value }), ...port }), changed: 0, now: NOW })));
    await pass(300);
  };
  const button = (text: string) => [...host.querySelectorAll("button")].find((value) => value.textContent === text);

  it("list only what a number counted", async () => {
    await act(async () => root.render(createElement(RequestsView, { project: project("proj-payments"), access: access(true), changed: 0, only: "building", now: NOW })));
    await pass(300);
    expect(texts(".request-row .row-title")).toEqual(["Show the bank reference on payouts", "Say when a payout moves because of a bank holiday"]);
    expect(host.querySelector(".requests-only a")!.getAttribute("href")).toBe("#/projects/proj-payments/requests");
  });

  it("say that an approval also builds, only where it does", async () => {
    const waiting = request("req-partial-refunds");
    await showOne(waiting);
    await act(async () => button("Approve and build")!.click());
    expect(host.querySelector(".request-decide p")!.textContent).toContain("Code Fixer then writes the code from development");
    expect(button("Yes, approve and build")).toBeDefined();
    const { build: _build, ...plain } = waiting;
    await showOne(plain);
    expect(button("Approve")).toBeDefined();
    expect(host.textContent).not.toContain("Builder");
  });

  it("tell how the build stands, and let an admin try again", async () => {
    const standing = () => host.querySelector(".detail-head")!.textContent;
    await showOne(built({ waitReason: "tooManyOpen" }));
    expect(standing()).toContain("too much work waiting");
    await showOne(built({ state: "pushedAndOpened", workId: "w1", pullRequestNumber: 7, pullRequestUrl: "https://github.com/acme/payments-api/pull/7" }));
    expect(host.querySelector(".request-standing a")!.getAttribute("href")).toBe("https://github.com/acme/payments-api/pull/7");
    expect(button("Try again")).toBeUndefined();
    await showOne(built({ state: "pushedAndOpened", pullRequestNumber: 7, pullRequestUrl: "javascript:alert(1)" }));
    expect(host.querySelector(".request-standing a")).toBeNull();
    const failed = built({ state: "failed", failure: "timedOut", workId: "w1" });
    await showOne(failed, false);
    expect(standing()).toContain("It ran out of time.");
    expect(button("Try again")).toBeUndefined();
    const retry = vi.fn(async () => ({ ok: true as const, value: built({ state: "queued", workId: "w2" }) }));
    await act(async () => root.unmount());
    root = createRoot(host);
    await showOne(failed, true, { retry });
    await act(async () => button("Try again")!.click());
    expect(retry).toHaveBeenCalledWith(failed.id);
    expect(standing()).toContain("waits to be built");
  });
});
