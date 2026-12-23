import type { PlaybookMilestoneDto } from "@termloop/contract/current";
import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";
import { cleanLine } from "./untrusted.js";
import { trackedBranches } from "./work-model.js";

/** How a change gets from one tracked branch to the next:
    - `singleBranch`: a merge is the end.
    - `releasePullRequest`: one pull request carries many changes on.
    - `pullRequestPerChange`: each change gets a second pull request. */
export type ChangePathKind = "singleBranch" | "releasePullRequest" | "pullRequestPerChange";

/** One pull request of a change, and how it compares with the change's first. */
export type ChangePullRequest = Readonly<{
  targetBranch: string;
  number: number;
  state: "open" | "merged" | "closed";
  match?: Readonly<{ result: "same" | "different" | "unsure"; summary?: string }>;
}>;

/** An open pull request from one tracked branch to the next. */
export type ReleasePullRequest = Readonly<{ number: number; targetBranch: string; taskIds: readonly string[] }>;

/** What a server that knows change paths reports. The protocol carries none
    of it yet: `TeamsProjectSnapshot.changePath` is the one place to fill. */
export type ChangePathInputs = Readonly<{
  kind?: ChangePathKind;
  pullRequests?: Readonly<Record<string, readonly ChangePullRequest[]>>;
  releases?: readonly ReleasePullRequest[];
  /** The steps that judge the second pull request, not the branch before it. */
  secondPullRequestStepIds?: readonly string[];
}>;

export type ChangePath = Readonly<{
  kind: ChangePathKind;
  tracked: readonly string[];
  pullRequests: Readonly<Record<string, readonly ChangePullRequest[]>>;
  releases: readonly ReleasePullRequest[];
  secondPullRequestSteps: ReadonlySet<string>;
}>;

export function changePathOf(project: TeamsProjectSnapshot): ChangePath {
  const inputs = project.changePath ?? {};
  const tracked = trackedBranches(project).map((branch) => cleanLine(branch, 300));
  return {
    kind: inputs.kind ?? (tracked.length === 1 ? "singleBranch" : "releasePullRequest"),
    tracked,
    pullRequests: inputs.pullRequests ?? {},
    releases: inputs.releases ?? [],
    secondPullRequestSteps: new Set(inputs.secondPullRequestStepIds),
  };
}

/** The branch a step only waits for a change to be merged into. */
export function mergeBranch(step: Pick<PlaybookMilestoneDto, "deterministicCheck">): string | null {
  const check = step.deterministicCheck;
  if (check?.kind !== "changeReachedBranch" && check?.kind !== "pullRequestMerged" && check?.kind !== "branchCommitted") return null;
  return cleanLine(check.baseBranch, 300) || null;
}

function listed(names: readonly string[]): string {
  return names.length < 2 ? names.join("") : `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;
}

/** How changes reach the next branch, in one sentence. `branches` are the
    ones the workflow waits for, in its order. */
export function pathSentence(path: ChangePath, branches: readonly string[]): string {
  if (!path.tracked.length) return "This Project follows no pull requests yet, so nothing starts here.";
  if (path.kind === "singleBranch") return `Every change reaches ${path.tracked[0]} in its own pull request. No other branch follows.`;
  const later = listed(branches.slice(1)) || "the next branch";
  return path.kind === "pullRequestPerChange"
    ? `Every change goes to ${later} in its own second pull request. The two are matched by ticket.`
    : `Changes reach ${later} together, in a release pull request.`;
}

const TICKET = /(?<![a-z0-9])([a-z]{2,}[a-z0-9]*)[-_](\d+)(?![a-z0-9])/i;

/** The ticket two pull requests of a change are matched by. */
export function ticketKey(...texts: readonly string[]): string | null {
  for (const text of texts) {
    const found = TICKET.exec(text);
    if (found) return `${found[1]!.toUpperCase()}-${found[2]}`;
  }
  return null;
}
