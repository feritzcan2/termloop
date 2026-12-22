import type { ProjectDto } from "@termloop/contract/current";
import type { ProjectSetupPort } from "../../state/project-setup.js";
import { agentChoices, githubCheck, type SetupAgent } from "../../state/server-readiness.js";
import type { TeamsProjectSnapshot } from "../../state/teams-snapshot.js";

/** "Add project" against nothing, for looking at the UI without a daemon:
    GitHub is signed in, Claude is ready, Codex is not installed, and
    `octo/private` behaves like a repository the server cannot read. A
    cloned repository appears as an empty Project. */
export function fixtureProjectSetup(addProject: (project: TeamsProjectSnapshot) => void, now: () => number): ProjectSetupPort {
  let next = 1;
  const settle = <T>(value: T) => new Promise<T>((resolve) => setTimeout(() => resolve(value), 400));
  return {
    readiness: () => settle({
      ok: true,
      value: {
        github: githubCheck([{ provider: "github", target: "github.com", state: "connected", account: "ayse-demir", credentialSource: null, capabilities: [], retryAfterEpochMs: null, checkedAtEpochMs: now() }]),
        agents: fixtureAgents(true),
      },
    } as const),
    cloneRepository: (repository) => {
      const name = repository.trim().replace(/\.git\/?$|\/$/g, "").split("/").at(-1) ?? "repository";
      if (/(^|\/)private$/i.test(repository.trim())) {
        return settle({ ok: false, message: `Adding the repository failed: GitHub has no repository ${repository.trim()}, or it is private and this server's Git cannot read it. For a private repository, sign in on the server as the OS user the daemon runs as: gh auth login, then gh auth setup-git (Git then uses that sign-in); check with gh auth status` } as const);
      }
      const project: ProjectDto = { id: `fixture-added-${next++}`, name, folder_path: `/var/lib/termloop/teams-repositories/${name.toLowerCase()}` };
      addProject({ project, playbook: null, runtime: null, tasks: [], pullRequestSources: [], pullRequestCandidates: [] });
      return settle({ ok: true, value: project } as const);
    },
    remoteBranches: () => settle({ ok: true, value: ["main", "development", "master", "release/2026-12"] } as const),
    finish: (plan) => settle({ ok: true, value: { sourceCreated: true, pipelineName: `Pull request to ${plan.trackedBranches.at(-1) ?? "main"}` } } as const),
  };
}

/** The agent programs of the fixture server. Without `signInKnown` they read
    as they do for a device that may not see sign-in states. */
export function fixtureAgents(signInKnown: boolean): readonly SetupAgent[] {
  return agentChoices([
    fixtureAgent("claude", "Claude Code", true, ["default", "opus", "sonnet"]),
    fixtureAgent("codex", "Codex", false, ["default", "gpt-6-sol"]),
  ], signInKnown ? [{ agentId: "claude", label: "Claude Code", installed: true, version: null, authState: "signedIn", installSupported: true, busy: false, operation: null, accountId: "default" }] : null);
}

function fixtureAgent(agentId: string, label: string, available: boolean, models: string[]) {
  return {
    agent_id: agentId, label, available, version: available ? "1.0.0" : null, integration_level: "full" as const, degraded_reason: null, models,
    permissions: ["plan" as const], reasoning: ["default" as const, "medium" as const, "high" as const], observation_supported: true, quick_action_supported: true,
    tracked_helpers_supported: true, resume_supported: true, native_fork_supported: false,
  };
}
