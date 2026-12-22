import type {
  AgentAuthStatusDto,
  AgentCapabilityDto,
  IntegrationStatusDto,
  PlaybookTemplateKind,
  ProjectDto,
  ProjectLocalBranchListResult,
} from "@termloop/contract/current";
import { cleanLine } from "../model/untrusted.js";

/** Adding a Project from the dashboard (admin only): clone a github.com
    repository on the server, pick the branches to follow, a Playbook
    template and an evaluator agent. The daemon refuses every step for a
    read-only device; the dashboard only offers it to a full-scope one. */

export type SetupTemplate = PlaybookTemplateKind;

export const SETUP_TEMPLATES: readonly Readonly<{ id: SetupTemplate; title: string; description: string }>[] = [
  {
    id: "reviewAndMerges",
    title: "Review and follow merges",
    description: "An evaluator agent reviews each pull request, then each tracked branch is a step that passes on its own once the change reaches it.",
  },
  {
    id: "reviewMergesAndEnvironmentChecks",
    title: "Review, merges and environment checks",
    description: "The same, plus an evaluator step after each merge that checks the change works where that branch is deployed.",
  },
];

/** The most branches one pull-request source may track. */
export const TRACKED_BRANCHES_MAX = 10;

/** One thing the server needs before a Project can run on its own. `ok` is
    null when the dashboard could not tell. `next` is what to run on the
    server, as the OS user the daemon runs as. */
export type SetupCheck = Readonly<{ ok: boolean | null; title: string; detail: string; next?: string }>;

export type SetupAgent = Readonly<{
  agentId: string;
  label: string;
  models: readonly string[];
  /** Installed and signed in (or sign-in state unknown). */
  usable: boolean;
  check: SetupCheck;
}>;

export type SetupReadiness = Readonly<{ github: SetupCheck; agents: readonly SetupAgent[] }>;

export type SetupPlan = Readonly<{
  projectId: string;
  /** In order: the first is where pull requests merge first. */
  trackedBranches: readonly string[];
  template: SetupTemplate;
  agentId: string;
  /** Null: the agent's first (default) model. */
  model: string | null;
}>;

export type SetupResult<T> = Readonly<{ ok: true; value: T }> | Readonly<{ ok: false; message: string }>;

/** What `finish` did; a retry skips the parts already done. */
export type SetupFinished = Readonly<{ sourceCreated: boolean; pipelineName: string }>;

/** The setup calls a full-scope transport offers. Absent for a read-only
    connection and for any source that cannot send them. */
export interface ProjectSetupPort {
  readiness(): Promise<SetupResult<SetupReadiness>>;
  cloneRepository(repository: string): Promise<SetupResult<ProjectDto>>;
  remoteBranches(projectId: string): Promise<SetupResult<readonly string[]>>;
  finish(plan: SetupPlan): Promise<SetupResult<SetupFinished>>;
}

const GH_SIGN_IN = "As the OS user the daemon runs as, run gh auth login, then check with gh auth status. For private repositories also run gh auth setup-git so Git can clone with that sign-in.";

/** GitHub sign-in, read the same way `termloopctl teams status` reads it:
    a `connected` GitHub integration counts. */
export function githubCheck(integrations: readonly IntegrationStatusDto[] | null): SetupCheck {
  const title = "GitHub sign-in on the server";
  if (!integrations) return { ok: null, title, detail: "The dashboard could not read it.", next: GH_SIGN_IN };
  const github = integrations.filter((entry) => entry.provider === "github");
  const connected = github.find((entry) => entry.state === "connected");
  if (connected) return { ok: true, title, detail: `Connected${connected.account ? ` as ${cleanLine(connected.account, 80)}` : ""}.` };
  const state = github[0]?.state ?? "notConfigured";
  return {
    ok: false,
    title,
    detail: state === "notInstalled" ? "The GitHub CLI (gh) is not installed on the server." : "Not signed in.",
    next: state === "notInstalled" ? `Install the GitHub CLI (gh) on the daemon's PATH. ${GH_SIGN_IN}` : GH_SIGN_IN,
  };
}

/** Each agent the server offers, with whether it can evaluate now, read
    the same way `termloopctl teams status` reads the evaluator agent. */
export function agentChoices(capabilities: readonly AgentCapabilityDto[], auth: readonly AgentAuthStatusDto[] | null): readonly SetupAgent[] {
  return capabilities.filter((capability) => capability.models.length > 0).map((capability) => {
    const label = cleanLine(capability.label, 60) || cleanLine(capability.agent_id, 60);
    const known = capability.agent_id === "claude" || capability.agent_id === "codex";
    if (!capability.available) {
      return {
        agentId: capability.agent_id, label, models: capability.models, usable: false,
        check: {
          ok: false, title: label, detail: "Not installed on the server.",
          next: known ? `termloopctl agent install --agent ${capability.agent_id}, then termloopctl agent status` : `Install the ${label} CLI on the daemon's PATH and restart the daemon.`,
        },
      };
    }
    const state = auth?.find((entry) => entry.agentId === capability.agent_id)?.authState;
    if (state === "signedOut") {
      return {
        agentId: capability.agent_id, label, models: capability.models, usable: false,
        check: {
          ok: false, title: label, detail: "Installed, not signed in.",
          next: known ? `termloopctl agent login --agent ${capability.agent_id}` : `Sign in ${label} as the OS user the daemon runs as.`,
        },
      };
    }
    return {
      agentId: capability.agent_id, label, models: capability.models, usable: true,
      check: state === "signedIn"
        ? { ok: true, title: label, detail: "Installed and signed in." }
        : { ok: null, title: label, detail: "Installed; the server could not tell whether it is signed in." },
    };
  });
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
