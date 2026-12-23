import { fixerWaitLabel } from "../model/fixer-model.js";
import type { GitHubAppStatus } from "./github-app.js";
import type { RunEnvironmentStatus } from "./run-environment.js";

/** What the dashboard already reads about the server; null while unknown. */
export type AgentsReadiness = Readonly<{ environment: RunEnvironmentStatus | null; github: GitHubAppStatus | null }>;

/** Why an agent that runs commands would wait here, as far as known. */
export function environmentWaits(environment: RunEnvironmentStatus | null): readonly string[] {
  if (!environment) return [];
  if (!environment.configuration.enabled) return [fixerWaitLabel("runEnvironmentMissing")];
  return environment.runtime.state === "available" ? [] : [fixerWaitLabel("containerRuntimeUnavailable")];
}

/** Why the server's GitHub App could not push a fix here, as far as known. */
export function githubWaits(projectId: string, github: GitHubAppStatus | null): readonly string[] {
  if (!github) return [];
  if (github.state === "unusable") return ["The server cannot use its stored GitHub App, so it pushes nothing."];
  if (github.state === "notConfigured") return [fixerWaitLabel("githubAppMissing")];
  const project = github.projects.find((value) => value.projectId === projectId);
  if (project?.installation === "notInstalled") return [fixerWaitLabel("githubAppNotInstalled")];
  if (project?.installation === "suspended") return [fixerWaitLabel("githubAppSuspended")];
  return project?.contentsPermission === "readOnly" ? [fixerWaitLabel("githubAppContentsRead")] : [];
}
