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
import type { TeamsSnapshot } from "../src/renderer/state/teams-snapshot.js";
import { DASHBOARD_METHODS } from "../src/renderer/transport/daemon/daemon-snapshot.js";
import { createDaemonTransport } from "../src/renderer/transport/daemon/daemon-transport.js";
import { TEAM_ADMIN_METHODS, TEAM_READ_METHODS, teamAllowed } from "../src/renderer/transport/daemon/team.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { fixtureAgents } from "../src/renderer/transport/fixture/fixture-setup.js";
import { FIXTURE_OUTSIDE_TOOLS, FIXTURE_TEAM_AGENTS, fixtureRuns } from "../src/renderer/transport/fixture/fixture-team.js";
import { createFixtureTransport } from "../src/renderer/transport/fixture/fixture-transport.js";
import type { TeamsTransportEvent } from "../src/renderer/transport/teams-transport.js";
import { TemplateAgents } from "../src/renderer/ui/AddProject.js";
import { App, teamAccessFor } from "../src/renderer/ui/App.js";
import { Shell } from "../src/renderer/ui/Shell.js";
import { RuntimesList, TeamView } from "../src/renderer/ui/Team.js";
import { ToolLists } from "../src/renderer/ui/TeamTools.js";
import { RunList, type TeamAccess } from "../src/renderer/ui/TeamAgent.js";
import { ControlFailure, FakeAccessServer, ManualTimers } from "./fake-access-server.js";

const NOW = Date.UTC(2026, 11, 22, 12, 0);
const subtle = globalThis.crypto.subtle;
const ENDPOINTS = sameOriginEndpoints({ protocol: "https:", host: "teams.example.com" });
const ADMIN: ConnectionIdentity = { origin: "device", scope: "full", device: { deviceId: "a".repeat(32), deviceName: "Ayşe" } };
const VIEWER: ConnectionIdentity = { origin: "device", scope: "readOnly", device: { deviceId: "b".repeat(32), deviceName: "Laptop" } };
const SNAPSHOT = demoSnapshot(NOW);
const PORT = createFixtureTransport({ scenario: "admin" }).team!;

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
    // Neither access management nor a change to an agent leaves this page, whoever is signed in.
    for (const method of ["access.deviceList", "access.deviceRevoke", "access.pairCreate", "playbook.update", "teamAgent.create", "teamAgent.update", "teamAgent.delete"]) {
      expect(teamAllowed(method, "full", ADMIN)).toBe(false);
    }
  });

  it("refuses a viewer's read of the runs without sending it", async () => {
    const { team, server, events, unsubscribe } = await signedIn(VIEWER);
    expect(await team.runs(["p"])).toEqual({ ok: false, message: "This device can only view." });
    expect(await team.runtimes()).toEqual({ ok: true, value: { agents: [], signInKnown: false } });
    for (const method of server.calls) expect([...DASHBOARD_METHODS, ...TEAM_READ_METHODS]).toContain(method);
    const snapshot = events.find((event) => event.kind === "snapshot");
    expect(snapshot?.kind === "snapshot" && snapshot.snapshot.teamAgents?.agents.length).toBe(4);
    unsubscribe();
  });
});

describe("the Team routes", () => {
  it("round-trips every page and falls back to the agents", () => {
    const routes: TeamRoute[] = [{ view: "teamAgents" }, { view: "teamAgent", agentId: "pr-reviewer" }, { view: "teamMembers" }, { view: "teamTools" }, { view: "teamRuntimes" }];
    for (const route of routes) expect(parseRoute(routeHref(route))).toEqual(route);
    for (const hash of ["#/team", "#/team/new", "#/team/other", "#/team/agents/%E0%A4%A", "#/team/agents/a/b"]) expect(parseRoute(hash)).toEqual({ view: "teamAgents" });
  });
});

