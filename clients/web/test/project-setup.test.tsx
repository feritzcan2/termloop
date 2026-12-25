import type { AgentCapabilityDto } from "@termloop/contract/current";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { openControlConnection, sameOriginEndpoints } from "../src/renderer/access/access-connection.js";
import { createBrowserAccess } from "../src/renderer/access/browser-access.js";
import { createMemoryCredentialStore } from "../src/renderer/access/credential-store.js";
import { signWithDeviceKey } from "../src/renderer/access/device-key.js";
import type { ConnectionIdentity } from "../src/renderer/state/decision.js";
import { defaultBranches, originBranches, repositoryInputProblem, setUpProject } from "../src/renderer/state/project-setup.js";
import { INITIAL_PROJECTION, reduceProjection, type ProjectionState } from "../src/renderer/state/projection-store.js";
import { parseRoute, routeHref } from "../src/renderer/state/route.js";
import { agentChoices, githubCheck, readinessBlocks } from "../src/renderer/state/server-readiness.js";
import { DASHBOARD_METHODS } from "../src/renderer/transport/daemon/daemon-snapshot.js";
import { createDaemonTransport } from "../src/renderer/transport/daemon/daemon-transport.js";
import { PROJECT_SETUP_METHODS, setupAllowed } from "../src/renderer/transport/daemon/project-setup.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { createFixtureTransport } from "../src/renderer/transport/fixture/fixture-transport.js";
import type { TeamsTransportEvent } from "../src/renderer/transport/teams-transport.js";
import { AddProjectView } from "../src/renderer/ui/AddProject.js";
import { App, setupFor } from "../src/renderer/ui/App.js";
import { ControlFailure, FakeAccessServer, ManualTimers } from "./fake-access-server.js";

const NOW = Date.UTC(2026, 11, 21, 12, 0);
const subtle = globalThis.crypto.subtle;
const ENDPOINTS = sameOriginEndpoints({ protocol: "https:", host: "teams.example.com" });
const ADMIN: ConnectionIdentity = { origin: "device", scope: "full", device: { deviceId: "a".repeat(32), deviceName: "Ayşe" } };
const VIEWER: ConnectionIdentity = { origin: "device", scope: "readOnly", device: { deviceId: "b".repeat(32), deviceName: "Laptop" } };
const PROJECT = { id: "8f0b4c1e-0000-4000-8000-000000000001", name: "repo", folder_path: "/state/teams-repositories/octo/repo" };

function capability(agentId: string, available: boolean): AgentCapabilityDto {
  return {
    agent_id: agentId, label: agentId === "claude" ? "Claude Code" : "Codex", available, version: null, integration_level: "full", degraded_reason: null,
    models: agentId === "claude" ? ["claude-opus", "claude-sonnet"] : ["gpt"], permissions: ["plan"], reasoning: ["default"],
    observation_supported: true, quick_action_supported: true, tracked_helpers_supported: true, resume_supported: true, native_fork_supported: false,
  };
}

function auth(agentId: "claude" | "codex", authState: "signedIn" | "signedOut" | "unknown") {
  return { agentId, label: agentId, installed: true, version: null, authState, installSupported: true, busy: false, operation: null, accountId: "default" } as const;
}

function milestoneDraft(id: string, title: string, baseBranch: string | null) {
  return {
    id, title, gate: "automatic", completeWhen: `${title}.`, whileWaiting: { mode: "off", instructions: "" }, retryDelaySeconds: 600, approver: null,
    deterministicCheck: baseBranch ? { kind: "changeReachedBranch", baseBranch } : null, agentReport: "off",
  };
}

const AUTOMATION = { workflowId: null, projectId: PROJECT.id, createWorktree: false, worktreePrefix: "task", baseRef: null, agentId: null, model: null, permission: null, reasoning: null, kickoffMessage: null };

