import type { TeamAgentDto } from "@termloop/contract/current";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { openControlConnection, sameOriginEndpoints } from "../src/renderer/access/access-connection.js";
import { createBrowserAccess } from "../src/renderer/access/browser-access.js";
import { createMemoryCredentialStore } from "../src/renderer/access/credential-store.js";
import { signWithDeviceKey } from "../src/renderer/access/device-key.js";
import { engineLabel } from "../src/renderer/model/team-model.js";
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
import { FIXTURE_OUTSIDE_TOOLS } from "../src/renderer/transport/fixture/fixture-team.js";
import { createFixtureTransport } from "../src/renderer/transport/fixture/fixture-transport.js";
import type { TeamsTransportEvent } from "../src/renderer/transport/teams-transport.js";
import { App, teamAccessFor } from "../src/renderer/ui/App.js";
import { RuntimesList, TeamView } from "../src/renderer/ui/Team.js";
import { ToolLists } from "../src/renderer/ui/TeamTools.js";
import type { TeamAccess } from "../src/renderer/ui/TeamAgent.js";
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
  return renderToStaticMarkup(createElement(TeamView, { route, snapshot, identity, access: access(admin), runs: { port: null, connected: true }, projectId: null, now: NOW }));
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

describe("what the agent and server pages send", () => {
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

  it("has a step asked again, and leaves whole services alone unless they change", async () => {
    const { server, team, unsubscribe } = await signedIn(ADMIN);
    const sent: unknown[] = [];
    for (const method of ["playbook.checkAgain", "playbook.tryStep", "playbook.tryAction", "playbook.stepTrialSet", "outsideTool.update"]) server.handle(method, (params) => { sent.push({ method, params }); return method === "outsideTool.update" ? { revision: 3, allowed: [] } : { stateRevision: 1 }; });
    await team.checkAgain("p", "t", "m");
    await team.tryStep("p", "t", "m");
    await team.tryAction("p", "t", "m", "yes", "agent");
    await team.setStepTrial("p", "m", null, false);
    await team.setStepTrial("p", "m", { answer: "no", kind: "pullRequest" }, true);
    await team.allowOutsideTools(["mcp__a__b"], 2);
    await team.allowOutsideTools([], 3, []);
    expect(sent).toEqual([
      { method: "playbook.checkAgain", params: { projectId: "p", taskId: "t", milestoneId: "m" } },
      { method: "playbook.tryStep", params: { projectId: "p", taskId: "t", milestoneId: "m" } },
      { method: "playbook.tryAction", params: { projectId: "p", taskId: "t", milestoneId: "m", answer: "yes", kind: "agent" } },
      { method: "playbook.stepTrialSet", params: { projectId: "p", milestoneId: "m", on: false } },
      { method: "playbook.stepTrialSet", params: { projectId: "p", milestoneId: "m", answer: "no", kind: "pullRequest", on: true } },
      { method: "outsideTool.update", params: { allowed: ["mcp__a__b"], expectedRevision: 2 } },
      { method: "outsideTool.update", params: { allowed: [], expectedRevision: 3, allowedServices: [] } },
    ]);
    unsubscribe();
    const viewer = await signedIn(VIEWER);
    expect(await viewer.team.checkAgain("p", "t", "m")).toEqual({ ok: false, message: "This device can only view." });
    expect(await viewer.team.tryAction("p", "t", "m", "yes", "agent")).toEqual({ ok: false, message: "This device can only view." });
    expect(await viewer.team.tryStep("p", "t", "m")).toEqual({ ok: false, message: "This device can only view." });
    expect(await viewer.team.setStepTrial("p", "m", null, false)).toEqual({ ok: false, message: "This device can only view." });
    viewer.unsubscribe();
  });

  it("sets an agent program up through the server's own operations, and never signs one out", async () => {
    const { server, team, unsubscribe } = await signedIn(ADMIN);
    const sent: unknown[] = [];
    const operation = { agentId: "claude", accountId: "default", operationId: "op-1", action: "signIn", phase: "awaitingCode", verificationUrl: "https://claude.example/authorize", userCode: null, acceptsCode: true, message: "Preparing…", expiresAtEpochMs: 1 };
    for (const method of ["agent.install", "agent.authStart", "agent.authGet", "agent.authCancel"]) server.handle(method, (params) => { sent.push([method, params]); return operation; });
    server.handle("agent.authSubmitCode", (params) => { sent.push(["agent.authSubmitCode", params]); return new ControlFailure("internal", "terminal failed: This sign-in attempt is not waiting for a code."); });
    const program = { agentId: "claude", accountId: "default" } as const;
    const ref = { ...program, operationId: "op-1" };
    expect(await team.agentSetup.start(program, "install")).toEqual({ ok: true, value: operation });
    await team.agentSetup.start(program, "signIn");
    await team.agentSetup.read(ref);
    await team.agentSetup.cancel(ref);
    expect(await team.agentSetup.submitCode(ref, "CODE")).toEqual({ ok: false, message: "This sign-in attempt is not waiting for a code." });
    expect(sent).toEqual([
      ["agent.install", program], ["agent.authStart", program], ["agent.authGet", ref], ["agent.authCancel", ref], ["agent.authSubmitCode", { ...ref, code: "CODE" }],
    ]);
    expect(teamAllowed("agent.authLogout", "full", ADMIN)).toBe(false);
    unsubscribe();

    const viewer = await signedIn(VIEWER);
    const refused = { ok: false, message: "This device can only view." };
    expect(await viewer.team.agentSetup.start(program, "signIn")).toEqual(refused);
    expect(await viewer.team.agentSetup.submitCode(ref, "CODE")).toEqual(refused);
    expect(viewer.server.calls.filter((method) => method.startsWith("agent.auth") || method === "agent.install")).toEqual([]);
    viewer.unsubscribe();
  });

  it("refuses a viewer's read of the tools without sending it", async () => {
    const { team, server, events, unsubscribe } = await signedIn(VIEWER);
    expect(await team.outsideTools(false)).toEqual({ ok: false, message: "This device can only view." });
    expect(await team.runtimes()).toEqual({ ok: true, value: { agents: [], signInKnown: false } });
    for (const method of server.calls) expect([...DASHBOARD_METHODS, ...TEAM_READ_METHODS]).toContain(method);
    const snapshot = events.find((event) => event.kind === "snapshot");
    expect(snapshot?.kind === "snapshot" && snapshot.snapshot.teamAgents?.agents.length).toBe(4);
    unsubscribe();
  });
});

