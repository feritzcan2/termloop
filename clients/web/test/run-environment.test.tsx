import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { TermLoopControlError, type PlaybookEvaluationDto } from "@termloop/contract/current";
import type { ControlConnection } from "../src/renderer/access/access-connection.js";
import { projectBoard } from "../src/renderer/model/board-model.js";
import type { ConnectionIdentity } from "../src/renderer/state/decision.js";
import { runEnvironmentDraft, runEnvironmentOf, type RunEnvironmentStatus } from "../src/renderer/state/run-environment.js";
import { daemonRunEnvironment, runEnvironmentAllowed } from "../src/renderer/transport/daemon/run-environment.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { fixtureEnvironment, fixtureRunEnvironment } from "../src/renderer/transport/fixture/fixture-run-environment.js";
import { RunEnvironmentSettings } from "../src/renderer/ui/RunEnvironment.js";
import { ControlFailure } from "./fake-access-server.js";

const ADMIN: ConnectionIdentity = { origin: "device", scope: "full", device: { deviceId: "a".repeat(32), deviceName: "Ayşe" } };
const VIEWER: ConnectionIdentity = { origin: "device", scope: "readOnly", device: { deviceId: "b".repeat(32), deviceName: "Laptop" } };
const SAVED = fixtureEnvironment("proj-payments");
const READY: RunEnvironmentStatus = { configuration: SAVED, runtime: { program: "docker", state: "available" } };

function render(status: RunEnvironmentStatus, admin: boolean): string {
  return renderToStaticMarkup(createElement(RunEnvironmentSettings, { status, access: { port: fixtureRunEnvironment(admin), admin, connected: true } }));
}

function port(identity: ConnectionIdentity, answer: (method: string) => unknown) {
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
  return { environment: daemonRunEnvironment(() => ({ connection, identity })), sent };
}

describe("the run environment section", () => {
  it("gives an admin the form, with what each choice means", () => {
    const html = render(READY, true);
    expect(html).toContain("<form");
    expect(html).toContain("node:22-bookworm");
    expect(html).toContain("This server can run containers (docker).");
    expect(html).toContain("Commands can reach the internet and this server&#x27;s network.");
    expect(html).toContain("TermLoop never downloads it");
    expect(html).toContain("Save run environment");
  });

  it("shows a viewer the same settings without a form", () => {
    const html = render(READY, false);
    expect(html).not.toMatch(/<form|<input|<button/);
    expect(html).toContain("node:22-bookworm");
    expect(html).toContain("npm ci --offline");
    expect(html).toContain("600 seconds per command, 1800 per run");
    expect(render({ ...READY, configuration: { ...SAVED, enabled: false } }, false)).toContain("Off.");
  });

  it("says that the disk budget is watched and not a quota", () => {
    for (const admin of [true, false]) {
      expect(render(READY, admin)).toContain("not a hard quota");
      expect(render({ ...READY, configuration: { ...SAVED, workspaceStorage: "memory" } }, admin)).not.toContain("not a hard quota");
    }
    expect(render(READY, true)).toContain("Disk per run (MB)");
  });

  it("says why the server cannot run containers", () => {
    for (const admin of [true, false]) {
      expect(render({ ...READY, runtime: { program: "podman", state: "programMissing" } }, admin)).toContain("podman is not installed");
      expect(render({ ...READY, runtime: { program: "docker", state: "engineNotAnswering" } }, admin)).toContain("its engine does not answer");
    }
  });
});

