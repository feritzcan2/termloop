import type { PlaybookEvaluationRecordDto, TeamAgentDto } from "@termloop/contract/current";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { openControlConnection, sameOriginEndpoints } from "../src/renderer/access/access-connection.js";
import { createBrowserAccess } from "../src/renderer/access/browser-access.js";
import { createMemoryCredentialStore } from "../src/renderer/access/credential-store.js";
import { signWithDeviceKey } from "../src/renderer/access/device-key.js";
import { engineLabel, latestVerdicts, recordedRuns } from "../src/renderer/model/team-model.js";
import type { ConnectionIdentity, IdentityState } from "../src/renderer/state/decision.js";
import type { ProjectionState } from "../src/renderer/state/projection-store.js";
import { parseRoute, routeHref, type TeamRoute } from "../src/renderer/state/route.js";
import { agentChoices } from "../src/renderer/state/server-readiness.js";
import { draftOf, draftProblem, type TeamAgentDraft } from "../src/renderer/state/team.js";
import type { TeamsSnapshot } from "../src/renderer/state/teams-snapshot.js";
import { DASHBOARD_METHODS } from "../src/renderer/transport/daemon/daemon-snapshot.js";
import { createDaemonTransport } from "../src/renderer/transport/daemon/daemon-transport.js";
import { TEAM_ADMIN_METHODS, TEAM_READ_METHODS, teamAllowed } from "../src/renderer/transport/daemon/team.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { fixtureAgents } from "../src/renderer/transport/fixture/fixture-setup.js";
import { FIXTURE_TEAM_AGENTS, fixtureRuns } from "../src/renderer/transport/fixture/fixture-team.js";
import { createFixtureTransport } from "../src/renderer/transport/fixture/fixture-transport.js";
import type { TeamsTransportEvent } from "../src/renderer/transport/teams-transport.js";
import { TemplateAgents } from "../src/renderer/ui/AddProject.js";
import { App, teamAccessFor } from "../src/renderer/ui/App.js";
import { Shell } from "../src/renderer/ui/Shell.js";
import { RuntimesList, TeamView } from "../src/renderer/ui/Team.js";
import { RunList, type TeamAccess } from "../src/renderer/ui/TeamAgent.js";
import { ControlFailure, FakeAccessServer, ManualTimers } from "./fake-access-server.js";

const NOW = Date.UTC(2026, 11, 22, 12, 0);
const subtle = globalThis.crypto.subtle;
const ENDPOINTS = sameOriginEndpoints({ protocol: "https:", host: "teams.example.com" });
const ADMIN: ConnectionIdentity = { origin: "device", scope: "full", device: { deviceId: "a".repeat(32), deviceName: "Ayşe" } };
const VIEWER: ConnectionIdentity = { origin: "device", scope: "readOnly", device: { deviceId: "b".repeat(32), deviceName: "Laptop" } };
const SNAPSHOT = demoSnapshot(NOW);
const PORT = createFixtureTransport({ scenario: "admin" }).team!;
const DRAFT: TeamAgentDraft = { name: "Checker", description: "Checks", instructions: "Check it.", provider: "claude", model: null, reasoning: null, permission: "run" };

function agent(id: string, snapshot: TeamsSnapshot = SNAPSHOT): TeamAgentDto {
  return snapshot.teamAgents!.agents.find((value) => value.id === id)!;
}

function access(admin: boolean): TeamAccess {
  return { port: PORT, admin, connected: true };
}

function page(route: TeamRoute, admin: boolean, snapshot: TeamsSnapshot = SNAPSHOT, identity: IdentityState = { kind: "reported", identity: admin ? ADMIN : VIEWER }): string {
  return renderToStaticMarkup(createElement(TeamView, { route, snapshot, identity, access: access(admin), now: NOW }));
}

