import { validateMethodResult } from "@termloop/contract/current";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import { openControlConnection, sameOriginEndpoints, type ControlConnection } from "../src/renderer/access/access-connection.js";
import { createBrowserAccess } from "../src/renderer/access/browser-access.js";
import { createMemoryCredentialStore, parseStoredCredential, type DeviceCredential } from "../src/renderer/access/credential-store.js";
import { signWithDeviceKey } from "../src/renderer/access/device-key.js";
import { findChange } from "../src/renderer/model/board-model.js";
import type { ChangeView } from "../src/renderer/model/change-model.js";
import { decisionChoices, planDecision } from "../src/renderer/model/decision-plan.js";
import { reasonProblem, type ConnectionIdentity, type DecisionOutcome, type PositionDecision } from "../src/renderer/state/decision.js";
import { INITIAL_PROJECTION, reduceProjection, type ProjectionState } from "../src/renderer/state/projection-store.js";
import type { TeamsSnapshot } from "../src/renderer/state/teams-snapshot.js";
import { DASHBOARD_METHODS } from "../src/renderer/transport/daemon/daemon-snapshot.js";
import { createDaemonTransport } from "../src/renderer/transport/daemon/daemon-transport.js";
import { DASHBOARD_WRITE_METHODS, dashboardWrites, WriteRefused, writeAllowed } from "../src/renderer/transport/daemon/dashboard-writes.js";
import { applyFixtureDecision } from "../src/renderer/transport/fixture/fixture-decide.js";
import { demoSnapshot, FIXTURE_ADMIN } from "../src/renderer/transport/fixture/fixture-data.js";
import { createFixtureTransport } from "../src/renderer/transport/fixture/fixture-transport.js";
import type { TeamsTransportEvent } from "../src/renderer/transport/teams-transport.js";
import { decisionControlsFor } from "../src/renderer/ui/App.js";
import { ChangeDetailView } from "../src/renderer/ui/ChangeDetail.js";
import { DecisionDialog, DecisionPanel, sendDecision } from "../src/renderer/ui/DecisionPanel.js";
import { ControlFailure, FakeAccessServer, ManualTimers, settle } from "./fake-access-server.js";

const NOW = Date.UTC(2026, 11, 21, 12, 0);
const subtle = globalThis.crypto.subtle;
const ENDPOINTS = sameOriginEndpoints({ protocol: "https:", host: "teams.example.com" });

const ADMIN: ConnectionIdentity = { origin: "device", scope: "full", device: { deviceId: "a".repeat(32), deviceName: "Ayşe" } };
const VIEWER: ConnectionIdentity = { origin: "device", scope: "readOnly", device: { deviceId: "b".repeat(32), deviceName: "Persistent laptop" } };

const recorded = async (): Promise<DecisionOutcome> => ({ kind: "recorded" });

function demoChange(taskId: string, snapshot: TeamsSnapshot = demoSnapshot(NOW)): ChangeView {
  const project = snapshot.projects.find((value) => value.tasks.some((task) => task.id === taskId))!;
  return findChange(snapshot, project.project.id, taskId)!;
}

