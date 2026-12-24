import type { ContainerRuntimeDto, ContainerRuntimeState, ProjectRunCacheDto, ProjectRunEnvironmentDto, ProjectRunEnvironmentSetUpDto } from "@termloop/contract/current";
import { fixtureEnvironmentSetup } from "./fixture-environment-setup.js";
import type { RunEnvironmentPort, RunEnvironmentResult } from "../../state/run-environment.js";

export function fixtureEnvironment(projectId: string): ProjectRunEnvironmentDto {
  const enabled = projectId === "proj-payments" || projectId === "proj-checkout";
  return {
    projectId, enabled, image: enabled ? "node:22-bookworm" : "", network: "none", memoryMb: 4_096, cpus: 2,
    commandTimeoutSeconds: 600, totalSeconds: 1_800, setupCommands: enabled ? ["npm ci --offline"] : [],
    protectedPaths: [".github/**", "**/CLAUDE.md"], fixerAttemptsMax: 2,
    workspaceStorage: enabled ? "disk" : "memory", diskMb: 20_480,
    warmUpCommands: enabled ? ["npm ci --cache /cache/npm"] : [], warmUpNetwork: enabled ? "allowList" : "none", warmUpBranch: "", cacheCopy: enabled,
    allowedHosts: [], warmUpAllowedHosts: enabled ? ["registry.npmjs.org"] : [],
  };
}

export const FIXTURE_RUNTIME: ContainerRuntimeDto = { program: "docker", state: "available", allowList: { proxyImage: "ubuntu/squid:7.2-26.04_stable", state: "available" } };

export function fixtureCache(projectId: string, now: number): ProjectRunCacheDto {
  if (projectId !== "proj-payments") return { branches: ["main"] };
  const at = now - 3 * 3_600_000;
  return {
    branches: ["main", "release/2.0"],
    current: { branch: "main", commit: "3f2a9c41d5e6b7a8c9d0e1f2a3b4c5d6e7f8a9b0", warmedAtEpochMs: at },
    lastWarmUp: {
      branch: "main", commit: "3f2a9c41d5e6b7a8c9d0e1f2a3b4c5d6e7f8a9b0", startedAtEpochMs: at - 42_000, finishedAtEpochMs: at, outcome: "succeeded",
      commands: [{ command: "npm ci --cache /cache/npm", outcome: "exited", exitCode: 0, output: "added 412 packages in 38s" }],
    },
  };
}

function withoutOutput({ output: _output, build, ...setUp }: ProjectRunEnvironmentSetUpDto): ProjectRunEnvironmentSetUpDto {
  return { ...setUp, ...(build ? { build: { command: build.command, outcome: build.outcome } } : {}) };
}

/** Run environments in memory, on a server whose container engine answers
    unless `state` says otherwise. */
export function fixtureRunEnvironment(admin: boolean, setUpStepMs = 5_000, state: ContainerRuntimeState = "available"): RunEnvironmentPort {
  const saved = new Map<string, ProjectRunEnvironmentDto>();
  const warming = new Map<string, number>();
  const settle = <T>(value: RunEnvironmentResult<T>) => new Promise<RunEnvironmentResult<T>>((resolve) => setTimeout(() => resolve(value), 200));
  const environment = (projectId: string) => saved.get(projectId) ?? fixtureEnvironment(projectId);
  const setups = fixtureEnvironmentSetup({ admin, stepMs: setUpStepMs, environment, save: (value) => saved.set(value.projectId, value), settle });
  return {
    ...setups.port,
    read: (projectId) => {
      const setUp = setups.of(projectId);
      const since = warming.get(projectId);
      const still = since !== undefined && Date.now() - since < 4_000;
      const cache = { ...fixtureCache(projectId, Date.now()), ...(still ? { warmingSinceEpochMs: since } : {}) };
      return settle({ ok: true, value: { configuration: environment(projectId), runtime: state === "available" ? FIXTURE_RUNTIME : { program: "docker", state }, cache, ...(setUp ? { setUp: admin ? setUp : withoutOutput(setUp) } : {}) } });
    },
    warmCache: (projectId) => {
      if (!admin) return settle({ ok: false, message: "This device can only view, so it cannot warm the cache." });
      warming.set(projectId, Date.now());
      return settle({ ok: true, value: null });
    },
    save: (_base, next) => {
      if (!admin) return settle({ ok: false, message: "This device can only view, so it cannot change settings." });
      saved.set(next.projectId, next);
      return settle({ ok: true, value: next });
    },
  };
}
