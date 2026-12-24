import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import type { ControlConnection } from "../src/renderer/access/access-connection.js";
import type { ConnectionIdentity } from "../src/renderer/state/decision.js";
import type { ProjectionState } from "../src/renderer/state/projection-store.js";
import type { TeamsProjectSnapshot, TeamsSnapshot } from "../src/renderer/state/teams-snapshot.js";
import { daemonProjectSettings, PROJECT_SETTINGS_METHODS, settingsAllowed } from "../src/renderer/transport/daemon/project-settings.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { createFixtureTransport } from "../src/renderer/transport/fixture/fixture-transport.js";
import { settingsControlsFor } from "../src/renderer/ui/App.js";
import { ProjectSettingsView, type SettingsControls } from "../src/renderer/ui/ProjectSettings.js";
import { ControlFailure } from "./fake-access-server.js";
import { TermLoopControlError } from "@termloop/contract/current";

const NOW = Date.UTC(2026, 11, 22, 12, 0);
const ADMIN: ConnectionIdentity = { origin: "device", scope: "full", device: { deviceId: "a".repeat(32), deviceName: "Ayşe" } };
const VIEWER: ConnectionIdentity = { origin: "device", scope: "readOnly", device: { deviceId: "b".repeat(32), deviceName: "Laptop" } };
const SNAPSHOT = demoSnapshot(NOW);
const PUBLISHING = SNAPSHOT.projects.find((value) => value.project.id === "proj-payments")!;
const QUIET = SNAPSHOT.projects.find((value) => value.project.id === "proj-storefront")!;
const EDIT: SettingsControls = { port: createFixtureTransport({ scenario: "admin" }).settings!, connected: true };

function render(project: TeamsProjectSnapshot, edit: SettingsControls | null): string {
  return renderToStaticMarkup(createElement(ProjectSettingsView, { project, edit, now: NOW }));
}

/** A settings port over a connection that answers from `answer`. */
function port(identity: ConnectionIdentity, answer: (method: string) => unknown) {
  const sent: { method: string; params: unknown }[] = [];
  let reloads = 0;
  const connection = {
    scope: identity.scope,
    call: async (method: string, params: unknown) => {
      sent.push({ method, params });
      const value = answer(method);
      if (value instanceof ControlFailure) throw new TermLoopControlError(value.message, value.code, undefined);
      return value;
    },
  } as unknown as ControlConnection;
  return { settings: daemonProjectSettings(() => ({ connection, identity }), () => { reloads += 1; }), sent, reloads: () => reloads };
}

const SOURCE = QUIET.pullRequestSources[0]!;
const LISTED = { sources: [], pullRequestSources: [SOURCE], stateRevision: 7, observationSequence: 1 };

describe("publishing results", () => {
  it("changes only that flag of the source as the server has it now", async () => {
    const { settings, sent, reloads } = port(ADMIN, (method) => method === "taskSource.list" ? LISTED : { source: SOURCE, stateRevision: 8 });
    expect(await settings.setPublishResults("proj-storefront", SOURCE.id, true)).toEqual({ ok: true, value: null });
    expect(sent.map((entry) => entry.method)).toEqual(["taskSource.list", "taskSource.pullRequestUpdate"]);
    expect(sent[1]!.params).toEqual({
      sourceId: SOURCE.id, name: SOURCE.name, enabled: SOURCE.enabled, trackedBranches: SOURCE.trackedBranches, importPolicy: SOURCE.importPolicy,
      autoImportActiveTaskLimit: SOURCE.autoImportActiveTaskLimit, refreshIntervalSeconds: SOURCE.refreshIntervalSeconds,
      publishVerdicts: true, expectedGeneration: SOURCE.generation, expectedRevision: 7,
    });
    expect(reloads()).toBe(1);
    // Already as asked: nothing to write.
    expect((await settings.setPublishResults("proj-storefront", SOURCE.id, false)).ok).toBe(true);
    expect(sent.filter((entry) => entry.method === "taskSource.pullRequestUpdate")).toHaveLength(1);
  });

  it("leaves out whether only developers that are on are followed, which keeps it", async () => {
    const followed = { ...SOURCE, onlyEnabledDevelopers: true };
    const { settings, sent } = port(ADMIN, (method) => method === "taskSource.list" ? { ...LISTED, pullRequestSources: [followed] } : { source: followed, stateRevision: 8 });
    expect(await settings.setPublishResults("proj-storefront", SOURCE.id, true)).toEqual({ ok: true, value: null });
    expect(sent[1]!.params).not.toHaveProperty("onlyEnabledDevelopers");
  });

  it("sends nothing for a viewer", async () => {
    const { settings, sent } = port(VIEWER, () => LISTED);
    expect(await settings.setPublishResults("proj-storefront", SOURCE.id, true)).toEqual({ ok: false, message: "This device can only view, so it cannot change settings." });
    expect(sent).toEqual([]);
    for (const method of PROJECT_SETTINGS_METHODS) {
      expect(settingsAllowed(method, "full", ADMIN)).toBe(true);
      expect(settingsAllowed(method, "readOnly", ADMIN)).toBe(false);
      expect(settingsAllowed(method, "full", VIEWER)).toBe(false);
      expect(settingsAllowed(method, "full", null)).toBe(false);
    }
    expect(settingsAllowed("taskSource.delete", "full", ADMIN)).toBe(false);
  });

  it("says when the server refused, someone was faster, or the source is gone", async () => {
    const failing = (code: "capabilityDenied" | "conflict") => port(ADMIN, (method) => method === "taskSource.list" ? LISTED : new ControlFailure(code, "no")).settings.setPublishResults("p", SOURCE.id, true);
    expect(await failing("capabilityDenied")).toEqual({ ok: false, message: "The server does not allow this device to change settings." });
    expect(await failing("conflict")).toMatchObject({ ok: false, message: expect.stringContaining("Nothing was saved") });
    expect(await port(ADMIN, () => LISTED).settings.setPublishResults("p", "gone", true)).toMatchObject({ ok: false });
  });
});