/** A fake daemon signed in with `identity`. */
async function signedIn(identity: ConnectionIdentity) {
  const server = new FakeAccessServer();
  const sent: Record<string, unknown>[] = [];
  server.handle("system.connectionIdentity", () => identity);
  server.handle("control.subscribe", (params) => ({ topics: params["topics"], stateRevision: 1, observationSequence: 1, runtimeEpoch: 1 }));
  server.handle("project.list", () => []);
  server.handle("teamAgent.list", () => SNAPSHOT.teamAgents);
  server.handle("agent.capabilityList", () => []);
  server.handle("agent.authStatusList", () => []);
  server.handle("playbook.evaluationHistory", () => ({ entries: [], retentionLimit: 200, stateRevision: 1 }));
  server.handle("teamAgent.create", (params) => { sent.push(params); return { revision: 2, agent: agent("pr-reviewer") }; });
  server.handle("teamAgent.update", () => new ControlFailure("conflict", "state revision changed"));
  server.handle("teamAgent.delete", () => new ControlFailure("invalidMessage", "\"Checker\" still decides \"PR review\" in Payments API (Ship)"));
  server.issueCode("ABCD-EF23", identity.scope === "full" ? "full" : "readOnly");
  const browser = createBrowserAccess({ environment: { isSecureContext: true, subtle, hasIndexedDb: true }, store: createMemoryCredentialStore(), socketFactory: server.factory, endpoints: ENDPOINTS });
  const credential = await browser.pair({ pairingCode: "ABCD-EF23" });
  const timers = new ManualTimers();
  const events: TeamsTransportEvent[] = [];
  const transport = createDaemonTransport({
    connect: () => openControlConnection({
      socketFactory: server.factory, url: ENDPOINTS.controlUrl, deviceId: credential.deviceId, serverFingerprint: credential.serverFingerprint,
      sign: (transcript) => signWithDeviceKey(subtle, credential.privateKey, transcript),
    }),
    setTimer: timers.setTimer, clearTimer: timers.clearTimer, random: () => 0.999,
  });
  const unsubscribe = transport.subscribe((event) => events.push(event));
  await timers.advance(1_000);
  return { server, team: transport.team!, sent, events, unsubscribe };
}

describe("what the Team pages send", () => {
  it("lets only a connection the server reported full send anything but the one viewer read", () => {
    for (const method of TEAM_ADMIN_METHODS) {
      expect(teamAllowed(method, "full", ADMIN)).toBe(true);
      expect(teamAllowed(method, "readOnly", VIEWER)).toBe(false);
      expect(teamAllowed(method, "full", VIEWER)).toBe(false);
      expect(teamAllowed(method, "readOnly", ADMIN)).toBe(false);
      expect(teamAllowed(method, "full", null)).toBe(false);
    }
    expect(teamAllowed("agent.capabilityList", "readOnly", VIEWER)).toBe(true);
    // Access management never leaves this browser, whoever is signed in.
    for (const method of ["access.deviceList", "access.deviceRevoke", "access.pairCreate", "playbook.update"]) {
      expect(teamAllowed(method, "full", ADMIN)).toBe(false);
    }
  });

  it("refuses a viewer's edit and run read without sending them", async () => {
    const { team, server, events, unsubscribe } = await signedIn(VIEWER);
    expect(await team.save(null, DRAFT, 1)).toEqual({ ok: false, message: "This device can only view." });
    expect((await team.remove("agent-1", 1)).ok).toBe(false);
    expect((await team.runs(["p"])).ok).toBe(false);
    expect(await team.runtimes()).toEqual({ ok: true, value: { agents: [], signInKnown: false } });
    for (const method of server.calls) expect([...DASHBOARD_METHODS, ...TEAM_READ_METHODS]).toContain(method);
    const snapshot = events.find((event) => event.kind === "snapshot");
    expect(snapshot?.kind === "snapshot" && snapshot.snapshot.teamAgents?.agents.length).toBe(4);
    unsubscribe();
  });

  it("saves an admin's agent and says why the server refused one", async () => {
    const { team, sent, unsubscribe } = await signedIn(ADMIN);
    expect((await team.save(null, DRAFT, 1)).ok).toBe(true);
    expect(sent).toEqual([{ ...DRAFT, expectedRevision: 1 }]);
    expect(await team.save("pr-reviewer", DRAFT, 1)).toMatchObject({ ok: false, conflict: true });
    expect(await team.remove("agent-1", 1)).toMatchObject({ ok: false, message: expect.stringContaining("\"PR review\" in Payments API") });
    unsubscribe();
  });
});

describe("the Team routes", () => {
  it("round-trips every page and falls back to the agents", () => {
    const routes: TeamRoute[] = [{ view: "teamAgents" }, { view: "teamAgent", agentId: "pr-reviewer" }, { view: "newTeamAgent" }, { view: "teamMembers" }, { view: "teamRuntimes" }];
    for (const route of routes) expect(parseRoute(routeHref(route))).toEqual(route);
    for (const hash of ["#/team", "#/team/other", "#/team/agents/%E0%A4%A", "#/team/agents/a/b"]) expect(parseRoute(hash)).toEqual({ view: "teamAgents" });
  });
});