describe("the agent and server routes", () => {
  it("round-trip, and an unknown one falls back to the agents", () => {
    const routes: TeamRoute[] = [{ view: "teamAgents" }, { view: "teamAgent", agentId: "pr-reviewer" }, { view: "teamMembers" }, { view: "teamTools" }, { view: "teamRuntimes" }];
    for (const route of routes) expect(parseRoute(routeHref(route))).toEqual(route);
    for (const hash of ["#/team/new", "#/team/other", "#/team/agents/%E0%A4%A", "#/team/agents/a/b", "#/agents/a/b"]) expect(parseRoute(hash)).toEqual({ view: "teamAgents" });
  });
});

describe("the agents", () => {
  const ASK_NEW = routeHref({ view: "workflow", projectId: SNAPSHOT.projects[0]!.project.id, ask: "new-agent" });

  it("lists each with its model, access and steps, and sends an admin to the assistant for a new one", () => {
    const admin = page({ view: "teamAgents" }, true);
    for (const text of ["PR Reviewer", "opus", "Payments API: PR review", "Mobile App: PR review", `href="${ASK_NEW}"`]) expect(admin).toContain(text);
    expect(admin.match(/writes">Write code/g)).toHaveLength(1);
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

  it("leaves the runs' heading to a viewer like to an admin", () => {
    const runs = (admin: boolean) => page({ view: "teamAgent", agentId: "pr-reviewer" }, admin).split("Recent runs")[1];
    expect(runs(false)).toBeDefined();
    expect(runs(false)).toBe(runs(true));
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
    const list = (signInKnown: boolean) => renderToStaticMarkup(createElement(RuntimesList, { runtimes: { kind: "ready", value: { agents: signInKnown ? fixtureAgents() : fixtureAgents(null), signInKnown } }, controls: null }));
    expect(list(true)).toContain("Installed and signed in.");
    expect(list(true)).toContain("termloopctl agent install --agent codex");
    expect(list(false)).toContain("Only an admin device can see whether a program is signed in");
  });
});

describe("the outside tools", () => {
  const lists = (list = FIXTURE_OUTSIDE_TOOLS, admin = true) => renderToStaticMarkup(createElement(ToolLists, { list, problem: null, ...(admin ? { onAllow: () => {}, onAllowService: () => {} } : {}) }));

  it("lists each service with its state and ticks only what is allowed", () => {
    const html = lists();
    expect(html).toContain("Agents account");
    for (const said of ["Connected", "Needs sign-in", "Failed", "2 of 6 allowed", "0 of 3 allowed", "1 of 2 allowed", "Agents that change code use none of this", "release-notes"]) expect(html).toContain(said);
    expect(html.match(/type="checkbox" checked/g)).toHaveLength(4);
    // An older server knows no whole services.
    const { allowedServices: _whole, ...older } = FIXTURE_OUTSIDE_TOOLS;
    expect(lists({ ...older, allowed: [] })).not.toContain("checked");
  });

  it("keeps an allowed tool that is gone, so it can be taken back, and says why nothing was read", () => {
    const html = lists({ ...FIXTURE_OUTSIDE_TOOLS, services: [], failure: "timedOut" });
    expect(html).toContain("did not list its tools in time");
    expect(html).toContain("Chat: send_message");
    expect(html).toContain("not offered by the account now");
  });

  it("lists the services allowed as a whole, connected or not", () => {
    const html = lists({ ...FIXTURE_OUTSIDE_TOOLS, allowed: [], allowedServices: ["New Relic", "Chat"] });
    expect(html).toContain('New Relic<span class="quiet">, not connected yet</span>');
    expect(html).toContain("All allowed");
    // Both services, and the six tools of the one that is connected.
    expect(html.match(/type="checkbox"[^>]* checked/g)).toHaveLength(8);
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

  it("leads to the agents and the server, and edits only for a full-scope connection", () => {
    const source = { getState: () => state, subscribe: () => () => {}, team: PORT };
    const menu = renderToStaticMarkup(createElement(App, { source }));
    for (const view of ["teamAgents", "github"] as const) expect(menu).toContain(`href="${routeHref({ view })}"`);
    for (const view of ["teamTools", "teamRuntimes"] as const) expect(page({ view: "teamAgents" }, false)).toContain(`href="${routeHref({ view })}"`);
    expect(page({ view: "teamAgents" }, false)).not.toContain("ask=new-agent");
    expect(page({ view: "teamAgents" }, true)).toContain("ask=new-agent");
    expect(teamAccessFor(source, state)).toMatchObject({ admin: true, connected: true });
    expect(teamAccessFor(source, { ...state, identity: { kind: "reported", identity: VIEWER } }).admin).toBe(false);
    expect(teamAccessFor(source, { ...state, identity: { kind: "unreported" } }).admin).toBe(false);
  });

  it("never says evaluator on the new pages", () => {
    const pages = ([{ view: "teamAgents" }, { view: "teamAgent", agentId: "pr-reviewer" }, { view: "teamAgent", agentId: "agent-release-notes" }, { view: "teamMembers" }, { view: "teamRuntimes" }] satisfies TeamRoute[])
      .flatMap((route) => [page(route, true), page(route, false)]);
    for (const html of pages) expect(html.toLowerCase()).not.toContain("evaluator");
  });
});