describe("the write allowlist", () => {
  it("is one method, disjoint from the reads", () => {
    expect([...DASHBOARD_WRITE_METHODS]).toEqual(["playbook.taskPositionSet"]);
    for (const method of DASHBOARD_WRITE_METHODS) expect(DASHBOARD_METHODS as readonly string[]).not.toContain(method);
  });

  it("lets an admin send, never a viewer, and never an unlisted method", () => {
    expect(writeAllowed("playbook.taskPositionSet", "full", ADMIN)).toBe(true);
    expect(writeAllowed("playbook.taskPositionSet", "readOnly", VIEWER)).toBe(false);
    // Both reports must say full.
    expect(writeAllowed("playbook.taskPositionSet", "full", VIEWER)).toBe(false);
    expect(writeAllowed("playbook.taskPositionSet", "readOnly", ADMIN)).toBe(false);
    expect(writeAllowed("playbook.taskPositionSet", "full", null)).toBe(false);
    for (const method of ["playbook.update", "task.delete", "access.deviceRevoke", "project.list", "system.shutdown", "playbook.taskPositionSet "]) {
      expect(writeAllowed(method, "full", ADMIN)).toBe(false);
    }
  });

  it("refuses at run time without touching the connection", async () => {
    const call = vi.fn();
    const connection = { scope: "readOnly", call } as unknown as ControlConnection;
    const params = { projectId: "p", taskId: "t", passedMilestoneCount: 1, expectedPlaybookRevision: 1, expectedRevision: 1, reason: "x" };
    await expect(dashboardWrites(connection, VIEWER).call("playbook.taskPositionSet", params)).rejects.toBeInstanceOf(WriteRefused);
    await expect(dashboardWrites({ ...connection, scope: "full" } as ControlConnection, ADMIN).call("playbook.update" as "playbook.taskPositionSet", params)).rejects.toBeInstanceOf(WriteRefused);
    expect(call).not.toHaveBeenCalled();
  });
});

describe("a reason", () => {
  it("is required and bounded to the daemon's 600 bytes", () => {
    expect(reasonProblem("")).toMatch(/required/);
    expect(reasonProblem(" \n ")).toMatch(/required/);
    expect(reasonProblem("ok")).toBeNull();
    expect(reasonProblem("a".repeat(600))).toBeNull();
    expect(reasonProblem("a".repeat(601))).toMatch(/600 bytes/);
    // 300 two-byte characters are 600 bytes; one more is over.
    expect(reasonProblem("ş".repeat(300))).toBeNull();
    expect(reasonProblem("ş".repeat(301))).toMatch(/600 bytes/);
    expect(reasonProblem("tab\there")).toMatch(/tabs or control/);
    expect(reasonProblem("two\nlines")).toBeNull();
  });
});

describe("attribution in the change model", () => {
  it("names who passed a step by hand and why, for every reader", () => {
    const change = demoChange("task-rounding");
    const step = change.steps.find((value) => value.milestoneId === "verified-prod")!;
    expect(step.decidedBy).toBe("Ayşe Demir");
    expect(step.decisionReason).toMatch(/reconciled with the bank file/);
    expect(change.lastManualMove).toMatchObject({ by: "Ayşe Demir", direction: "forward", from: "5. Verified in production", to: "Done", earlierPipeline: false });
    // Steps nobody decided by hand carry no name.
    expect(change.steps[0]!.decidedBy).toBeNull();
  });

  it("cleans a hostile name and keeps a hostile reason as text", () => {
    const change = demoChange("task-rates");
    expect(change.lastManualMove?.by).toBe("Ravi <img src=x onerror=alert(1)>");
    expect(change.lastManualMove?.direction).toBe("backward");
    const markup = renderToStaticMarkup(createElement(ChangeDetailView, { change, now: NOW }));
    expect(markup).toContain("Last moved by hand");
    expect(markup).not.toMatch(/<img|<script/);
    expect(markup).toContain("&lt;script&gt;");
    expect(markup).not.toContain("\u202E");
  });

  it("shows attribution to a viewer, without any decision control", () => {
    const markup = renderToStaticMarkup(createElement(ChangeDetailView, { change: demoChange("task-rounding"), now: NOW }));
    expect(markup).toContain("Passed by Ayşe Demir");
    expect(markup).toContain("Ayşe Demir (by hand)");
    expect(markup).not.toContain("Decide by hand");
    expect(markup).not.toContain("<button");
  });
});

