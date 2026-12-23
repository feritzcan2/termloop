import type { ChangeComparisonResult, ChangePullRequestMatch, ChangePullRequestState, TaskChangePullRequestDto } from "@termloop/contract/current";
import { cleanLine, cleanText, httpsUrl, shortCommit } from "./untrusted.js";

/** A pull request that brings a change to a later branch. */
export type LaterPullRequest = Readonly<{
  number: number;
  url: string | null;
  branch: string;
  state: ChangePullRequestState;
  matchedBy: ChangePullRequestMatch;
  /** Its present commits are the whole change. */
  proven: boolean;
  /** The pull request that took it back. */
  revertedBy: number | null;
  /** What an agent found for exactly the present commits. */
  comparison: Readonly<{ result: ChangeComparisonResult; evidence: string; first: string | null; second: string | null; atEpochMs: number }> | null;
}>;

export function laterPullRequest(value: TaskChangePullRequestDto): LaterPullRequest {
  const { comparison } = value;
  return {
    number: value.number, url: httpsUrl(value.url), branch: cleanLine(value.target_branch, 300), state: value.state, matchedBy: value.matched_by, proven: value.proven,
    revertedBy: value.reverted_by_number ?? null,
    comparison: comparison ? {
      result: comparison.result, evidence: cleanText(comparison.evidence), first: shortCommit(comparison.first_head_oid), second: shortCommit(comparison.second_head_oid), atEpochMs: comparison.compared_at_epoch_ms,
    } : null,
  };
}

/** The one of a change's later pull requests that decides whether it reaches
    a branch, chosen as the server does: a proven one, then one nobody
    compared, then any other; a merged one first, and a newer before an older.
    One that was taken back only counts when there is no other. */
export function decidingPullRequest(later: readonly LaterPullRequest[] | undefined, branch: string): LaterPullRequest | null {
  const here = (later ?? []).filter((pull) => pull.branch === branch)
    .sort((left, right) => Number(right.state === "merged") - Number(left.state === "merged") || right.number - left.number);
  const live = here.filter((pull) => pull.state !== "closedUnmerged" && pull.revertedBy === null);
  return live.find((pull) => pull.proven) ?? live.find((pull) => pull.comparison === null) ?? live[0] ?? here.find((pull) => pull.revertedBy !== null) ?? null;
}

export const MATCH_WORDS: Record<ChangePullRequestMatch, string> = {
  trailer: "It names commits of this change it was cherry-picked from",
  sameCode: "Its code is identical",
  ticket: "Only the ticket is the same",
};

/** What a person has to do about a pull request that matches several changes. */
export const UNMATCHED_NEEDS = "Decide which one it belongs to. Once it is merged, pass the step of that change by hand.";

/** Whether a later pull request is the same change, and who says so. */
export function sameChangeWords(pull: LaterPullRequest): string {
  if (pull.comparison) return { same: "Yes, an agent compared them", missing: "No, work is missing", unclear: "Unclear, the agent could not tell" }[pull.comparison.result];
  return pull.proven ? `Yes, ${pull.matchedBy === "sameCode" ? "the code is identical" : "all of it was cherry-picked"}` : "Not known yet";
}

/** What a person has to do about a later pull request; null when nothing. */
export function personHasTo(pull: LaterPullRequest): string | null {
  const name = `#${pull.number}`;
  if (pull.revertedBy !== null) return `#${pull.revertedBy} took ${name} back, so the change is no longer on ${pull.branch}. Open a new pull request to ${pull.branch}.`;
  if (pull.state === "closedUnmerged") return `${name} was closed without merging. Open a new pull request to ${pull.branch}.`;
  switch (pull.comparison?.result) {
    case "missing": return pull.state === "merged"
      ? `Bring the missing work to ${pull.branch}, then pass the step by hand. If nothing is missing, pass it now.`
      : `Add the missing work to ${name}; new commits are compared again. If nothing is missing, pass the step by hand once ${name} is merged.`;
    case "unclear": return `Compare the two pull requests yourself. If they are the same change, pass the step by hand${pull.state === "merged" ? "" : ` once ${name} is merged`}. If not, ${pull.state === "merged" ? `bring what is missing to ${pull.branch} first` : `add what is missing to ${name}`}.`;
    default: return null;
  }
}