/** A fake daemon for the setup calls, signed in with `scope`. */
async function signedIn(scope: "full" | "readOnly", identity: ConnectionIdentity) {
  const server = new FakeAccessServer();
  const sent: Record<string, Record<string, unknown>[]> = {};
  const record = (method: string, params: Record<string, unknown>) => { (sent[method] ??= []).push(params); };
  let pullRequestSources: unknown[] = [];
  server.handle("system.connectionIdentity", () => identity);
  server.handle("control.subscribe", (params) => ({ topics: params["topics"], stateRevision: 1, observationSequence: 1, runtimeEpoch: 1 }));
  server.handle("project.list", () => []);
  server.handle("integration.statusList", () => ({ integrations: [{ provider: "github", target: "github.com", state: "connected", account: "octo", credentialSource: "cli", capabilities: [], retryAfterEpochMs: null, checkedAtEpochMs: 1 }] }));
  server.handle("agent.capabilityList", () => [capability("claude", true), capability("codex", false)]);
  server.handle("agent.authStatusList", () => [auth("claude", "signedIn")]);
  server.handle("project.cloneGitHubRepository", (params) => { record("project.cloneGitHubRepository", params); return PROJECT; });
  server.handle("project.listLocalBranches", () => ({
    repository_root: PROJECT.folder_path, branches: [], truncated: false, base_branches_truncated: false,
    base_branches: [
      { name: "origin/HEAD", exact_ref: "refs/remotes/origin/HEAD" },
      { name: "origin/development", exact_ref: "refs/remotes/origin/development" },
      { name: "origin/master", exact_ref: "refs/remotes/origin/master" },
      { name: "upstream/master", exact_ref: "refs/remotes/upstream/master" },
    ],
  }));
  server.handle("taskSource.list", () => ({ sources: [], pullRequestSources, stateRevision: 7, observationSequence: 1 }));
  server.handle("taskSource.pullRequestCreate", (params) => {
    record("taskSource.pullRequestCreate", params);
    return new ControlFailure("operationFailed", "stop here");
  });
  server.handle("playbook.template", (params) => {
    record("playbook.template", params);
    return { activePipelineName: "Pull request to master", milestones: [milestoneDraft("pr-review", "PR review", null), milestoneDraft("merged-to-master", "Merged to master", "master")], savedPipelines: [] };
  });
  server.handle("playbook.get", () => ({ playbook: null, stateRevision: 8 }));
  server.handle("playbook.update", (params) => { record("playbook.update", params); return new ControlFailure("operationFailed", "stop here"); });
  server.handle("project.taskAutomationGet", () => ({ configuration: AUTOMATION, stateRevision: 9 }));
  server.handle("project.taskAutomationSet", (params) => { record("project.taskAutomationSet", params); return { configuration: { ...AUTOMATION, ...params }, stateRevision: 10 }; });
  server.issueCode("ABCD-EF23", scope);
  const access = createBrowserAccess({ environment: { isSecureContext: true, subtle, hasIndexedDb: true }, store: createMemoryCredentialStore(), socketFactory: server.factory, endpoints: ENDPOINTS });
  const credential = await access.pair({ pairingCode: "ABCD-EF23" });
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
  return {
    server, transport, sent, unsubscribe,
    succeedWrites: () => {
      server.handle("taskSource.pullRequestCreate", (params) => {
        record("taskSource.pullRequestCreate", params);
        return { source: { ...demoSnapshot(NOW).projects[0]!.pullRequestSources[0]!, projectId: String(params["projectId"]) }, stateRevision: 8 };
      });
      server.handle("playbook.update", (params) => {
        record("playbook.update", params);
        return { playbook: demoSnapshot(NOW).projects[0]!.playbook, stateRevision: 9 };
      });
    },
    existingSource: () => { pullRequestSources = [demoSnapshot(NOW).projects[0]!.pullRequestSources[0]]; },
  };
}