describe("who gets decision controls", () => {
  const live: ProjectionState = { ...INITIAL_PROJECTION, phase: "live" };
  const decide = async (): Promise<DecisionOutcome> => ({ kind: "recorded" });
  const source = { getState: () => live, subscribe: () => () => undefined, decide };

  it("only a source that can send, on a connection the server reported full", () => {
    expect(decisionControlsFor(source, { ...live, identity: { kind: "reported", identity: ADMIN } })).toMatchObject({ connected: true });
    expect(decisionControlsFor(source, { ...live, identity: { kind: "reported", identity: VIEWER } })).toBeNull();
    expect(decisionControlsFor(source, { ...live, identity: { kind: "pending" } })).toBeNull();
    expect(decisionControlsFor(source, { ...live, identity: { kind: "unreported" } })).toBeNull();
    expect(decisionControlsFor({ ...source, decide: undefined }, { ...live, identity: { kind: "reported", identity: ADMIN } })).toBeNull();
    expect(decisionControlsFor(source, { ...live, phase: "unavailable", identity: { kind: "reported", identity: ADMIN } })).toMatchObject({ connected: false });
  });

  it("offers pass, re-check and send back at a step; only send back when done; nothing when closed", () => {
    const atStep = decisionChoices(demoChange("task-rates"));
    expect(atStep).toMatchObject({ pass: true, recheck: true });
    expect(atStep.sendBackTargets.map((target) => target.label)).toEqual(["1. PR review", "2. Merged to development"]);
    const done = decisionChoices(demoChange("task-rounding"));
    expect(done).toMatchObject({ pass: false, recheck: false });
    expect(done.sendBackTargets).toHaveLength(5);
    const closed = { ...demoChange("task-rates"), closed: true };
    expect(decisionChoices(closed)).toEqual({ pass: false, recheck: false, sendBackTargets: [] });
  });

  it("spells out what will happen, and to which change, before sending", () => {
    const change = demoChange("task-rates");
    const pass = planDecision(change, "pass")!;
    expect(pass).toMatchObject({ title: "Pass 3. Verified on dev", from: "3. Verified on dev", to: "4. Reached master", fromPassedMilestoneCount: 2, toPassedMilestoneCount: 3, playbookRevision: 3 });
    const back = planDecision(change, "sendBack", 0)!;
    expect(back.toPassedMilestoneCount).toBe(0);
    expect(back.effects.join(" ")).toMatch(/lose their answers/);
    const recheck = planDecision(change, "recheck")!;
    expect(recheck.toPassedMilestoneCount).toBe(2);
    expect(recheck.effects.join(" ")).toMatch(/no hand-given "blocked" verdict/);
    expect(planDecision(change, "sendBack", 2)).toBeNull();
    const markup = renderToStaticMarkup(createElement(DecisionDialog, {
      change, plan: pass, decide: recorded, connected: true, onCancel: () => undefined, onDone: () => undefined,
    }));
    expect(markup).toContain("Round settlement totals with banker&#x27;s rounding");
    expect(markup).toContain("3. Verified on dev");
    expect(markup).toContain("4. Reached master");
    expect(markup).toContain('role="dialog"');
    // Nothing submits on Enter: no form, every button is a plain button.
    expect(markup).not.toContain("<form");
    expect(markup).not.toContain('type="submit"');
    expect(markup).toMatch(/<textarea[^>]*required=""[^>]*maxLength="600"|<textarea[^>]*maxLength="600"[^>]*required=""/);
    expect(markup).toContain(">Cancel</button>");
  });

  it("shows an admin the controls and a viewer none", () => {
    const change = demoChange("task-rates");
    const controls = { decide: async (): Promise<DecisionOutcome> => ({ kind: "recorded" }), connected: true };
    const admin = renderToStaticMarkup(createElement(ChangeDetailView, { change, now: NOW, decide: controls }));
    expect(admin).toContain("Decide by hand");
    expect(admin).toContain("Pass this step…");
    expect(admin).toContain("Re-check this step…");
    expect(admin).toContain("Send back…");
    const offline = renderToStaticMarkup(createElement(DecisionPanel, { change, controls: { ...controls, connected: false } }));
    expect(offline.match(/<button[^>]*disabled=""/g)).toHaveLength(3);
    const viewer = renderToStaticMarkup(createElement(ChangeDetailView, { change, now: NOW, decide: null }));
    expect(viewer).not.toContain("Decide by hand");
  });
});

