import type { ProjectDto, ProjectLocalBranchListResult } from "@termloop/contract/current";
import type { SetupReadiness } from "./server-readiness.js";

/** Adding a Project from the dashboard (admin only): the server clones a
    github.com repository, and everything else gets its default, which is
    changed later where it belongs. The daemon refuses every step for a
    read-only device; the dashboard only offers it to a full-scope one. */

export type SetupPlan = Readonly<{
  projectId: string;
  /** In order: the first is where pull requests merge first. */
  trackedBranches: readonly string[];
  agentId: string;
}>;

export type SetupResult<T> = Readonly<{ ok: true; value: T }> | Readonly<{ ok: false; message: string }>;

/** The setup calls a full-scope transport offers. Absent for a read-only
    connection and for any source that cannot send them. */
export interface ProjectSetupPort {
  /** `cached` takes the server's last look at its GitHub login while that is
      recent, for asking again and again. */
  readiness(cached?: boolean): Promise<SetupResult<SetupReadiness>>;
  cloneRepository(repository: string): Promise<SetupResult<ProjectDto>>;
  /** The branches to follow unless somebody chooses others. */
  defaultBranches(projectId: string): Promise<SetupResult<readonly string[]>>;
  /** Follows the pull requests, with the review workflow and nothing written
      to GitHub. Safe to run again after a partial failure. */
  finish(plan: SetupPlan): Promise<SetupResult<null>>;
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

const INTEGRATION = ["development", "develop", "dev"];
const RELEASE = ["master", "main", "production"];

/** The usual integration branch, then the usual release branch. The
    repository's own default is always one of them: a new clone has checked
    out nothing else. */
export function defaultBranches(list: ProjectLocalBranchListResult): readonly string[] {
  const branches = originBranches(list);
  const own = list.branches.length === 1 && branches.includes(list.branches[0]!.name) ? list.branches[0]!.name : undefined;
  if (own !== undefined && !INTEGRATION.includes(own) && !RELEASE.includes(own)) return [own];
  const pick = (names: readonly string[]) => own !== undefined && names.includes(own) ? own : names.find((name) => branches.includes(name));
  const usual = [pick(INTEGRATION), pick(RELEASE)].filter((name) => name !== undefined);
  return usual.length ? usual : branches.slice(0, 1);
}

/** Gives a cloned Project its defaults. */
export async function setUpProject(setup: ProjectSetupPort, projectId: string): Promise<SetupResult<null>> {
  const [branches, server] = await Promise.all([setup.defaultBranches(projectId), setup.readiness(true)]);
  if (!branches.ok) return branches;
  if (!server.ok) return server;
  if (!branches.value.length) return { ok: false, message: "The repository has no branches yet." };
  const agent = server.value.agents.find((entry) => entry.usable);
  if (!agent) return { ok: false, message: "No agent on this server can run yet." };
  return setup.finish({ projectId, trackedBranches: branches.value, agentId: agent.agentId });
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