describe("the setup allowlist", () => {
  it("lets only a connection the server reported full send setup calls", () => {
    for (const method of PROJECT_SETUP_METHODS) {
      expect(setupAllowed(method, "full", ADMIN)).toBe(true);
      expect(setupAllowed(method, "readOnly", VIEWER)).toBe(false);
      expect(setupAllowed(method, "full", VIEWER)).toBe(false);
      expect(setupAllowed(method, "readOnly", ADMIN)).toBe(false);
      expect(setupAllowed(method, "full", null)).toBe(false);
    }
    for (const method of ["project.create", "project.delete", "access.pairCreate", "system.shutdown", "playbook.taskPositionSet"]) {
      expect(setupAllowed(method, "full", ADMIN)).toBe(false);
    }
  });

  it("refuses for a viewer at run time without sending anything", async () => {
    const { transport, server, unsubscribe } = await signedIn("readOnly", VIEWER);
    expect(await transport.setup!.cloneRepository("octo/repo")).toEqual({ ok: false, message: "This device can only view, so it cannot add Projects." });
    expect((await transport.setup!.readiness()).ok).toBe(false);
    for (const method of server.calls) expect(DASHBOARD_METHODS).toContain(method);
    unsubscribe();
  });
});

describe("server readiness", () => {
  it("reads GitHub sign-in the way teams status does", () => {
    expect(githubCheck([{ provider: "github", target: "github.com", state: "connected", account: "octo", credentialSource: "cli", capabilities: [], retryAfterEpochMs: null, checkedAtEpochMs: 1 }]).ok).toBe(true);
    const signedOut = githubCheck([{ provider: "github", target: "github.com", state: "notAuthenticated", account: null, credentialSource: null, capabilities: [], retryAfterEpochMs: null, checkedAtEpochMs: 1 }]);
    expect(signedOut).toMatchObject({ ok: false, next: expect.stringContaining("gh auth login") });
    expect(signedOut.next).toContain("gh auth setup-git");
    expect(githubCheck([]).ok).toBe(false);
    expect(githubCheck(null).ok).toBeNull();
    expect(githubCheck([{ provider: "github", target: "github.com", state: "notInstalled", account: null, credentialSource: null, capabilities: [], retryAfterEpochMs: null, checkedAtEpochMs: 1 }]).next).toContain("Install the GitHub CLI");
  });

  it("says what to run for an agent that is missing or signed out", () => {
    const [claude, codex] = agentChoices([capability("claude", true), capability("codex", false)], [auth("claude", "signedOut")]);
    expect(claude).toMatchObject({ usable: false, check: { ok: false, next: "termloopctl agent login --agent claude" } });
    expect(codex).toMatchObject({ usable: false, check: { ok: false, next: expect.stringContaining("termloopctl agent install --agent codex") } });
    const [ready] = agentChoices([capability("claude", true)], [auth("claude", "signedIn")]);
    expect(ready).toMatchObject({ usable: true, check: { ok: true } });
    const [unknown] = agentChoices([capability("claude", true)], null);
    expect(unknown).toMatchObject({ usable: true, check: { ok: null } });
    expect(readinessBlocks({ github: { ok: true, title: "", detail: "" }, agents: [claude!, codex!] })).toBe(true);
    expect(readinessBlocks({ github: { ok: false, title: "", detail: "" }, agents: [ready!] })).toBe(true);
    expect(readinessBlocks({ github: { ok: null, title: "", detail: "" }, agents: [ready!] })).toBe(false);
  });
});

