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
import { FIXTURE_RUNTIME, fixtureCache, fixtureEnvironment, fixtureRunEnvironment } from "../src/renderer/transport/fixture/fixture-run-environment.js";
import { RunEnvironmentSettings } from "../src/renderer/ui/RunEnvironment.js";
import { ControlFailure } from "./fake-access-server.js";

const ADMIN: ConnectionIdentity = { origin: "device", scope: "full", device: { deviceId: "a".repeat(32), deviceName: "Ayşe" } };
const VIEWER: ConnectionIdentity = { origin: "device", scope: "readOnly", device: { deviceId: "b".repeat(32), deviceName: "Laptop" } };
const SAVED = fixtureEnvironment("proj-payments");
const CACHE = fixtureCache("proj-payments", Date.UTC(2026, 11, 22));
const READY: RunEnvironmentStatus = { configuration: SAVED, runtime: FIXTURE_RUNTIME, cache: CACHE };

function render(status: RunEnvironmentStatus, admin: boolean): string {
  return renderToStaticMarkup(createElement(RunEnvironmentSettings, { status, access: { port: fixtureRunEnvironment(admin), admin, connected: true }, onSaved: () => {}, onChanged: async () => {} }));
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
    expect(html).toContain("This server can run containers (Docker).");
    expect(html).toContain("Commands can reach the internet and this server&#x27;s network.");
    expect(html).toContain("Saving it here downloads nothing");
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
      expect(render({ ...READY, configuration: { ...SAVED, workspaceStorage: "memory", warmUpCommands: [] } }, admin)).not.toContain("not a hard quota");
    }
    expect(render(READY, true)).toContain("Disk per run and for the cache (MB)");
  });

  it("says what an allow-list promises and what the server lacks for one", () => {
    const configuration = { ...SAVED, network: "allowList" as const, allowedHosts: ["registry.npmjs.org"], warmUpNetwork: "none" as const };
    const lacking = (state: "proxyImageMissing" | "unsupported"): RunEnvironmentStatus => ({ ...READY, configuration, runtime: { ...FIXTURE_RUNTIME, allowList: { proxyImage: "acme/squid:1", state } } });
    for (const admin of [true, false]) {
      const html = render({ ...READY, configuration }, admin);
      expect(html).toContain("registry.npmjs.org");
      expect(html).toContain("can still send data to any address on an allowed host");
      expect(html).not.toContain("Runs with allowed hosts wait");
      expect(render(lacking("proxyImageMissing"), admin)).toContain("until an admin pulls acme/squid:1 there");
      expect(render(lacking("unsupported"), admin)).toContain("Docker 28 or newer");
    }
    expect(render({ ...READY, configuration }, true)).toContain("-Dhttps.proxyHost=termloop-proxy");
  });

  it("shows the cache to everyone and lets only an admin warm it", () => {
    const failed: RunEnvironmentStatus = { ...READY, cache: { ...CACHE, lastWarmUp: { ...CACHE.lastWarmUp!, outcome: "commandFailed", commands: [{ command: "npm ci", outcome: "exited", exitCode: 7, output: "<b>no\u202e network" }] } } };
    for (const admin of [true, false]) {
      expect(render(READY, admin)).toContain("main (3f2a9c4)");
      const html = render(failed, admin);
      expect(html).toContain("Runs still read the earlier cache");
      expect(html).toContain("failed with exit code 7");
      expect(html).toContain("&lt;b&gt;no network");
      expect(html.includes("Warm the cache now")).toBe(admin);
      expect(render({ ...READY, cache: { branches: ["main"], warmingSinceEpochMs: 1 } }, admin)).toContain("Runs use the earlier one until it succeeds");
      expect(render({ ...READY, cache: { branches: ["main"] } }, admin)).toContain("Not warmed yet");
      expect(render({ ...READY, configuration: { ...SAVED, warmUpCommands: [] } }, admin)).not.toContain("Dependency cache");
    }
    for (const tool of ["npm ci --cache", "--store-dir", "NUGET_PACKAGES", "maven.repo.local", "GRADLE_RO_DEP_CACHE"]) expect(render(READY, true)).toContain(tool);
  });

  it("says why the server cannot run containers", () => {
    for (const admin of [true, false]) {
      expect(render({ ...READY, runtime: { program: "podman", state: "programMissing" } }, admin)).toContain("podman is not installed");
      const html = render({ ...READY, runtime: { program: "docker", state: "engineNotAnswering" } }, admin);
      expect(html).toContain("Docker is not running.");
      expect(html).toContain("On. Agents that write code or run tests wait. Those that only read go on.");
      expect(html.includes("See Docker")).toBe(admin);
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
    const { protectedPaths: _paths, fixerAttemptsMax: _attempts, workspaceStorage: _storage, diskMb: _disk, warmUpCommands: _commands, warmUpNetwork: _network, warmUpBranch: _branch, cacheCopy: _copy, allowedHosts: _hosts, warmUpAllowedHosts: _warmUpHosts, ...older } = SAVED;
    const kept = runEnvironmentOf(SAVED.projectId, runEnvironmentDraft(older));
    expect(kept).toEqual({ ok: true, value: older });
    expect(render({ ...READY, configuration: older }, true)).not.toMatch(/Fix attempts|Warm|Allowed hosts/);
    for (const admin of [true, false]) expect(render(READY, admin)).toContain("**/CLAUDE.md");
  });

  it("names allowed hosts in lower case", () => {
    const draft = runEnvironmentDraft(SAVED);
    expect(runEnvironmentOf("p", { ...draft, network: "allowList", allowedHosts: " Registry.NPMJS.org \n*.nuget.org\nnexus" })).toMatchObject({ value: { network: "allowList", allowedHosts: ["registry.npmjs.org", "*.nuget.org", "nexus"] } });
  });

  it("copies the cache only for a run on disk", () => {
    const draft = runEnvironmentDraft(SAVED);
    expect(runEnvironmentOf("p", draft)).toMatchObject({ value: { cacheCopy: true } });
    expect(runEnvironmentOf("p", { ...draft, workspaceStorage: "memory" })).toMatchObject({ value: { cacheCopy: false } });
  });

  it("is refused outside the server's bounds", () => {
    const draft = runEnvironmentDraft(SAVED);
    for (const broken of [
      { image: " " }, { memoryMb: "255" }, { memoryMb: "1e4" }, { cpus: "0" }, { cpus: "1.5" }, { commandTimeoutSeconds: "" }, { totalSeconds: "7201" },
      { commandTimeoutSeconds: "900", totalSeconds: "600" }, { setupCommands: "true\n".repeat(11) }, { setupCommands: "ş".repeat(501) }, { network: "allowList" }, { warmUpAllowedHosts: "" }, { allowedHosts: "a.example\n".repeat(51) },
      { allowedHosts: "https://a.example" }, { allowedHosts: "a.example:443" }, { allowedHosts: "*.com" }, { allowedHosts: "a.example/x" }, { allowedHosts: "*" }, { warmUpCommands: "true\n".repeat(11) }, { warmUpCommands: "ş".repeat(501) },
      { diskMb: "1023" }, { diskMb: "524289" }, { diskMb: "" }, { fixerAttemptsMax: "6" }, { fixerAttemptsMax: "" }, { protectedPaths: "a\n".repeat(101) }, { protectedPaths: "ş".repeat(101) },
    ] as const) expect(runEnvironmentOf("p", { ...draft, ...broken }).ok, JSON.stringify(broken).slice(0, 80)).toBe(false);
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

  it("sends a setup only for an admin, and passes on how it stands", async () => {
    const setUp = { state: "running", step: "cache", startedAtEpochMs: 1, tools: [] };
    expect(await port(VIEWER, () => ({ ...got, setUp })).environment.read("p")).toMatchObject({ value: { setUp } });
    const { environment, sent } = port(ADMIN, () => ({ accepted: false, refusal: "proposalChanged" }));
    await environment.detect("p");
    expect(await environment.setUp("p", "a1")).toEqual({ ok: true, value: { accepted: false, refusal: "proposalChanged" } });
    await environment.cancelSetUp("p");
    expect(sent).toEqual([
      { method: "project.runEnvironmentDetect", params: { projectId: "p" } },
      { method: "project.runEnvironmentSetUp", params: { projectId: "p", proposalHash: "a1" } },
      { method: "project.runEnvironmentSetUpCancel", params: { projectId: "p" } },
    ]);
    const viewer = port(VIEWER, () => ({ accepted: true }));
    for (const result of [viewer.environment.detect("p"), viewer.environment.setUp("p", "a1"), viewer.environment.cancelSetUp("p")]) expect((await result).ok).toBe(false);
    expect(viewer.sent).toEqual([]);
    // A server from before says so by not knowing the method.
    expect(await port(ADMIN, () => new ControlFailure("methodNotFound", "no")).environment.detect("p")).toEqual({ ok: true, value: null });
  });

  it("warms the cache for an admin and says why the server did not", async () => {
    const started = port(ADMIN, () => ({ started: true }));
    expect(await started.environment.warmCache("p")).toEqual({ ok: true, value: null });
    expect(started.sent).toEqual([{ method: "project.runCacheWarm", params: { projectId: "p" } }]);
    expect(await port(ADMIN, () => ({ started: false, reason: "branchNotTracked" })).environment.warmCache("p")).toMatchObject({ ok: false, message: expect.stringContaining("does not track the branch") });
    const viewer = port(VIEWER, () => ({ started: true }));
    expect((await viewer.environment.warmCache("p")).ok).toBe(false);
    expect(viewer.sent).toEqual([]);
    expect(runEnvironmentAllowed("project.runCacheWarm", "readOnly", ADMIN)).toBe(false);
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
    const texts = (["runEnvironmentMissing", "containerRuntimeUnavailable", "runImageMissing", "runContainerFailed", "runDiskLimit", "runCacheMissing", "runNetworkUnavailable", "runProxyImageMissing", "runProxyFailed"] as const).map((reason) => {
      const waiting = { ...(evaluations[at] ?? evaluations[0]!), reason } as PlaybookEvaluationDto;
      const board = projectBoard({ ...project, runtime: { ...project.runtime!, evaluations: [waiting] } });
      return JSON.stringify(board);
    });
    expect(texts[0]).toContain("no run environment turned on");
    expect(texts[1]).toContain("cannot run containers now");
    expect(texts[2]).toContain("image is not on the server");
    expect(texts[3]).toContain("could not be started");
    expect(texts[4]).toContain("more disk than the run environment allows");
    expect(texts[5]).toContain("must warm it again");
    expect(texts[6]).toContain("Docker 28 or newer");
    expect(texts[7]).toContain("proxy image its allowed hosts need");
    expect(texts[8]).toContain("proxy for its allowed hosts could not be started");
  });
});