describe("the agents", () => {
  it("lists each with its engine, permission and steps, and offers New agent to an admin only", () => {
    const admin = page({ view: "teamAgents" }, true);
    expect(admin).toContain("PR Reviewer");
    expect(admin).toContain("Claude · opus · high reasoning");
    expect(admin).toContain("Decides Payments API: PR review");
    expect(admin).toContain("Not attached to a step yet");
    expect(admin.match(/permission-badge/g)).toHaveLength(4);
    expect(admin).toContain(routeHref({ view: "newTeamAgent" }));
    expect(page({ view: "teamAgents" }, false)).not.toContain(routeHref({ view: "newTeamAgent" }));
  });

  it("lets an admin choose to run commands, or to write code, with what each needs", () => {
    const html = page({ view: "teamAgent", agentId: "pr-reviewer" }, true);
    expect(html).toContain("Save changes");
    expect(html).toContain("Run commands");
    expect(html).toContain("The Project needs a run environment in its settings");
    expect(html).toContain("never decides a step itself");
    expect(html).toContain("an App that may write contents");
    expect(html).not.toMatch(/type="radio"[^>]*disabled/);
    expect(html.match(/type="radio"[^>]*checked/g)).toHaveLength(1);
    // A built-in cannot be deleted.
    expect(html).not.toContain("Delete agent");
    expect(page({ view: "teamAgent", agentId: "agent-release-notes" }, true)).toContain("Delete agent");
  });

  it("shows a viewer the settings and latest verdicts without a form", () => {
    const html = page({ view: "teamAgent", agentId: "pr-reviewer" }, false);
    expect(html).not.toContain("<form");
    expect(html).toContain("Review the pull request&#x27;s change");
    expect(html).toContain("Latest verdicts");
    expect(html).toContain("Only an admin can see every run");
    expect(html).toContain("acme/payments-api#409");
    expect(page({ view: "newTeamAgent" }, false)).toContain("Only an admin can add agents");
  });

  it("says when the agent or the whole list is not there", () => {
    expect(page({ view: "teamAgent", agentId: "gone" }, true)).toContain("Agent not found");
    const { teamAgents: _absent, ...older } = SNAPSHOT;
    expect(page({ view: "teamAgents" }, true, older)).toContain("Agents are not available");
  });

  it("checks a draft before sending it", () => {
    expect(draftProblem(DRAFT)).toBeNull();
    expect(draftProblem(draftOf(agent("pr-reviewer")))).toBeNull();
    for (const broken of [{ name: " " }, { description: "" }, { instructions: "\n" }, { instructions: "ş".repeat(4097) }]) expect(draftProblem({ ...DRAFT, ...broken })).not.toBeNull();
    expect(engineLabel({ provider: "codex", model: null, reasoning: null })).toBe("Codex · default model");
  });
});

describe("an agent's runs", () => {
  it("shows only the runs recorded as this agent's, linked to their change", () => {
    const records = fixtureRuns(SNAPSHOT.projects, FIXTURE_TEAM_AGENTS, NOW);
    const { teamAgentId: _none, ...unnamed } = records[0]!;
    const gone: PlaybookEvaluationRecordDto = { ...records.find((record) => record.teamAgentId === "pr-reviewer")!, id: "gone", taskId: "task-gone", taskTitle: "Old\u202e change", pullRequestNumber: 5 };
    const runs = recordedRuns(SNAPSHOT, "pr-reviewer", [{ ...gone, commands: { ran: 2, failed: 1, lastExitCode: 1 } }, unnamed, ...records]);
    expect(runs.length).toBeGreaterThan(2);
    expect(runs.every((run) => run.stepTitle === "PR review")).toBe(true);
    expect(runs[0]).toMatchObject({ changeExists: false, changeTitle: "Old change", pullRequest: "#5" });
    expect(runs.some((run) => run.label === "Running")).toBe(true);
    const html = renderToStaticMarkup(createElement(RunList, { runs, now: NOW, empty: "none" }));
    expect(html).toContain(routeHref({ view: "change", projectId: "proj-payments", taskId: "task-webhook" }));
    expect(html).not.toContain("task-gone");
    expect(html).toContain("Ran 2 commands, 1 failed, last exit 1");
  });

  it("derives a viewer's verdicts from the steps that name the agent now", () => {
    const verdicts = latestVerdicts(SNAPSHOT, agent("environment-verifier"));
    expect(verdicts.length).toBeGreaterThan(0);
    expect(verdicts.every((run) => run.stepTitle === "Verified on dev")).toBe(true);
    expect(latestVerdicts(SNAPSHOT, agent("agent-release-notes"))).toEqual([]);
  });
});

