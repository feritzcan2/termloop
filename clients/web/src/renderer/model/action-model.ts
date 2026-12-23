import type { PlaybookActionReason, PlaybookActionRunDto } from "@termloop/contract/current";
import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";
import type { StatusTone } from "../ui/icons.js";
import { cleanLine, shortCommit } from "./untrusted.js";

/** One thing a step did, or has to do, about an answer of one change. */
export type ActionRunView = Readonly<{
  key: string;
  label: string;
  tone: StatusTone;
  /** Which answer it follows. */
  on: string;
  headCommit: string | null;
  /** Why it waits or failed; empty when there is nothing to say. */
  reason: string;
  commentUrl: string | null;
  atEpochMs: number;
}>;

const STATES: Record<PlaybookActionRunDto["state"], Readonly<{ label: string; tone: StatusTone }>> = {
  waiting: { label: "Waiting", tone: "waiting" },
  done: { label: "Posted", tone: "passed" },
  failed: { label: "Not posted", tone: "blocked" },
};

const REASONS: Record<PlaybookActionReason, string> = {
  publishingOff: "This Project's pull-request source does not write results to pull requests. An admin turns that on in the Project's settings.",
  githubAppNotInstalled: "The server's GitHub App is not installed on this repository and it has no access token for it, and a comment is never posted with the server's own login.",
  permissionDenied: "GitHub does not allow the server's App or access token to comment on this pull request. The GitHub page shows which permission is missing.",
  credentialsInvalid: "GitHub refused the server's App or access token.",
  rateLimited: "GitHub limited how much the server may send.",
  providerUnavailable: "GitHub did not answer.",
  notFound: "GitHub does not know this pull request.",
  rejected: "GitHub refused the comment.",
  malformedResponse: "GitHub's answer could not be read.",
  outcomeUnknown: "GitHub never said whether the comment was posted, so it was not sent again. Look at the pull request.",
  headMoved: "The pull request got a new commit first.",
  actionRemoved: "The step no longer posts this comment.",
  pullRequestUnavailable: "The pull request is not one this Project follows now.",
};

export function actionReasonLabel(reason: PlaybookActionReason): string {
  return REASONS[reason] ?? `Reason: ${cleanLine(reason, 60)}.`;
}

/** What a step did about one change, the newest first. */
export function stepActionRuns(milestoneId: string, taskId: string, snapshot: TeamsProjectSnapshot, pullRequestUrl: string | null): readonly ActionRunView[] {
  return (snapshot.runtime?.actionRuns ?? [])
    .filter((run) => run.taskId === taskId && run.milestoneId === milestoneId)
    .map((run, index) => {
      const state = STATES[run.state] ?? { label: cleanLine(run.state, 40), tone: "notRecorded" as const };
      return {
        key: `${index}:${run.createdAtEpochMs}`,
        label: state.label,
        tone: state.tone,
        on: run.answer === "yes" ? "Comment on yes" : "Comment on no",
        headCommit: shortCommit(run.headCommit),
        reason: run.reason ? actionReasonLabel(run.reason) : run.state === "waiting" ? "It is posted soon." : "",
        commentUrl: pullRequestUrl && run.commentId ? `${pullRequestUrl}#issuecomment-${run.commentId}` : null,
        atEpochMs: run.finishedAtEpochMs ?? run.createdAtEpochMs,
      };
    });
}