describe("a Project's settings page", () => {
  it("shows an admin the switch as the source has it, and what it writes", () => {
    const on = render(PUBLISHING, EDIT);
    expect(on).toMatch(/type="checkbox"[^>]*checked=""/);
    expect(on).not.toMatch(/type="checkbox"[^>]*disabled/);
    expect(on).toContain("On. Last written 12m ago.");
    expect(on).toContain("as the server&#x27;s GitHub account. Never a review or an approval.");
    const off = render(QUIET, EDIT);
    expect(off).not.toContain("checked=\"\"");
    expect(off).toContain("Off. Results stay in this dashboard.");
    expect(render(QUIET, { ...EDIT, connected: false })).toMatch(/type="checkbox"[^>]*disabled/);
  });

  it("shows a viewer the same state, read-only", () => {
    const html = render(PUBLISHING, null);
    expect(html).toMatch(/type="checkbox"[^>]*disabled=""[^>]*checked=""/);
    expect(html).toContain("Only an admin can change these settings.");
  });

  it("says why the last write failed and what to do without a source", () => {
    const failed = { ...PUBLISHING, pullRequestSources: PUBLISHING.pullRequestSources.map((source) => ({ ...source, verdictPublication: { ...source.verdictPublication!, failureReason: "permissionDenied" as const } })) };
    expect(render(failed, EDIT)).toContain("On, but the last write failed: GitHub refused the write");
    expect(render({ ...PUBLISHING, pullRequestSources: [] }, EDIT)).toContain("termloopctl source create --project proj-payments");
    for (const html of [render(failed, EDIT), render(QUIET, null)]) expect(html.toLowerCase()).not.toContain("evaluator");
  });

  it("is editable only over a full-scope connection", () => {
    const state: ProjectionState = { phase: "live", snapshot: SNAPSHOT, message: null, retrying: false, identity: { kind: "reported", identity: ADMIN } };
    const source = { getState: () => state, subscribe: () => () => {}, settings: EDIT.port };
    expect(settingsControlsFor(source, state)).toMatchObject({ connected: true });
    expect(settingsControlsFor(source, { ...state, identity: { kind: "reported", identity: VIEWER } })).toBeNull();
    expect(settingsControlsFor(source, { ...state, identity: { kind: "unreported" } })).toBeNull();
    expect(createFixtureTransport({ scenario: "viewer" }).settings).toBeUndefined();
  });

  it("applies in the fixture, for a listed Project and one just added", async () => {
    const transport = createFixtureTransport({ scenario: "admin", latencyMs: 0 });
    let latest: TeamsSnapshot | null = null;
    const changed = new Map<string, TeamsProjectSnapshot>();
    await new Promise<void>((resolve) => transport.subscribe((event) => {
      if (event.kind === "snapshot") { latest = event.snapshot; resolve(); }
      if (event.kind === "projectChanged") changed.set(event.project.project.id, event.project);
    }));
    const source = latest!.projects.find((value) => value.project.id === "proj-storefront")!.pullRequestSources[0]!;
    expect((await transport.settings!.setPublishResults("proj-storefront", source.id, true)).ok).toBe(true);
    expect(changed.get("proj-storefront")!.pullRequestSources[0]!.publishVerdicts).toBe(true);
    const cloned = await transport.setup!.cloneRepository("octo/repo");
    if (!cloned.ok) throw new Error(cloned.message);
    await transport.setup!.finish({ projectId: cloned.value.id, trackedBranches: ["main"], agentId: "claude" });
    expect(changed.get(cloned.value.id)!.pullRequestSources[0]).toMatchObject({ trackedBranches: ["main"] });
    expect(changed.get(cloned.value.id)!.pullRequestSources[0]!.publishVerdicts).not.toBe(true);
  });
});
