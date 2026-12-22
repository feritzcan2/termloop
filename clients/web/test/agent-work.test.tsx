import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { TermLoopControlError, type AgentWorkDto } from "@termloop/contract/current";
import type { ControlConnection } from "../src/renderer/access/access-connection.js";
import { projectRepository, trackedBranches, workView } from "../src/renderer/model/work-model.js";
import { workDraftProblem, type WorkDraft } from "../src/renderer/state/agent-work.js";
import type { ConnectionIdentity } from "../src/renderer/state/decision.js";
import type { TeamsProjectSnapshot, TeamsSnapshot } from "../src/renderer/state/teams-snapshot.js";
import { agentWorkAllowed, daemonAgentWork } from "../src/renderer/transport/daemon/agent-work.js";
import { fixtureAgentWork, fixtureWork } from "../src/renderer/transport/fixture/fixture-agent-work.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { createFixtureTransport } from "../src/renderer/transport/fixture/fixture-transport.js";
import { NewWork, WorkList } from "../src/renderer/ui/AgentWork.js";
import { ControlFailure } from "./fake-access-server.js";

const NOW = Date.UTC(2026, 11, 22);
const ADMIN: ConnectionIdentity = { origin: "device", scope: "full", device: { deviceId: "a".repeat(32), deviceName: "Ayşe" } };
const VIEWER: ConnectionIdentity = { origin: "device", scope: "readOnly", device: { deviceId: "b".repeat(32), deviceName: "Laptop" } };
const SNAPSHOT: TeamsSnapshot = demoSnapshot(NOW);
const PAYMENTS = SNAPSHOT.projects.find((project) => project.project.id === "proj-payments") as TeamsProjectSnapshot;
const [WORKING, OPENED] = fixtureWork("proj-payments", NOW) as [AgentWorkDto, AgentWorkDto];
const DRAFT: WorkDraft = { projectId: "proj-payments", baseBranch: "development", title: "Do it", instructions: "All of it.", teamAgentId: "agent-code-fixer" };
const port = fixtureAgentWork(true, () => "Code Fixer");

function list(work: readonly AgentWorkDto[], admin: boolean, project = PAYMENTS): string {
  return renderToStaticMarkup(createElement(WorkList, { work: work.map((value) => workView(value, project)), now: NOW, port: admin ? port : null, connected: true, onChanged: () => undefined }));
}

function form(snapshot: TeamsSnapshot): string {
  return renderToStaticMarkup(createElement(NewWork, { snapshot, port, connected: true, onStarted: () => undefined }));
}

function daemon(identity: ConnectionIdentity, answer: (method: string) => unknown) {
  const sent: { method: string; params: unknown }[] = [];
  const connection = {
    scope: identity.scope,
    call: async (method: string, params: unknown) => {
      sent.push({ method, params });
      const value = answer(method);
      if (value instanceof ControlFailure) throw new TermLoopControlError(value.message, value.code, undefined);
      return value;
    },
  } as unknown as ControlConnection;
  return { work: daemonAgentWork(() => ({ connection, identity })), sent };
}

describe("the work model", () => {
  it("says what a request is doing, who asked and what its commands did", () => {
    const view = workView(WORKING, PAYMENTS);
    expect(view).toMatchObject({ label: "Working", tone: "evaluating", agentName: "Code Fixer", baseBranch: "development", commands: "Ran 4 commands, 1 failed, last exit 0", cancellable: "working", pullRequest: null });
    expect(view.askedBy).toMatch(/, through the dashboard$/);
  });

  it("says why a request waits or failed, and never offers to cancel one that is over", () => {
    expect(workView({ ...WORKING, state: "queued", waitReason: "githubAppPullRequestsRead" }, PAYMENTS).detail).toContain("may not open pull requests");
    expect(workView({ ...WORKING, state: "queued" }, PAYMENTS).detail).toBe("It starts soon.");
    const failed = workView({ ...WORKING, state: "failed", failure: "branchRefused", detail: "ref\u202e exists" }, PAYMENTS);
    expect(failed.detail).toContain("exists already. ref exists");
    expect(failed.cancellable).toBeNull();
  });

  it("does not break on a state, reason or failure of a newer server", () => {
    const newer = { ...WORKING, source: "slack", state: "paused" } as unknown as AgentWorkDto;
    expect(workView(newer, PAYMENTS)).toMatchObject({ label: "paused", cancellable: null });
    expect(workView({ ...WORKING, state: "queued", waitReason: "moonPhase" } as unknown as AgentWorkDto, PAYMENTS).detail).toBe("It waits: moonPhase.");
  });

  it("links the pull request only to the one repository the Project's sources reported", () => {
    const repository = projectRepository(PAYMENTS);
    expect(workView(OPENED, PAYMENTS).pullRequest).toEqual({ label: "#1190", url: `https://github.com/${repository?.owner}/${repository?.name}/pull/1190` });
    const [first] = PAYMENTS.pullRequestCandidates;
    if (!first) throw new Error("the fixture has candidates");
    const mixed = { ...PAYMENTS, pullRequestCandidates: [first, { ...first, repositoryName: "other" }] };
    expect(workView(OPENED, mixed).pullRequest?.url).toBeNull();
    const hostile = { ...PAYMENTS, pullRequestCandidates: [{ ...first, repositoryOwner: "evil/../x" }] };
    expect(workView(OPENED, hostile).pullRequest?.url).toBeNull();
  });

  it("links to the change only once the Project has it", () => {
    const task = PAYMENTS.tasks[0];
    if (!task) throw new Error("the fixture has Tasks");
    expect(workView({ ...OPENED, taskId: task.id }, PAYMENTS).taskId).toBe(task.id);
    expect(workView({ ...OPENED, taskId: "gone" }, PAYMENTS).taskId).toBeNull();
    expect(list([{ ...OPENED, taskId: task.id }], false)).toContain(`#/projects/proj-payments/changes/${encodeURIComponent(task.id)}`);
  });

  it("offers only branches an enabled source tracks", () => {
    expect(trackedBranches(PAYMENTS)).toContain("development");
    expect(trackedBranches({ ...PAYMENTS, pullRequestSources: PAYMENTS.pullRequestSources.map((source) => ({ ...source, enabled: false })) })).toEqual([]);
  });
});