describe("a run environment draft", () => {
  it("round-trips and drops empty setup lines", () => {
    const draft = runEnvironmentDraft(SAVED);
    expect(runEnvironmentOf("proj-payments", draft)).toEqual({ ok: true, value: SAVED });
    expect(runEnvironmentOf("proj-payments", { ...draft, setupCommands: "\n make deps \n\n" })).toMatchObject({ ok: true, value: { setupCommands: ["make deps"] } });
  });

  it("carries what fixers may do only when the server knows it", () => {
    const draft = runEnvironmentDraft(SAVED);
    expect(runEnvironmentOf("p", { ...draft, protectedPaths: " deploy/** \n\n", fixerAttemptsMax: "0" })).toMatchObject({ value: { protectedPaths: ["deploy/**"], fixerAttemptsMax: 0 } });
    const { protectedPaths: _paths, fixerAttemptsMax: _attempts, workspaceStorage: _storage, diskMb: _disk, ...older } = SAVED;
    const kept = runEnvironmentOf(SAVED.projectId, runEnvironmentDraft(older));
    expect(kept).toEqual({ ok: true, value: older });
    expect(render({ ...READY, configuration: older }, true)).not.toContain("Fix attempts");
    for (const admin of [true, false]) expect(render(READY, admin)).toContain("**/CLAUDE.md");
  });

  it("is refused outside the server's bounds", () => {
    const draft = runEnvironmentDraft(SAVED);
    for (const broken of [
      { image: " " }, { memoryMb: "255" }, { memoryMb: "1e4" }, { cpus: "0" }, { cpus: "1.5" }, { commandTimeoutSeconds: "" }, { totalSeconds: "7201" },
      { commandTimeoutSeconds: "900", totalSeconds: "600" }, { setupCommands: "true\n".repeat(11) }, { setupCommands: "ş".repeat(501) },
      { diskMb: "1023" }, { diskMb: "524289" }, { diskMb: "" }, { fixerAttemptsMax: "6" }, { fixerAttemptsMax: "" }, { protectedPaths: "a\n".repeat(101) }, { protectedPaths: "ş".repeat(101) },
    ]) expect(runEnvironmentOf("p", { ...draft, ...broken }).ok, JSON.stringify(broken).slice(0, 80)).toBe(false);
  });
});

describe("saving a run environment", () => {
  const got = { stateRevision: 7, ...READY };

  it("sends the whole configuration against the revision just read", async () => {
    const next = { ...SAVED, network: "open" as const };
    const { environment, sent } = port(ADMIN, (method) => method === "project.runEnvironmentGet" ? got : { stateRevision: 8, configuration: next });
    expect(await environment.save(SAVED, next)).toEqual({ ok: true, value: next });
    expect(sent[1]).toEqual({ method: "project.runEnvironmentSet", params: { expectedRevision: 7, configuration: next } });
  });

  it("never overwrites what someone else saved meanwhile", async () => {
    const { environment, sent } = port(ADMIN, () => ({ ...got, configuration: { ...SAVED, cpus: 8 } }));
    expect(await environment.save(SAVED, { ...SAVED, cpus: 4 })).toMatchObject({ ok: false, message: expect.stringContaining("Nothing was saved") });
    expect(sent.map((entry) => entry.method)).toEqual(["project.runEnvironmentGet"]);
  });

  it("lets a viewer read and sends none of its writes", async () => {
    const { environment, sent } = port(VIEWER, () => got);
    expect(await environment.read("proj-payments")).toEqual({ ok: true, value: READY });
    sent.length = 0;
    expect((await environment.save(SAVED, SAVED)).ok).toBe(false);
    expect(sent).toEqual([]);
    expect(runEnvironmentAllowed("project.runEnvironmentSet", "full", ADMIN)).toBe(true);
    expect(runEnvironmentAllowed("project.runEnvironmentSet", "readOnly", ADMIN)).toBe(false);
    expect(runEnvironmentAllowed("project.runEnvironmentSet", "full", null)).toBe(false);
    expect(runEnvironmentAllowed("project.delete", "full", ADMIN)).toBe(false);
  });

  it("says when the server is older or refuses", async () => {
    expect(await port(ADMIN, () => new ControlFailure("methodNotFound", "no")).environment.read("p")).toMatchObject({ message: expect.stringContaining("older version") });
    expect(await port(ADMIN, () => new ControlFailure("capabilityDenied", "no")).environment.save(SAVED, SAVED)).toMatchObject({ message: "The server does not allow this device to do that." });
  });
});

describe("a step waiting for its run environment", () => {
  it("shows a readable reason on the board", () => {
    const project = demoSnapshot(Date.UTC(2026, 11, 22)).projects.find((value) => value.project.id === "proj-payments")!;
    const evaluations = project.runtime!.evaluations;
    const at = evaluations.findIndex((value) => value.taskId === "task-webhook");
    const texts = (["runEnvironmentMissing", "containerRuntimeUnavailable", "runImageMissing", "runContainerFailed", "runDiskLimit"] as const).map((reason) => {
      const waiting = { ...(evaluations[at] ?? evaluations[0]!), reason } as PlaybookEvaluationDto;
      const board = projectBoard({ ...project, runtime: { ...project.runtime!, evaluations: [waiting] } });
      return JSON.stringify(board);
    });
    expect(texts[0]).toContain("no run environment turned on");
    expect(texts[1]).toContain("cannot run containers now");
    expect(texts[2]).toContain("image is not on the server");
    expect(texts[3]).toContain("could not be started");
    expect(texts[4]).toContain("more disk than the run environment allows");
  });
});
