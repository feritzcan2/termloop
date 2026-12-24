import type { ChangeHistoryDto, ChangeHistoryFailure, ChangePathMismatchDto, WorkflowAssistantTurnDto } from "@termloop/contract/current";
import { laterBranches, type ChangePath } from "./change-path.js";
import { cleanLine } from "./untrusted.js";

const DAY = 24 * 60 * 60_000;

function dateOf(epochMs: number): string {
  return new Date(epochMs).toLocaleDateString("en-GB", { day: "numeric", month: "short", year: "numeric" });
}

const plural = (count: number, one: string) => `${count} ${count === 1 ? one : `${one}s`}`;

/** The button that has the history counted and explained. Null for a Project
    that follows no branch yet. */
export function findLabel(path: ChangePath, branches: readonly string[]): string | null {
  return path.tracked.length ? `Find out how changes reach ${path.tracked.length < 2 ? path.tracked[0] : laterBranches(path, branches)}` : null;
}

/** What the counted history says about this path, and when it was counted.
    Numbers of the server only, never an agent's words. */
export function evidenceSentence(history: ChangeHistoryDto, path: Pick<ChangePath, "kind" | "tracked">): string | null {
  const { kind, tracked } = path;
  if (kind === null) return null;
  const counted = `Counted on ${dateOf(history.countedAtEpochMs)}.`;
  const when = history.truncated ? `Since ${dateOf(history.sinceEpochMs)},` : `In the last ${Math.round((history.countedAtEpochMs - history.sinceEpochMs) / DAY)} days`;
  const more = history.truncated ? "Not everything could be read. " : "";
  if (kind === "singleBranch") {
    const branch = history.branches.find((value) => value.name === tracked[0]);
    return branch ? `${when} ${plural(branch.mergedPullRequests, "pull request")} merged into ${cleanLine(branch.name, 300)}. ${more}${counted}` : null;
  }
  const said = history.hops.filter((hop) => tracked.indexOf(hop.toBranch) > 0).map((hop) => {
    const to = cleanLine(hop.toBranch, 300);
    if (!hop.changes) return `no change reached ${to}`;
    if (kind === "directMerge") return `${hop.sameCommits} of ${plural(hop.changes, "change")} reached ${to} as the same commits`;
    const each = kind === "pullRequestPerChange";
    return `${each ? hop.secondPullRequests : hop.released} of ${plural(hop.changes, "change")} reached ${to} in a ${each ? "second" : "release"} pull request`;
  });
  return said.length ? `${when} ${said.join(", and ")}. ${more}${counted}` : null;
}

/** That the pull requests merged lately tell of another path. */
export function mismatchSentence(mismatch: ChangePathMismatchDto): string {
  const branch = cleanLine(mismatch.branch, 300);
  const since = `${plural(mismatch.count, "pull request")} since ${dateOf(mismatch.sinceEpochMs)}`;
  return mismatch.seems === "releasePullRequest"
    ? `This Project now seems to bring changes to ${branch} together, in release pull requests: ${since}.`
    : `This Project now seems to give every change a pull request of its own to ${branch}: ${since}.`;
}

export function countingNow(turn: WorkflowAssistantTurnDto | undefined): boolean {
  return turn?.state === "waiting" && turn.waitReason === "countingChanges";
}

export const COUNTING = "Counting how changes travelled in the last 90 days. This can take a few minutes.";

const FAILURES: Record<ChangeHistoryFailure, string> = {
  noBranches: "This Project follows no branch. Add one in its settings, then send again.",
  branchMissing: "A branch this Project follows is not in the repository. Correct it in the Project's settings, then send again.",
  repositoryUnavailable: "The server cannot use the Project's folder or its Git. Check both on the server, then send again.",
  notOnGithub: "The repository is not on github.com, so its pull requests cannot be counted. Tell the assistant how changes travel instead.",
  accessRefused: "GitHub does not let this server read the repository. Connect GitHub for it, then send again.",
  rateLimited: "GitHub answers no more questions for now. Send again in an hour.",
  githubUnavailable: "GitHub did not answer. Send again in a few minutes.",
  timedOut: "Counting took too long and was stopped. Send again, or tell the assistant how changes travel.",
  failed: "The repository's history could not be read. Send again, or tell the assistant how changes travel.",
};

/** Why nothing was counted, and what to do about it. */
export function countFailure(failure: ChangeHistoryFailure | undefined): string {
  return `Nothing was counted. ${FAILURES[failure ?? "failed"] ?? FAILURES.failed}`;
}

/** Whether this turn could still count when it is asked again. */
export function asksForCount(turn: WorkflowAssistantTurnDto | undefined): boolean {
  return turn?.countsChanges === true;
}

export function failedCount(turn: WorkflowAssistantTurnDto | undefined): string | null {
  return turn?.state === "failed" && turn.failure === "changesNotCounted" ? countFailure(turn.countFailure) : null;
}

export type PathFacts = Readonly<{ history: ChangeHistoryDto | null; mismatch: ChangePathMismatchDto | null; counting: boolean; /** Why the last count ended without numbers. */ failure: string | null }>;

