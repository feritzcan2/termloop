import type { AgentAuthStatusDto, ProjectDto } from "@termloop/contract/current";
import type { GitHubAppPort } from "../../state/github-app.js";
import { ownerOf, tokenFor } from "../../state/github-token.js";
import type { ProjectSetupPort } from "../../state/project-setup.js";
import { agentChoices, githubCheck, type SetupAgent } from "../../state/server-readiness.js";
import type { TeamsProjectSnapshot } from "../../state/teams-snapshot.js";
import { projectSnapshot } from "./fixture-builders.js";

/** "Add project" against nothing, for looking at the UI without a daemon:
    GitHub is signed in, Claude is ready, Codex is not installed, and
    `octo/private` behaves like a repository the server cannot read without
    an access token for its owner in `github`. A
    cloned repository appears as an empty Project, which finishing the setup
    gives its pull-request source, where every developer starts off. Without
    `login` the server has no GitHub login of its own. `putProject` adds or replaces one. */
export function fixtureProjectSetup(putProject: (project: TeamsProjectSnapshot) => void, now: () => number, github?: GitHubAppPort, agents: () => readonly SetupAgent[] = () => fixtureAgents(), login = true): ProjectSetupPort {
  let next = 1;
  const added = new Map<string, TeamsProjectSnapshot>();
  const settle = <T>(value: T) => new Promise<T>((resolve) => setTimeout(() => resolve(value), 400));
  const tokens = async () => {
    const status = await github?.status();
    return status?.ok ? status.value : null;
  };
  return {
    readiness: async () => settle({
      ok: true,
      value: {
        githubStatus: await tokens(),
        github: githubCheck([{ provider: "github", target: "github.com", state: login ? "connected" : "notAuthenticated", account: login ? "ayse-demir" : null, credentialSource: null, capabilities: [], retryAfterEpochMs: null, checkedAtEpochMs: now() }], await tokens()),
        agents: agents(),
      },
    } as const),
    cloneRepository: async (repository) => {
      const name = repository.trim().replace(/\.git\/?$|\/$/g, "").split("/").at(-1) ?? "repository";
      if (/(^|\/)private$/i.test(repository.trim()) && !tokenFor(await tokens(), ownerOf(repository))) {
        return settle({ ok: false, message: `Adding the repository failed: GitHub has no repository ${repository.trim()}, or it is private and this server cannot read it. For a private repository, connect GitHub here with the GitHub App or an access token, or sign in on the server as the OS user the daemon runs as: gh auth login, then gh auth setup-git (Git then uses that sign-in); check with gh auth status` } as const);
      }
      const project: ProjectDto = { id: `fixture-added-${next++}`, name, folder_path: `/var/lib/termloop/teams-repositories/${name.toLowerCase()}` };
      const snapshot = { project, playbook: null, runtime: null, tasks: [], pullRequestSources: [], pullRequestCandidates: [] };
      added.set(project.id, snapshot);
      putProject(snapshot);
      return settle({ ok: true, value: project } as const);
    },
    defaultBranches: () => settle({ ok: true, value: ["development", "main"] } as const),
    finish: (plan) => {
      const snapshot = added.get(plan.projectId);
      if (snapshot) putProject(projectSnapshot({
        id: plan.projectId, name: snapshot.project.name, folder: snapshot.project.folder_path, pipelineName: `Pull request to ${plan.trackedBranches.at(-1)}`,
        milestones: [
          { id: "pr-review", title: "PR review", teamAgentId: "pr-reviewer", completeWhen: "The diff was reviewed and has no blocking problems." },
          ...plan.trackedBranches.map((branch, index) => ({ id: `merged-to-${branch}`, title: `Merged to ${branch}`, check: { kind: index ? "changeReachedBranch" : "pullRequestMerged", baseBranch: branch } as const })),
        ],
        changes: [], trackedBranches: plan.trackedBranches, developers: [],
      }, now()));
      return settle({ ok: true, value: null } as const);
    },
  };
}

const FIXTURE_STATUSES: readonly AgentAuthStatusDto[] = [
  { agentId: "claude", label: "Claude Code", installed: true, version: null, authState: "signedIn", installSupported: true, busy: false, operation: null, accountId: "default" },
  { agentId: "codex", label: "Codex", installed: false, version: null, authState: "unknown", installSupported: true, busy: false, operation: null, accountId: "default" },
];

/** The agent programs of the fixture server. With null they read as they do
    for a device that may not see sign-in states. */
export function fixtureAgents(statuses: readonly AgentAuthStatusDto[] | null = FIXTURE_STATUSES): readonly SetupAgent[] {
  return agentChoices([
    fixtureAgent("claude", "Claude Code", true, ["default", "opus", "sonnet"]),
    fixtureAgent("codex", "Codex", false, ["default", "gpt-6-sol"]),
  ], statuses);
}

function fixtureAgent(agentId: string, label: string, available: boolean, models: string[]) {
  return {
    agent_id: agentId, label, available, version: available ? "1.0.0" : null, integration_level: "full" as const, degraded_reason: null, models,
    permissions: ["plan" as const], reasoning: ["default" as const, "medium" as const, "high" as const], observation_supported: true, quick_action_supported: true,
    tracked_helpers_supported: true, resume_supported: true, native_fork_supported: false,
  };
}