describe("members and runtimes", () => {
  it("names this device and points to the server for the rest", () => {
    const html = page({ view: "teamMembers" }, false);
    expect(html).toContain("Laptop");
    expect(html).toContain("Viewer");
    expect(html).toContain("termloopctl access list");
    expect(html).not.toContain("<button");
    expect(page({ view: "teamMembers" }, false, SNAPSHOT, { kind: "unreported" })).toContain("termloopctl access list");
  });

  it("says what to run for a program that is not ready, and what a viewer cannot see", () => {
    const list = (signInKnown: boolean) => renderToStaticMarkup(createElement(RuntimesList, { runtimes: { kind: "ready", value: { agents: fixtureAgents(signInKnown), signInKnown } } }));
    expect(list(true)).toContain("Installed and signed in.");
    expect(list(true)).toContain("termloopctl agent install --agent codex");
    expect(list(false)).toContain("Only an admin device can see whether a program is signed in");
  });
});

describe("the dashboard around it", () => {
  const state: ProjectionState = { phase: "live", snapshot: SNAPSHOT, message: null, retrying: false, identity: { kind: "reported", identity: ADMIN } };

  it("offers Team in the rail, its pages in the panel, and edits only to a full-scope connection", () => {
    const source = { getState: () => state, subscribe: () => () => {}, team: PORT };
    const html = renderToStaticMarkup(createElement(App, { source }));
    expect(html).toContain(routeHref({ view: "teamAgents" }));
    const team = renderToStaticMarkup(createElement(Shell, { state, route: { view: "teamMembers" }, account: undefined, offers: { addProject: false, addAgent: false }, children: null }));
    for (const view of ["teamAgents", "teamMembers", "teamRuntimes"] as const) expect(team).toContain(`href="${routeHref({ view })}"`);
    expect(team).not.toContain(routeHref({ view: "newTeamAgent" }));
    expect(teamAccessFor(source, state)).toMatchObject({ admin: true, connected: true });
    expect(teamAccessFor(source, { ...state, identity: { kind: "reported", identity: VIEWER } }).admin).toBe(false);
    expect(teamAccessFor(source, { ...state, identity: { kind: "unreported" } }).admin).toBe(false);
  });

  it("shows which agents a new Project's template uses and whether they can run", () => {
    const agents = SNAPSHOT.teamAgents!.agents;
    const render = (runtimes: Parameters<typeof TemplateAgents>[0]["runtimes"]) => renderToStaticMarkup(createElement(TemplateAgents, { template: "reviewMergesAndEnvironmentChecks", teamAgents: agents, runtimes }));
    expect(render(fixtureAgents(true))).toContain("Environment Verifier");
    expect(render(fixtureAgents(true))).not.toContain("is not ready");
    expect(render(agentChoices([], null))).toContain("Claude is not ready on this server");
  });

  it("never says evaluator on the new pages", () => {
    const pages = ([{ view: "teamAgents" }, { view: "teamAgent", agentId: "pr-reviewer" }, { view: "teamAgent", agentId: "agent-release-notes" }, { view: "newTeamAgent" }, { view: "teamMembers" }, { view: "teamRuntimes" }] satisfies TeamRoute[])
      .flatMap((route) => [page(route, true), page(route, false)]);
    // A run's evidence is what the agent wrote, not this dashboard's wording.
    for (const html of pages) expect(html.replace(/<p class="team-run-evidence">.*?<\/p>/gs, "").toLowerCase()).not.toContain("evaluator");
  });

  it("applies an admin's edits in the fixture and refuses a viewer's", async () => {
    const run = async (scenario: "admin" | "viewer") => {
      const transport = createFixtureTransport({ scenario, latencyMs: 0 });
      let latest: TeamsSnapshot | null = null;
      await new Promise<void>((resolve) => transport.subscribe((event) => { if (event.kind === "snapshot") { latest = event.snapshot; resolve(); } }));
      const created = await transport.team!.save(null, DRAFT, 1);
      return { transport, created, names: () => latest!.teamAgents!.agents.map((value) => value.name) };
    };
    const admin = await run("admin");
    expect(admin.created).toMatchObject({ ok: true, value: { revision: 2, agent: { builtIn: false, attachments: [] } } });
    expect(admin.names()).toContain("Checker");
    expect(await admin.transport.team!.save(null, { ...DRAFT, name: "Other" }, 1)).toMatchObject({ ok: false, conflict: true });
    expect((await run("viewer")).created.ok).toBe(false);
  });
});
