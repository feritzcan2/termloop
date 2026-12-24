import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { TermLoopControlError, type AgentWorkDto } from "@termloop/contract/current";
import type { ControlConnection } from "../src/renderer/access/access-connection.js";
import { trackedBranches, workFailureLabel, workWaitLabel } from "../src/renderer/model/work-model.js";
import { workDraftProblem, type WorkDraft } from "../src/renderer/state/agent-work.js";
import type { ConnectionIdentity } from "../src/renderer/state/decision.js";
import type { TeamsProjectSnapshot, TeamsSnapshot } from "../src/renderer/state/teams-snapshot.js";
import { agentWorkAllowed, daemonAgentWork } from "../src/renderer/transport/daemon/agent-work.js";
import { fixtureAgentWork, fixtureWork } from "../src/renderer/transport/fixture/fixture-agent-work.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { createFixtureTransport } from "../src/renderer/transport/fixture/fixture-transport.js";
import { NewWork, NewWorkView } from "../src/renderer/ui/AgentWork.js";
import { ControlFailure } from "./fake-access-server.js";

const NOW = Date.UTC(2026, 11, 22);
const ADMIN: ConnectionIdentity = { origin: "device", scope: "full", device: { deviceId: "a".repeat(32), deviceName: "Ayşe" } };
const VIEWER: ConnectionIdentity = { origin: "device", scope: "readOnly", device: { deviceId: "b".repeat(32), deviceName: "Laptop" } };
const SNAPSHOT: TeamsSnapshot = demoSnapshot(NOW);
const PAYMENTS = SNAPSHOT.projects.find((project) => project.project.id === "proj-payments") as TeamsProjectSnapshot;
const [WORKING, OPENED] = fixtureWork("proj-payments", NOW) as [AgentWorkDto, AgentWorkDto];
const DRAFT: WorkDraft = { projectId: "proj-payments", baseBranch: "development", title: "Do it", instructions: "All of it.", teamAgentId: "agent-code-fixer" };
const port = fixtureAgentWork(true, () => "Code Fixer");

function form(snapshot: TeamsSnapshot): string {
  return renderToStaticMarkup(createElement(NewWork, { snapshot, port, connected: true }));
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
  it("says why a request waits or failed, also for a newer server's words", () => {
    expect(workWaitLabel("githubAppPullRequestsRead")).toContain("may not open pull requests");
    expect(workWaitLabel(undefined)).toBe("It starts soon.");
    expect(workWaitLabel("moonPhase" as never)).toBe("It waits: moonPhase.");
    expect(workFailureLabel("branchRefused")).toContain("exists already.");
    expect(workFailureLabel("moonPhase" as never)).toBe("It failed: moonPhase.");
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
  it("is a form for an admin and a sentence for a viewer", () => {
    const page = (admin: boolean) => renderToStaticMarkup(createElement(NewWorkView, { snapshot: SNAPSHOT, access: { port, admin, connected: true } }));
    expect(page(true)).toContain("<form");
    expect(page(false)).not.toMatch(/<form|<button/);
    expect(page(false)).toContain("Only an admin can ask agents for work");
  });

  it("asks for the chosen Project first", () => {
    const page = (projectId: string | null) => renderToStaticMarkup(createElement(NewWorkView, { snapshot: SNAPSHOT, access: { port, admin: true, connected: true }, projectId }));
    expect(page("proj-mobile")).toContain('<option value="proj-mobile" selected="">');
    expect(page(null)).toContain('<option value="proj-payments" selected="">');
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
    const older = daemon(ADMIN, () => new ControlFailure("methodNotFound", "x"));
    expect(await older.work.start("r", DRAFT)).toMatchObject({ ok: false, message: expect.stringContaining("older version") });
  });
});

describe("the fixture", () => {
  it("takes and cancels a request for an admin only, and lists it as a run", async () => {
    const admin = createFixtureTransport({ scenario: "admin" });
    const viewer = createFixtureTransport({ scenario: "viewer" });
    expect(await viewer.work?.start("r", DRAFT)).toMatchObject({ ok: false });
    expect(await admin.work?.start("r", DRAFT)).toMatchObject({ ok: true, value: { state: "queued" } });
    await admin.work?.start("r", DRAFT);
    const run = { projectId: "proj-payments", kind: "work", id: "r" } as const;
    expect(await admin.runs?.get(run)).toMatchObject({ ok: true, value: { run: { result: "waiting", workState: "queued" } } });
    expect(await admin.work?.cancel("proj-payments", "r", "queued")).toMatchObject({ ok: true, value: { state: "cancelled" } });
    expect(await admin.runs?.get(run)).toMatchObject({ ok: true, value: { run: { outcome: "cancelled" } } });
    expect(await viewer.runs?.get(run)).toMatchObject({ ok: false });
  });
});
