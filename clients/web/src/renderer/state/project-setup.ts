import type { PlaybookTemplateKind, ProjectDto, ProjectLocalBranchListResult } from "@termloop/contract/current";
import type { SetupReadiness } from "./server-readiness.js";

/** Adding a Project from the dashboard (admin only): clone a github.com
    repository on the server, pick the branches to follow, a Playbook
    template and a default agent. The daemon refuses every step for a
    read-only device; the dashboard only offers it to a full-scope one. */

/** The shapes this form offers; the server knows more, which name agents an
    admin has to set up first. */
export type SetupTemplate = Extract<PlaybookTemplateKind, "reviewAndMerges" | "reviewMergesAndEnvironmentChecks">;

export const SETUP_TEMPLATES: readonly Readonly<{ id: SetupTemplate; title: string; description: string }>[] = [
  {
    id: "reviewAndMerges",
    title: "Review and follow merges",
    description: "The PR Reviewer agent reviews each pull request, then each tracked branch is a step that passes on its own once the change reaches it.",
  },
  {
    id: "reviewMergesAndEnvironmentChecks",
    title: "Review, merges and environment checks",
    description: "The same, plus a step after each merge where the Environment Verifier agent checks the change works where that branch is deployed.",
  },
];

/** The most branches one pull-request source may track. */
export const TRACKED_BRANCHES_MAX = 10;

export type SetupPlan = Readonly<{
  projectId: string;
  /** In order: the first is where pull requests merge first. */
  trackedBranches: readonly string[];
  template: SetupTemplate;
  agentId: string;
  /** Null: the agent's first (default) model. */
  model: string | null;
  /** Whether results are written to the pull requests too. */
  publishResults: boolean;
}>;

export type SetupResult<T> = Readonly<{ ok: true; value: T }> | Readonly<{ ok: false; message: string }>;

/** What `finish` did; a retry skips the parts already done. */
export type SetupFinished = Readonly<{ sourceCreated: boolean; /** Agents start on nobody's pull requests until an admin turns developers on. */ developersStartOff: boolean; pipelineName: string; branches: readonly string[] }>;

/** The setup calls a full-scope transport offers. Absent for a read-only
    connection and for any source that cannot send them. */
export interface ProjectSetupPort {
  readiness(): Promise<SetupResult<SetupReadiness>>;
  cloneRepository(repository: string): Promise<SetupResult<ProjectDto>>;
  remoteBranches(projectId: string): Promise<SetupResult<readonly string[]>>;
  finish(plan: SetupPlan): Promise<SetupResult<SetupFinished>>;
}

/** The branches on the clone's `origin`, as plain names, in the server's
    order. */
export function originBranches(list: ProjectLocalBranchListResult): readonly string[] {
  const names: string[] = [];
  for (const branch of list.base_branches) {
    if (!branch.exact_ref.startsWith("refs/remotes/origin/")) continue;
    const name = branch.exact_ref.slice("refs/remotes/origin/".length);
    if (name && name !== "HEAD" && !names.includes(name)) names.push(name);
  }
  return names;
}

/** A first guess at the tracked branches: the usual integration branch,
    then the usual release branch, when the repository has them. */
export function suggestedBranches(branches: readonly string[]): readonly string[] {
  const pick = (candidates: readonly string[]) => candidates.find((name) => branches.includes(name));
  return [pick(["development", "develop", "dev"]), pick(["master", "main", "production"])].filter((name): name is string => name !== undefined);
}

/** A light check before anything is sent; the daemon validates strictly. */
export function repositoryInputProblem(value: string): string | null {
  const trimmed = value.trim();
  if (!trimmed) return "Enter a GitHub repository.";
  if (!/^(https:\/\/github\.com\/)?[A-Za-z0-9-]+\/[A-Za-z0-9._-]+?(\.git)?\/?$/i.test(trimmed)) {
    return "Enter owner/name or https://github.com/owner/name. Only github.com repositories can be added here.";
  }
  return null;
}