describe("sending a decision", () => {
  const change = demoChange("task-rates");
  const plan = planDecision(change, "pass")!;

  it("sends nothing without a reason", async () => {
    const decide = vi.fn(async (): Promise<DecisionOutcome> => ({ kind: "recorded" }));
    expect(await sendDecision(change, plan, "   ", decide)).toMatchObject({ kind: "invalid" });
    expect(decide).not.toHaveBeenCalled();
  });

  it("sends exactly the planned move with the reason", async () => {
    const decide = vi.fn(async (_decision: PositionDecision): Promise<DecisionOutcome> => ({ kind: "recorded" }));
    expect(await sendDecision(change, plan, "Report matches.", decide)).toEqual({ kind: "recorded" });
    expect(decide).toHaveBeenCalledWith({
      projectId: "proj-payments", taskId: "task-rates", kind: "pass",
      fromPassedMilestoneCount: 2, toPassedMilestoneCount: 3, expectedPlaybookRevision: 3, reason: "Report matches.",
    });
  });

  it("hands back a refusal, and the dialog shows it as an alert", async () => {
    const refused = await sendDecision(change, plan, "x", async () => ({ kind: "refused", message: "The server refused the decision: nope. Nothing was changed." }));
    expect(refused).toEqual({ kind: "refused", message: "The server refused the decision: nope. Nothing was changed." });
    if (refused.kind !== "refused") throw new Error("expected a refusal");
    const markup = renderToStaticMarkup(createElement(DecisionDialog, {
      change, plan, decide: async () => refused, connected: true, onCancel: () => undefined, onDone: () => undefined,
      initialReason: "x", initialError: refused.message,
    }));
    expect(markup).toMatch(/role="alert"[^>]*>The server refused the decision: nope/);
  });

  it("treats a transport that throws as 'may or may not have applied'", async () => {
    const result = await sendDecision(change, plan, "x", async () => { throw new Error("socket gone"); });
    expect(result.kind).toBe("disconnected");
    expect(result.kind === "disconnected" && result.message).toMatch(/may or may not/);
  });

  it("disables confirming once the change moved under the dialog", () => {
    const movedChange: ChangeView = { ...change, decisionBasis: { playbookRevision: 3, passedMilestoneCount: 1 } };
    const markup = renderToStaticMarkup(createElement(DecisionDialog, {
      change: movedChange, plan, decide: recorded, connected: true, onCancel: () => undefined, onDone: () => undefined,
    }));
    expect(markup).toContain("moved since you opened this");
    expect(markup).toMatch(/<button type="button" class="button primary" disabled=""/);
  });
});

describe("the fixture's in-memory decisions", () => {
  it("applies a move the way the daemon does and keeps the last manual move", () => {
    const snapshot = demoSnapshot(NOW);
    const project = snapshot.projects.find((value) => value.project.id === "proj-payments")!;
    const decision: PositionDecision = { projectId: "proj-payments", taskId: "task-rates", kind: "sendBack", fromPassedMilestoneCount: 2, toPassedMilestoneCount: 1, expectedPlaybookRevision: 3, reason: "Back to merge." };
    const { outcome, project: next } = applyFixtureDecision(project, decision, FIXTURE_ADMIN, NOW);
    expect(outcome).toEqual({ kind: "recorded" });
    const after = findChange({ ...snapshot, projects: snapshot.projects.map((value) => value === project ? next : value) }, "proj-payments", "task-rates")!;
    expect(after.positionTitle).toBe("Merged to development");
    expect(after.lastManualMove).toMatchObject({ by: "Ayşe Demir", reason: "Back to merge.", direction: "backward" });
    expect(after.steps[2]!.state).toBe("notReached");
    expect(validateMethodResult("playbook.runtime", next.runtime)).toBe(true);
    expect(applyFixtureDecision(project, { ...decision, fromPassedMilestoneCount: 0 }, FIXTURE_ADMIN, NOW).outcome.kind).toBe("conflict");
  });

  it("offers decisions only in the admin scenario", () => {
    expect(createFixtureTransport({ scenario: "admin" }).decide).toBeTypeOf("function");
    expect(createFixtureTransport({ scenario: "viewer" }).decide).toBeUndefined();
    expect(createFixtureTransport({ scenario: "demo" }).decide).toBeUndefined();
  });
});