describe("the agents", () => {
  const ASK_NEW = routeHref({ view: "workflow", projectId: SNAPSHOT.projects[0]!.project.id, ask: "new-agent" });

  it("lists each with its engine, permission and steps, and sends an admin to the assistant for a new one", () => {
    const admin = page({ view: "teamAgents" }, true);
    for (const text of ["PR Reviewer", "Claude · opus · high reasoning", "Answers Payments API: PR review", "Works after Mobile App: PR review", "In no step yet", `href="${ASK_NEW}"`]) expect(admin).toContain(text);
    expect(admin.match(/agent-permission writes">Write code/g)).toHaveLength(1);
    expect(page({ view: "teamAgents" }, false)).not.toContain("ask=");
  });

  it("shows an agent to read, with one way to have it changed", () => {
    for (const admin of [true, false]) {
      const html = page({ view: "teamAgent", agentId: "pr-reviewer" }, admin);
      expect(html).not.toMatch(/<form|<input|<select|<textarea/);
      expect(html).toContain("Review the pull request&#x27;s change");
      expect(html.includes("Ask to change this")).toBe(admin);
    }
    expect(page({ view: "teamAgent", agentId: "pr-reviewer" }, true)).toContain("/workflow?ask=teamAgent:pr-reviewer");
    expect(page({ view: "teamAgent", agentId: "agent-code-fixer" }, true)).toContain("an App or token that may write contents");
  });

  it("shows a viewer the latest verdicts", () => {
    const html = page({ view: "teamAgent", agentId: "pr-reviewer" }, false);
    for (const text of ["Latest verdicts", "Only an admin can see every run", "acme/payments-api#409"]) expect(html).toContain(text);
  });

  it("has nobody to ask on a server without a Project", () => {
    expect(page({ view: "teamAgents" }, true, { ...SNAPSHOT, projects: [] })).not.toContain("New agent");
  });

  it("says when the agent or the whole list is not there", () => {
    expect(page({ view: "teamAgent", agentId: "gone" }, true)).toContain("Agent not found");
    const { teamAgents: _absent, ...older } = SNAPSHOT;
    expect(page({ view: "teamAgents" }, true, older)).toContain("Agents are not available");
  });

  it("names an engine without a model", () => {
    expect(engineLabel({ provider: "codex", model: null, reasoning: null })).toBe("Codex · default model");
  });
});

describe("a Team agent's outside tools", () => {
  it("are named on its page with one sentence, and nothing is said for an agent without them", () => {
    const reads = page({ view: "teamAgent", agentId: "environment-verifier" }, false);
    for (const said of ["Reads outside TermLoop with", "Logs: query_logs", "This agent also reads pull requests. Give it only tools that read."]) expect(reads).toContain(said);
    const none = page({ view: "teamAgent", agentId: "pr-reviewer" }, false);
    expect(none).not.toContain("outside TermLoop");
    expect(none).not.toContain("only tools that read");
  });
});

describe("an agent's runs", () => {
  it("shows only the runs recorded as this agent's, linked to their change", () => {
    const records = fixtureRuns(SNAPSHOT.projects, FIXTURE_TEAM_AGENTS, NOW);
    const { teamAgentId: _none, ...unnamed } = records[0]!;
    const gone: PlaybookEvaluationRecordDto = { ...records.find((record) => record.teamAgentId === "pr-reviewer")!, id: "gone", taskId: "task-gone", taskTitle: "Old\u202e change", pullRequestNumber: 5 };
    const runs = recordedRuns(SNAPSHOT, "pr-reviewer", [{ ...gone, commands: { ran: 2, failed: 1, lastExitCode: 1 } }, unnamed, ...records]);
    expect(runs.length).toBeGreaterThan(2);
    expect(new Set(runs.map((run) => run.stepTitle))).toEqual(new Set(["PR review", "Is the code good?"]));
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
    expect(new Set(verdicts.map((run) => run.stepTitle))).toEqual(new Set(["Verified on dev", "Works on the dev site?"]));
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

describe("the outside tools", () => {
  const lists = (list = FIXTURE_OUTSIDE_TOOLS, admin = true) => renderToStaticMarkup(createElement(ToolLists, { list, problem: null, ...(admin ? { onAllow: () => {} } : {}) }));

  it("lists each service with its state and ticks only what is allowed", () => {
    const html = lists();
    expect(html).toContain("Agents account");
    for (const said of ["Connected", "Needs sign-in", "Failed", "2 of 6 allowed", "0 of 3 allowed", "1 of 2 allowed", "Agents that change code use none of this", "release-notes"]) expect(html).toContain(said);
    expect(html.match(/type="checkbox" checked/g)).toHaveLength(3);
    expect(lists({ ...FIXTURE_OUTSIDE_TOOLS, allowed: [] })).not.toContain("checked");
  });

  it("keeps an allowed tool that is gone, so it can be taken back, and says why nothing was read", () => {
    const html = lists({ ...FIXTURE_OUTSIDE_TOOLS, services: [], failure: "timedOut" });
    expect(html).toContain("did not list its tools in time");
    expect(html).toContain("Chat: send_message");
    expect(html).toContain("not offered by the account now");
  });

  it("tells a viewer only that an admin can look", () => {
    const html = page({ view: "teamTools" }, false);
    expect(html).toContain("Only an admin can look at this");
    expect(html).not.toContain("checkbox");
    expect(page({ view: "teamTools" }, true)).toContain("Asking Claude");
  });
});

describe("the dashboard around it", () => {
  const state: ProjectionState = { phase: "live", snapshot: SNAPSHOT, message: null, retrying: false, identity: { kind: "reported", identity: ADMIN } };

  it("offers Team in the rail, its pages in the panel, and edits only to a full-scope connection", () => {
    const source = { getState: () => state, subscribe: () => () => {}, team: PORT };
    const html = renderToStaticMarkup(createElement(App, { source }));
    expect(html).toContain(routeHref({ view: "teamAgents" }));
    const team = renderToStaticMarkup(createElement(Shell, { state, route: { view: "teamMembers" }, account: undefined, offers: { addProject: false, addAgent: false }, children: null }));
    for (const view of ["teamAgents", "teamMembers", "teamTools", "teamRuntimes"] as const) expect(team).toContain(`href="${routeHref({ view })}"`);
    expect(team).not.toContain("ask=new-agent");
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
    // The reviewer may run commands; without a run environment it reads.
    expect(render(fixtureAgents(true)).match(/It only reads until this Project has a run environment\./g)).toHaveLength(1);
  });

  it("says on a run that it only read", () => {
    const [run] = fixtureRuns(SNAPSHOT.projects, SNAPSHOT.teamAgents!.agents, NOW).filter((record) => record.teamAgentId === "pr-reviewer");
    const [view] = recordedRuns(SNAPSHOT, "pr-reviewer", [{ ...run!, readingOnly: true }]);
    expect(view!.commands).toBe("Only read, ran no commands: no run environment");
    expect(recordedRuns(SNAPSHOT, "pr-reviewer", [run!])[0]!.commands).toBe("");
  });

  it("never says evaluator on the new pages", () => {
    const pages = ([{ view: "teamAgents" }, { view: "teamAgent", agentId: "pr-reviewer" }, { view: "teamAgent", agentId: "agent-release-notes" }, { view: "teamMembers" }, { view: "teamRuntimes" }] satisfies TeamRoute[])
      .flatMap((route) => [page(route, true), page(route, false)]);
    // A run's evidence is what the agent wrote, not this dashboard's wording.
    for (const html of pages) expect(html.replace(/<p class="team-run-evidence">.*?<\/p>/gs, "").toLowerCase()).not.toContain("evaluator");
  });
});