describe("the wizard's inputs", () => {
  it("accepts github.com repositories only, before asking the server", () => {
    for (const value of ["octo/repo", " https://github.com/octo/repo.git ", "https://github.com/octo/repo/"]) expect(repositoryInputProblem(value)).toBeNull();
    for (const value of ["", "octo", "git@github.com:octo/repo.git", "https://gitlab.com/octo/repo", "https://user@github.com/octo/repo", "file:///etc/passwd", "octo/repo/tree/main", "../repo"]) {
      expect(repositoryInputProblem(value)).not.toBeNull();
    }
  });

  it("follows the usual pair in merge order, always with the repository's own default", () => {
    const list = (own: string | null, ...names: string[]) => ({
      repository_root: "/r", truncated: false, base_branches_truncated: false,
      branches: own ? [{ name: own, exact_ref: `refs/heads/${own}` }] : [],
      base_branches: [...names.map((name) => ({ name: `origin/${name}`, exact_ref: `refs/remotes/origin/${name}` })), { name: "fork/main", exact_ref: "refs/remotes/fork/main" }],
    });
    expect(originBranches(list(null, "HEAD", "master", "development"))).toEqual(["master", "development"]);
    expect(defaultBranches(list(null, "master", "development"))).toEqual(["development", "master"]);
    expect(defaultBranches(list("main", "feature", "main"))).toEqual(["main"]);
    expect(defaultBranches(list("main", "develop", "main", "master"))).toEqual(["develop", "main"]);
    expect(defaultBranches(list("dev", "develop", "dev", "main"))).toEqual(["dev", "main"]);
    expect(defaultBranches(list("trunk", "develop", "main", "trunk"))).toEqual(["trunk"]);
    expect(defaultBranches(list(null, "one", "two"))).toEqual(["one"]);
    expect(defaultBranches(list(null))).toEqual([]);
  });

  it("routes #/add-project", () => {
    expect(parseRoute("#/add-project")).toEqual({ view: "addProject" });
    expect(routeHref({ view: "addProject" })).toBe("#/add-project");
    const named = { view: "addProject", repository: "acme/widgets" } as const;
    expect(parseRoute(routeHref(named))).toEqual(named);
    expect(parseRoute("#/add-project?repository=https%3A%2F%2Fevil.example%2Fa%2Fb")).toEqual({ view: "addProject" });
    expect(parseRoute("#/add-project/x")).toEqual({ view: "overview" });
  });
});

describe("adding a Project through the daemon transport", () => {
  it("clones, lists branches and applies the setup with the existing operations", async () => {
    const { transport, sent, succeedWrites, unsubscribe } = await signedIn("full", ADMIN);
    const setup = transport.setup!;
    const readiness = await setup.readiness();
    expect(readiness.ok && readiness.value.github.ok).toBe(true);
    expect(readiness.ok && readiness.value.agents.filter((agent) => agent.usable).map((agent) => agent.agentId)).toEqual(["claude"]);
    expect(await setup.cloneRepository("octo/repo")).toEqual({ ok: true, value: PROJECT });
    expect(sent["project.cloneGitHubRepository"]).toEqual([{ repository: "octo/repo" }]);
    expect(await setup.defaultBranches(PROJECT.id)).toEqual({ ok: true, value: ["development", "master"] });

    const plan = { projectId: PROJECT.id, trackedBranches: ["development", "master"], agentId: "claude" };
    // A failed step is reported, and running finish again picks up there.
    const failed = await setup.finish(plan);
    expect(failed).toEqual({ ok: false, message: "Applying the setup failed: stop here" });
    succeedWrites();
    expect(await setup.finish(plan)).toEqual({ ok: true, value: null });
    expect(sent["taskSource.pullRequestCreate"]!.at(-1)).toEqual({
      projectId: PROJECT.id, name: "Pull requests", trackedBranches: ["development", "master"], importPolicy: "autoAdd",
      autoImportActiveTaskLimit: 5, refreshIntervalSeconds: 300, publishVerdicts: false, onlyEnabledDevelopers: true, expectedRevision: 7,
    });
    expect(sent["playbook.template"]!.at(-1)).toEqual({ template: "reviewAndMerges", trackedBranches: ["development", "master"] });
    expect(sent["playbook.update"]!.at(-1)).toMatchObject({ projectId: PROJECT.id, activePipelineName: "Pull request to master", expectedPlaybookRevision: 0, expectedRevision: 8 });
    expect(sent["project.taskAutomationSet"]).toEqual([{
      workflowId: null, projectId: PROJECT.id, createWorktree: true, worktreePrefix: "task", baseRef: "refs/remotes/origin/development",
      agentId: "claude", model: "claude-opus", permission: "plan", reasoning: "default", kickoffMessage: null, expectedRevision: 9,
    }]);
    unsubscribe();
  });

  it("keeps the pull-request source an earlier attempt created, with its branches", async () => {
    const { transport, sent, succeedWrites, existingSource, unsubscribe } = await signedIn("full", ADMIN);
    succeedWrites();
    existingSource();
    expect(await transport.setup!.finish({ projectId: "proj-payments", trackedBranches: ["main"], agentId: "claude" })).toEqual({ ok: true, value: null });
    expect(sent["taskSource.pullRequestCreate"]).toBeUndefined();
    expect(sent["playbook.template"]!.at(-1)).toMatchObject({ trackedBranches: ["development", "master"] });
    expect(sent["project.taskAutomationSet"]!.at(-1)).toMatchObject({ baseRef: "refs/remotes/origin/development" });
    unsubscribe();
  });

  it("gives a Project its defaults, and says why when it cannot", async () => {
    const { transport, sent, succeedWrites, server, unsubscribe } = await signedIn("full", ADMIN);
    succeedWrites();
    expect(await setUpProject(transport.setup!, PROJECT.id)).toEqual({ ok: true, value: null });
    expect(sent["taskSource.pullRequestCreate"]).toMatchObject([{ trackedBranches: ["development", "master"], publishVerdicts: false }]);
    server.handle("agent.authStatusList", () => [auth("claude", "signedOut")]);
    expect(await setUpProject(transport.setup!, PROJECT.id)).toEqual({ ok: false, message: "No agent on this server can run yet." });
    server.handle("project.listLocalBranches", () => ({ repository_root: "/r", branches: [], base_branches: [], truncated: false, base_branches_truncated: false }));
    expect(await setUpProject(transport.setup!, PROJECT.id)).toEqual({ ok: false, message: "The repository has no branches yet." });
    unsubscribe();
  });

  it("shows the daemon's refusal as written", async () => {
    const { transport, server, unsubscribe } = await signedIn("full", ADMIN);
    server.handle("project.cloneGitHubRepository", () => new ControlFailure("operationFailed", "this repository is already the Project \"repo\""));
    expect(await transport.setup!.cloneRepository("octo/repo")).toEqual({ ok: false, message: "Adding the repository failed: this repository is already the Project \"repo\"" });
    server.handle("project.cloneGitHubRepository", () => new ControlFailure("capabilityDenied", "no"));
    expect(await transport.setup!.cloneRepository("octo/repo")).toEqual({ ok: false, message: "The server does not allow this device to add Projects." });
    unsubscribe();
  });
});