describe("an older stored credential", () => {
  it("still loads, without its locally typed name", async () => {
    const keys = await subtle.generateKey({ name: "Ed25519" }, false, ["sign", "verify"]) as CryptoKeyPair;
    const stored = {
      version: 1,
      privateKey: keys.privateKey,
      publicKey: "pk",
      deviceId: "e".repeat(32),
      serverFingerprint: `sha256:${"ab".repeat(32)}`,
      deviceName: "Typed locally",
      scope: "readOnly",
      pairedAtEpochMs: 1,
    };
    const credential = parseStoredCredential(stored);
    expect(credential).not.toBeNull();
    expect(credential && "deviceName" in credential).toBe(false);
    const { deviceName: _name, ...current } = stored;
    expect(parseStoredCredential(current)).toEqual(credential);
  });
});

/** The daemon transport against the fake access plane. */
async function signedIn(scope: "full" | "readOnly", identity: ConnectionIdentity | ControlFailure) {
  const server = new FakeAccessServer();
  const snapshot = demoSnapshot(NOW);
  const payments = snapshot.projects.find((value) => value.project.id === "proj-payments")!;
  let runtime = payments.runtime!;
  server.handle("system.connectionIdentity", () => identity);
  server.handle("control.subscribe", (params) => ({ topics: params["topics"], stateRevision: 1, observationSequence: 1, runtimeEpoch: 1 }));
  server.handle("project.list", () => [payments.project]);
  server.handle("task.list", () => ({ items: payments.tasks, next_cursor: null }));
  server.handle("playbook.get", () => ({ playbook: payments.playbook, stateRevision: runtime.stateRevision }));
  server.handle("playbook.runtime", () => runtime);
  server.handle("taskSource.list", () => ({ sources: [], pullRequestSources: [], stateRevision: 1, observationSequence: 1 }));
  const writes: Record<string, unknown>[] = [];
  server.handle("playbook.taskPositionSet", (params) => {
    writes.push(params);
    runtime = { ...runtime, stateRevision: runtime.stateRevision + 1 };
    return { taskId: params["taskId"], passedMilestoneCount: params["passedMilestoneCount"], stateRevision: runtime.stateRevision };
  });
  server.issueCode("ABCD-EF23", scope);
  const access = createBrowserAccess({ environment: { isSecureContext: true, subtle, hasIndexedDb: true }, store: createMemoryCredentialStore(), socketFactory: server.factory, endpoints: ENDPOINTS });
  const credential: DeviceCredential = await access.pair({ pairingCode: "ABCD-EF23" });
  const timers = new ManualTimers();
  const events: TeamsTransportEvent[] = [];
  const transport = createDaemonTransport({
    connect: () => openControlConnection({
      socketFactory: server.factory,
      url: ENDPOINTS.controlUrl,
      deviceId: credential.deviceId,
      serverFingerprint: credential.serverFingerprint,
      sign: (transcript) => signWithDeviceKey(subtle, credential.privateKey, transcript),
    }),
    setTimer: timers.setTimer,
    clearTimer: timers.clearTimer,
    random: () => 0.999,
  });
  const unsubscribe = transport.subscribe((event) => events.push(event));
  await timers.advance(1_000);
  const state = () => events.reduce(reduceProjection, INITIAL_PROJECTION);
  return { server, transport, timers, events, state, writes, unsubscribe };
}