describe("the work draft", () => {
  it("is refused for each missing or oversized field", () => {
    expect(workDraftProblem(DRAFT)).toBeNull();
    for (const change of [{ projectId: "" }, { baseBranch: "" }, { title: "  " }, { title: "a\nb" }, { title: "x".repeat(121) }, { instructions: " " }, { instructions: "ü".repeat(4_097) }, { teamAgentId: "" }]) {
      expect(workDraftProblem({ ...DRAFT, ...change }), JSON.stringify(change).slice(0, 40)).not.toBeNull();
    }
    expect(workDraftProblem({ ...DRAFT, instructions: "ü".repeat(4_096) })).toBeNull();
  });
});

describe("the work page", () => {
  it("shows a viewer the list without anything to press", () => {
    const html = list([WORKING, OPENED], false);
    expect(html).toContain("Show the refund reason on receipts");
    expect(html).toContain("Opened a pull request");
    expect(html).toContain("termloop/4b1d9e02-send-retry-after-when-the-limiter");
    expect(html).not.toMatch(/<button|<form/);
  });

  it("offers an admin to cancel only what is not over", () => {
    expect(list([WORKING, OPENED], true).match(/<button/g)).toHaveLength(1);
  });

  it("shows what people and agents wrote as text", () => {
    const html = list([{ ...OPENED, title: "<img src=x>", instructions: "<script>1</script>", summary: "<b>done</b>" }], true);
    expect(html).not.toMatch(/<img|<script|<b>/);
    expect(html).toContain("&lt;script&gt;");
  });

  it("offers only agents that may write, and warns about who reads the request", () => {
    const html = form(SNAPSHOT);
    expect(html).toContain("Code Fixer");
    expect(html).not.toContain("PR Reviewer");
    expect(html).toContain("Write no secrets in it.");
    expect(html).toContain(">development</option>");
  });

  it("says what is missing before there is anything to ask", () => {
    const { teamAgents, ...rest } = SNAPSHOT;
    expect(teamAgents).toBeDefined();
    expect(form(rest)).toContain("No agent may write code yet");
    expect(form({ ...SNAPSHOT, projects: [] })).toContain("No Project tracks a branch yet");
  });
});

describe("the daemon's work port", () => {
  it("lets only a full-scope device ask or cancel", async () => {
    expect(agentWorkAllowed("agentWork.list", "readOnly", VIEWER)).toBe(true);
    for (const method of ["agentWork.start", "agentWork.cancel"]) {
      expect(agentWorkAllowed(method, "full", ADMIN)).toBe(true);
      expect(agentWorkAllowed(method, "readOnly", VIEWER)).toBe(false);
      expect(agentWorkAllowed(method, "full", null)).toBe(false);
    }
    expect(agentWorkAllowed("project.delete", "full", ADMIN)).toBe(false);
    const { work, sent } = daemon(VIEWER, () => ({}));
    expect((await work.start("r", DRAFT)).ok).toBe(false);
    expect((await work.cancel("p", "w", "queued")).ok).toBe(false);
    expect(sent).toEqual([]);
  });

  it("sends a request as the dashboard's, under the caller's key", async () => {
    const { work, sent } = daemon(ADMIN, () => ({ accepted: true, work: WORKING }));
    expect(await work.start("key-1", { ...DRAFT, title: " Do it " })).toEqual({ ok: true, value: WORKING });
    expect(sent).toEqual([{ method: "agentWork.start", params: { ...DRAFT, requestId: "key-1", source: "dashboard" } }]);
  });

  it("explains each refusal and an older server", async () => {
    const refused = daemon(ADMIN, (method) => method === "agentWork.start" ? { accepted: false, refusal: "tooManyOpen" } : { cancelled: false, refusal: "alreadySubmitting", work: WORKING });
    expect(await refused.work.start("r", DRAFT)).toMatchObject({ ok: false, message: expect.stringContaining("too many requests") });
    expect(await refused.work.cancel("p", "w", "working")).toMatchObject({ ok: false, message: expect.stringContaining("being pushed") });
    const older = daemon(VIEWER, () => new ControlFailure("methodNotFound", "x"));
    expect(await older.work.list("p")).toMatchObject({ ok: false, message: expect.stringContaining("older version") });
  });
});

describe("the fixture", () => {
  it("shows two requests, and takes and cancels one for an admin only", async () => {
    const admin = createFixtureTransport({ scenario: "admin" }).work;
    const viewer = createFixtureTransport({ scenario: "viewer" }).work;
    expect(await viewer?.list("proj-payments")).toMatchObject({ ok: true, value: [{ state: "working" }, { state: "pushedAndOpened" }] });
    expect(await viewer?.start("r", DRAFT)).toMatchObject({ ok: false });
    expect(await admin?.start("r", DRAFT)).toMatchObject({ ok: true, value: { state: "queued" } });
    await admin?.start("r", DRAFT);
    expect(await admin?.cancel("proj-payments", "r", "queued")).toMatchObject({ ok: true, value: { state: "cancelled" } });
    const after = await admin?.list("proj-payments");
    expect(after?.ok && after.value).toHaveLength(3);
  });
});