describe("who is offered Add project", () => {
  const stateWith = (identity: ConnectionIdentity): ProjectionState => [
    { kind: "identity", identity: { kind: "reported", identity } },
    { kind: "snapshot", snapshot: { observedAtEpochMs: 1, projects: [] } },
  ].reduce((state, event) => reduceProjection(state, event as TeamsTransportEvent), INITIAL_PROJECTION);
  const source = (state: ProjectionState, withSetup: boolean) => ({
    getState: () => state, subscribe: () => () => undefined,
    ...(withSetup ? { setup: createFixtureTransport({ scenario: "admin" }).setup } : {}),
  });

  it("an admin on a source that can add, never a viewer", () => {
    expect(setupFor(source(stateWith(ADMIN), true), stateWith(ADMIN))).not.toBeNull();
    expect(setupFor(source(stateWith(VIEWER), true), stateWith(VIEWER))).toBeNull();
    expect(setupFor(source(stateWith(ADMIN), false), stateWith(ADMIN))).toBeNull();
    expect(createFixtureTransport({ scenario: "viewer" }).setup).toBeUndefined();
  });

  it("sets a server without Projects up for an admin only", () => {
    const admin = renderToStaticMarkup(createElement(App, { source: source(stateWith(ADMIN), true) }));
    expect(admin).toContain("First project");
    const viewer = renderToStaticMarkup(createElement(App, { source: source(stateWith(VIEWER), true) }));
    expect(viewer).not.toContain("First project");
  });

  it("asks only for the repository", () => {
    const setup = createFixtureTransport({ scenario: "admin" }).setup!;
    const html = renderToStaticMarkup(createElement(AddProjectView, { setup, connected: true }));
    expect(html.match(/<input/g)).toHaveLength(1);
    expect(html).toContain("GitHub repository");
    expect(html).toMatch(/type="submit"[^>]*>Add project</);
  });
});