const RATES_PASS: PositionDecision = { projectId: "proj-payments", taskId: "task-rates", kind: "pass", fromPassedMilestoneCount: 2, toPassedMilestoneCount: 3, expectedPlaybookRevision: 3, reason: "  Report matches.\r\n" };

describe("the daemon transport's decisions", () => {
  it("reports the server's identity, and a viewer cannot send", async () => {
    const { transport, state, server, writes, unsubscribe } = await signedIn("readOnly", VIEWER);
    expect(state().identity).toEqual({ kind: "reported", identity: VIEWER });
    const outcome = await transport.decide!(RATES_PASS);
    expect(outcome).toMatchObject({ kind: "refused" });
    expect(writes).toEqual([]);
    expect(server.calls).not.toContain("playbook.taskPositionSet");
    for (const method of server.calls) expect(DASHBOARD_METHODS).toContain(method);
    unsubscribe();
  });

  it("lets an admin send one position set with fresh revisions, then refreshes", async () => {
    const { transport, timers, server, writes, unsubscribe } = await signedIn("full", ADMIN);
    const listsBefore = server.calls.filter((method) => method === "project.list").length;
    expect(await transport.decide!(RATES_PASS)).toEqual({ kind: "recorded" });
    expect(writes).toEqual([{ projectId: "proj-payments", taskId: "task-rates", passedMilestoneCount: 3, expectedPlaybookRevision: 3, expectedRevision: 1, reason: "Report matches." }]);
    await timers.advance(10);
    expect(server.calls.filter((method) => method === "project.list").length).toBe(listsBefore + 1);
    for (const method of server.calls) expect([...DASHBOARD_METHODS, ...DASHBOARD_WRITE_METHODS]).toContain(method);
    unsubscribe();
  });

  it("sends nothing when the change moved since the person looked", async () => {
    const { transport, writes, unsubscribe } = await signedIn("full", ADMIN);
    expect(await transport.decide!({ ...RATES_PASS, fromPassedMilestoneCount: 1 })).toMatchObject({ kind: "conflict" });
    expect(await transport.decide!({ ...RATES_PASS, expectedPlaybookRevision: 2 })).toMatchObject({ kind: "conflict" });
    expect(writes).toEqual([]);
    unsubscribe();
  });

  it("explains a server conflict, a refusal and a dropped connection honestly", async () => {
    const { transport, server, unsubscribe } = await signedIn("full", ADMIN);
    server.handle("playbook.taskPositionSet", () => new ControlFailure("conflict", "revision"));
    expect(await transport.decide!(RATES_PASS)).toMatchObject({ kind: "conflict", message: expect.stringMatching(/Nothing was changed/) });
    server.handle("playbook.taskPositionSet", () => new ControlFailure("invalidMessage", "reason is <b>required</b>"));
    expect(await transport.decide!(RATES_PASS)).toEqual({ kind: "refused", message: "The server refused the decision: reason is <b>required</b>. Nothing was changed." });
    server.handle("playbook.taskPositionSet", () => new ControlFailure("capabilityDenied", "no"));
    expect(await transport.decide!(RATES_PASS)).toMatchObject({ kind: "refused" });
    server.handle("playbook.taskPositionSet", () => { server.dropAll(); return new Promise(() => undefined); });
    const dropped = await transport.decide!(RATES_PASS);
    expect(dropped).toMatchObject({ kind: "disconnected", message: expect.stringMatching(/may or may not/) });
    await settle();
    expect(await transport.decide!(RATES_PASS)).toMatchObject({ kind: "disconnected", message: expect.stringMatching(/Not connected/) });
    unsubscribe();
  });

  it("refuses a full sign-in whose identity the server does not report", async () => {
    const { transport, state, writes, unsubscribe } = await signedIn("full", new ControlFailure("methodNotFound", "older daemon"));
    expect(state().identity).toEqual({ kind: "unreported" });
    expect(state().phase).toBe("live");
    expect(await transport.decide!(RATES_PASS)).toMatchObject({ kind: "refused" });
    expect(writes).toEqual([]);
    unsubscribe();
  });
});
