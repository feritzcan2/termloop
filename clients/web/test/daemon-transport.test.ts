import { CONTRACT_IDENTITY } from "@termloop/contract/current";
import { describe, expect, it } from "vitest";
import { AccessFailure, openControlConnection, sameOriginEndpoints } from "../src/renderer/access/access-connection.js";
import { createBrowserAccess } from "../src/renderer/access/browser-access.js";
import { createMemoryCredentialStore, type DeviceCredential } from "../src/renderer/access/credential-store.js";
import { signWithDeviceKey } from "../src/renderer/access/device-key.js";
import { reduceProjection, INITIAL_PROJECTION, type ProjectionState } from "../src/renderer/state/projection-store.js";
import type { TeamsSnapshot } from "../src/renderer/state/teams-snapshot.js";
import { DASHBOARD_METHODS, loadDaemonSnapshot } from "../src/renderer/transport/daemon/daemon-snapshot.js";
import { createDaemonTransport, DASHBOARD_TOPICS, NOT_IN_TEAMS_MODE } from "../src/renderer/transport/daemon/daemon-transport.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import type { TeamsTransportEvent } from "../src/renderer/transport/teams-transport.js";
import { ControlFailure, FakeAccessServer, ManualTimers, settle } from "./fake-access-server.js";

const subtle = globalThis.crypto.subtle;
const ENDPOINTS = sameOriginEndpoints({ protocol: "https:", host: "teams.example.com" });
// The fixture carries a hostile `javascript:` pull-request URL to test
// rendering; the contract's own validation rejects it, so the fake daemon
// serves a copy with a valid URL (the hostile title and branch stay).
const DEMO: TeamsSnapshot = (() => {
  const snapshot = demoSnapshot(Date.UTC(2026, 11, 21, 12, 0));
  return {
    ...snapshot,
    projects: snapshot.projects.map((project) => ({
      ...project,
      pullRequestCandidates: project.pullRequestCandidates.map((candidate) => (
        candidate.url.startsWith("https://github.com/")
          ? candidate
          : { ...candidate, url: `https://github.com/${candidate.repositoryOwner}/${candidate.repositoryName}/pull/${candidate.number}` }
      )),
    })),
  };
})();

/** Serves a dashboard snapshot through the read methods, as the daemon
    would. Tasks are split into pages of two to exercise paging. */
function serve(server: FakeAccessServer, snapshot: TeamsSnapshot): void {
  const byProject = new Map(snapshot.projects.map((project) => [project.project.id, project]));
  const project = (params: Record<string, unknown>) => byProject.get(String(params["projectId"]))!;
  server.handle("control.subscribe", (params) => ({ topics: params["topics"], stateRevision: 1, observationSequence: 1, runtimeEpoch: 1 }));
  server.handle("project.list", () => snapshot.projects.map((value) => value.project));
  server.handle("session.list", () => snapshot.projects.flatMap((value) => value.sessions ?? []));
  server.handle("teamAgent.list", () => snapshot.teamAgents);
  server.handle("task.list", (params) => {
    const tasks = project(params).tasks;
    const start = params["cursor"] ? Number(params["cursor"]) : 0;
    const next = start + 2 < tasks.length ? String(start + 2) : null;
    return { items: tasks.slice(start, start + 2), next_cursor: next };
  });
  server.handle("playbook.get", (params) => ({ playbook: project(params).playbook, stateRevision: 1 }));
  server.handle("playbook.runtime", (params) => {
    const runtime = project(params).runtime;
    return runtime ?? new ControlFailure("notFound", "no playbook");
  });
  server.handle("taskSource.list", (params) => ({ sources: [], pullRequestSources: project(params).pullRequestSources, stateRevision: 1, observationSequence: 1 }));
  server.handle("developer.list", (params) => project(params).developers);
  server.handle("taskSource.candidateList", (params) => {
    const owner = snapshot.projects.find((value) => value.pullRequestSources.some((source) => source.id === params["sourceId"]))!;
    return {
      sourceId: params["sourceId"],
      candidates: [],
      pullRequestCandidates: owner.pullRequestCandidates.filter((candidate) => candidate.sourceId === params["sourceId"]),
      lastSuccessfulAtEpochMs: null,
      stateRevision: 1,
      observationSequence: 1,
    };
  });
}

