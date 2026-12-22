import type { ProjectRunEnvironmentDto } from "@termloop/contract/current";
import type { RunEnvironmentPort, RunEnvironmentResult } from "../../state/run-environment.js";

export function fixtureEnvironment(projectId: string): ProjectRunEnvironmentDto {
  const enabled = projectId === "proj-payments";
  return {
    projectId, enabled, image: enabled ? "node:22-bookworm" : "", network: "none", memoryMb: 4_096, cpus: 2,
    commandTimeoutSeconds: 600, totalSeconds: 1_800, setupCommands: enabled ? ["npm ci --offline"] : [],
    protectedPaths: [".github/**", "**/CLAUDE.md"], fixerAttemptsMax: 2,
    workspaceStorage: enabled ? "disk" : "memory", diskMb: 20_480,
  };
}

/** Run environments in memory, on a server whose container engine answers. */
export function fixtureRunEnvironment(admin: boolean): RunEnvironmentPort {
  const saved = new Map<string, ProjectRunEnvironmentDto>();
  const settle = <T>(value: RunEnvironmentResult<T>) => new Promise<RunEnvironmentResult<T>>((resolve) => setTimeout(() => resolve(value), 200));
  return {
    read: (projectId) => settle({ ok: true, value: { configuration: saved.get(projectId) ?? fixtureEnvironment(projectId), runtime: { program: "docker", state: "available" } } }),
    save: (_base, next) => {
      if (!admin) return settle({ ok: false, message: "This device can only view, so it cannot change settings." });
      saved.set(next.projectId, next);
      return settle({ ok: true, value: next });
    },
  };
}