async function paired(server: FakeAccessServer, scope: "readOnly" | "full" = "readOnly"): Promise<DeviceCredential> {
  server.issueCode("ABCD-EF23", scope);
  const access = createBrowserAccess({
    environment: { isSecureContext: true, subtle, hasIndexedDb: true },
    store: createMemoryCredentialStore(),
    socketFactory: server.factory,
    endpoints: ENDPOINTS,
  });
  return access.pair({ pairingCode: "ABCD-EF23" });
}

function harness(server: FakeAccessServer, credential: DeviceCredential, overrides: { random?: () => number } = {}) {
  const timers = new ManualTimers();
  const events: TeamsTransportEvent[] = [];
  const problems: AccessFailure[] = [];
  const scopes: string[] = [];
  const transport = createDaemonTransport({
    connect: () => openControlConnection({
      socketFactory: server.factory,
      url: ENDPOINTS.controlUrl,
      deviceId: credential.deviceId,
      serverFingerprint: credential.serverFingerprint,
      sign: (transcript) => signWithDeviceKey(subtle, credential.privateKey, transcript),
    }),
    onAuthenticated: (scope) => scopes.push(scope),
    onAccessProblem: (failure) => problems.push(failure),
    now: () => 42,
    setTimer: timers.setTimer,
    clearTimer: timers.clearTimer,
    random: overrides.random ?? (() => 0.999),
  });
  const unsubscribe = transport.subscribe((event) => events.push(event));
  const state = (): ProjectionState => events.reduce(reduceProjection, INITIAL_PROJECTION);
  const snapshots = () => events.filter((event): event is Extract<TeamsTransportEvent, { kind: "snapshot" }> => event.kind === "snapshot");
  return { timers, events, problems, scopes, unsubscribe, state, snapshots };
}

describe("snapshot assembly", () => {
  it("rebuilds the dashboard snapshot from the read methods", async () => {
    const server = new FakeAccessServer();
    serve(server, DEMO);
    const credential = await paired(server);
    const connection = await openControlConnection({
      socketFactory: server.factory,
      url: ENDPOINTS.controlUrl,
      deviceId: credential.deviceId,
      serverFingerprint: credential.serverFingerprint,
      sign: (transcript) => signWithDeviceKey(subtle, credential.privateKey, transcript),
    });
    const snapshot = await loadDaemonSnapshot(connection, () => 7);
    expect(snapshot.observedAtEpochMs).toBe(7);
    expect(snapshot.unavailable).toBeUndefined();
    expect(snapshot.projects.map((value) => value.project.id)).toEqual(DEMO.projects.map((value) => value.project.id));
    for (const [index, project] of snapshot.projects.entries()) {
      const expected = DEMO.projects[index]!;
      expect(project.tasks).toEqual(expected.tasks);
      expect(project.playbook).toEqual(expected.playbook);
      expect(project.runtime).toEqual(expected.runtime);
      expect(project.pullRequestSources).toEqual(expected.pullRequestSources);
      expect(project.pullRequestCandidates).toEqual(expected.pullRequestCandidates);
      expect(project.sessions).toEqual(expected.sessions);
      expect(project.developers).toEqual(expected.developers);
      // No daemon source for a pull request's head commit yet.
      expect(project.changeFacts).toBeUndefined();
    }
    // Paging walked every page.
    const largest = Math.max(...DEMO.projects.map((value) => value.tasks.length));
    expect(server.calls.filter((method) => method === "task.list").length).toBeGreaterThanOrEqual(Math.ceil(largest / 2));
    connection.close();
  });

  it("leaves a refused part empty, lists it, and keeps the rest", async () => {
    const server = new FakeAccessServer();
    serve(server, DEMO);
    server.deny("playbook.runtime");
    const credential = await paired(server);
    const connection = await openControlConnection({
      socketFactory: server.factory,
      url: ENDPOINTS.controlUrl,
      deviceId: credential.deviceId,
      serverFingerprint: credential.serverFingerprint,
      sign: (transcript) => signWithDeviceKey(subtle, credential.privateKey, transcript),
    });
    const snapshot = await loadDaemonSnapshot(connection, () => 7);
    expect(snapshot.projects.every((project) => project.runtime === null)).toBe(true);
    expect(snapshot.projects.map((project) => project.tasks.length)).toEqual(DEMO.projects.map((project) => project.tasks.length));
    expect(snapshot.projects.map((project) => project.playbook)).toEqual(DEMO.projects.map((project) => project.playbook));
    expect(snapshot.unavailable).toEqual([{ method: "playbook.runtime", projectIds: DEMO.projects.map((value) => value.project.id).sort() }]);
    connection.close();
  });

  it("fails as a whole when the Project list itself is refused", async () => {
    const server = new FakeAccessServer();
    serve(server, DEMO);
    server.deny("project.list");
    const credential = await paired(server);
    const connection = await openControlConnection({
      socketFactory: server.factory,
      url: ENDPOINTS.controlUrl,
      deviceId: credential.deviceId,
      serverFingerprint: credential.serverFingerprint,
      sign: (transcript) => signWithDeviceKey(subtle, credential.privateKey, transcript),
    });
    await expect(loadDaemonSnapshot(connection, () => 7)).rejects.toThrow(/not allowed/);
    connection.close();
  });
});

describe("the daemon transport", () => {
  it("connects, signs in, delivers one snapshot and never sends a changing command", async () => {
    const server = new FakeAccessServer();
    serve(server, DEMO);
    const credential = await paired(server);
    const { timers, events, scopes, state, unsubscribe } = harness(server, credential);
    expect(events).toEqual([]);
    await timers.advance(0);
    expect(events[0]).toEqual({ kind: "connecting" });
    expect(state().phase).toBe("live");
    expect(state().snapshot?.projects).toHaveLength(DEMO.projects.length);
    expect(scopes).toEqual(["readOnly"]);
    for (const method of server.calls) expect(DASHBOARD_METHODS).toContain(method);
    unsubscribe();
  });

  it("subscribes to change notifications for every Project and reloads on one", async () => {
    const server = new FakeAccessServer();
    serve(server, DEMO);
    const credential = await paired(server);
    const { timers, snapshots, unsubscribe } = harness(server, credential);
    await timers.advance(1_000);
    const control = server.openControlSockets()[0]!;
    const subscriptions = control.received.filter((message) => message["method"] === "control.subscribe");
    expect(subscriptions.at(-1)?.["params"]).toEqual({ topics: [...DASHBOARD_TOPICS], projectIds: DEMO.projects.map((value) => value.project.id).sort() });
    const before = snapshots().length;
    const listsBefore = server.calls.filter((method) => method === "project.list").length;
    // A burst of notifications becomes one reload after the debounce.
    server.invalidate(["task"]);
    server.invalidate(["playbook"]);
    server.invalidate(["session"]);
    await timers.advance(100);
    expect(snapshots().length).toBe(before);
    await timers.advance(300);
    expect(snapshots().length).toBe(before + 1);
    expect(server.calls.filter((method) => method === "project.list").length).toBe(listsBefore + 1);
    // Notifications for topics the dashboard does not show cause nothing.
    server.invalidate(["session"]);
    await timers.advance(1_000);
    expect(snapshots().length).toBe(before + 1);
    unsubscribe();
  });

  it("falls back to polling when the subscription is refused", async () => {
    const server = new FakeAccessServer();
    serve(server, DEMO);
    server.deny("control.subscribe");
    const credential = await paired(server);
    const { timers, snapshots, state, unsubscribe } = harness(server, credential);
    await timers.advance(0);
    expect(state().phase).toBe("live");
    const first = snapshots().length;
    await timers.advance(15_000);
    expect(snapshots().length).toBe(first + 1);
    unsubscribe();
  });

  it("keeps a safety reload while notifications flow", async () => {
    const server = new FakeAccessServer();
    serve(server, DEMO);
    const credential = await paired(server);
    const { timers, snapshots, unsubscribe } = harness(server, credential);
    await timers.advance(1_000);
    const settled = snapshots().length;
    await timers.advance(59_000);
    expect(snapshots().length).toBe(settled);
    await timers.advance(2_000);
    expect(snapshots().length).toBe(settled + 1);
    unsubscribe();
  });

  it("says when the server is not in Teams mode, asks it for nothing else, and goes on once it is", async () => {
    const server = new FakeAccessServer();
    serve(server, DEMO);
    let serverMode = "desktop";
    server.handle("system.version", () => ({ product: "TermLoop", version: "1.0.0", protocolVersion: CONTRACT_IDENTITY, serverMode }));
    const credential = await paired(server);
    const { timers, state, unsubscribe } = harness(server, credential);
    await timers.advance(0);
    expect(state()).toMatchObject({ phase: "unavailable", message: NOT_IN_TEAMS_MODE, retrying: true });
    expect(server.calls).toEqual(["system.version"]);
    serverMode = "teams";
    await timers.advance(timers.pending()[0]!);
    expect(state().phase).toBe("live");
    unsubscribe();
  });

  it("marks the snapshot stale on a drop and reconnects with growing, capped backoff", async () => {
    const server = new FakeAccessServer();
    serve(server, DEMO);
    const credential = await paired(server);
    // random 0.5 puts each delay at three quarters of its doubling window.
    const { timers, state, events, unsubscribe } = harness(server, credential, { random: () => 0.5 });
    await timers.advance(1_000);
    expect(state().phase).toBe("live");
    server.down = true;
    server.dropAll();
    await settle();
    expect(state().phase).toBe("unavailable");
    expect(state().retrying).toBe(true);
    expect(state().snapshot).not.toBeNull();
    const delays: number[] = [];
    for (let attempt = 0; attempt < 7; attempt += 1) {
      const pending = timers.pending();
      delays.push(pending[0]!);
      await timers.advance(pending[0]!);
    }
    expect(delays).toEqual([750, 1_500, 3_000, 6_000, 12_000, 22_500, 22_500]);
    expect(events.filter((event) => event.kind === "connecting")).toHaveLength(1);
    server.down = false;
    await timers.advance(timers.pending()[0]!);
    expect(state().phase).toBe("live");
    // A successful reconnect resets the backoff.
    server.down = true;
    server.dropAll();
    await settle();
    expect(timers.pending()[0]).toBe(750);
    unsubscribe();
  });

  it("jitters the reconnect delay into the upper half of its window", async () => {
    const server = new FakeAccessServer();
    serve(server, DEMO);
    const credential = await paired(server);
    const { timers, unsubscribe } = harness(server, credential, { random: () => 0 });
    await timers.advance(1_000);
    server.dropAll();
    await settle();
    expect(timers.pending()[0]).toBe(500);
    unsubscribe();
  });

  it("stops and reports a revoked device instead of retrying", async () => {
    const server = new FakeAccessServer();
    serve(server, DEMO);
    const credential = await paired(server);
    const { timers, state, problems, unsubscribe } = harness(server, credential);
    await timers.advance(1_000);
    server.revoke(credential.deviceId);
    await settle();
    expect(state().phase).toBe("unavailable");
    await timers.advance(timers.pending()[0] ?? 0);
    expect(problems.map((problem) => problem.kind)).toEqual(["credentialRejected"]);
    expect(state().retrying).toBe(false);
    expect(timers.pending()).toEqual([]);
    unsubscribe();
  });

  it("stops and reports a changed server fingerprint", async () => {
    const server = new FakeAccessServer();
    serve(server, DEMO);
    const credential = await paired(server);
    server.fingerprint = `sha256:${"9".repeat(64)}`;
    const { timers, state, problems, unsubscribe } = harness(server, credential);
    await timers.advance(0);
    expect(problems.map((problem) => problem.kind)).toEqual(["fingerprintChanged"]);
    expect(state()).toMatchObject({ phase: "unavailable", retrying: false, snapshot: null });
    unsubscribe();
  });

  it("delivers nothing after unsubscribe and closes its connection", async () => {
    const server = new FakeAccessServer();
    serve(server, DEMO);
    const credential = await paired(server);
    const { timers, events, unsubscribe } = harness(server, credential);
    await timers.advance(1_000);
    const count = events.length;
    unsubscribe();
    await settle();
    expect(server.openControlSockets()).toEqual([]);
    server.invalidate(["task"]);
    await timers.advance(120_000);
    expect(events.length).toBe(count);
  });
});
