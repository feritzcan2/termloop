import type { PlaybookActionReason, PlaybookActionRunDto } from "@termloop/contract/current";
import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";
import type { StatusTone } from "../ui/icons.js";
import { actionName } from "./workflow-actions.js";
import { cleanLine, cleanText, shortCommit } from "./untrusted.js";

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
  /** What the acting agent said about it, its own words. */
  message: string;
  /** Its name for asking once more; null when that is not possible. */
  repeatId: string | null;
  commentUrl: string | null;
  atEpochMs: number;
}>;

const STATES: Record<PlaybookActionRunDto["state"], Readonly<{ label: string; tone: StatusTone }>> = {
  waiting: { label: "Waiting", tone: "waiting" },
  done: { label: "Posted", tone: "passed" },
  failed: { label: "Not posted", tone: "blocked" },
  running: { label: "Posting", tone: "evaluating" },
  unclear: { label: "Unclear", tone: "notRecorded" },
};

const ACTING: typeof STATES = {
  waiting: { label: "Waiting", tone: "waiting" },
  running: { label: "Running", tone: "evaluating" },
  done: { label: "Done", tone: "passed" },
  failed: { label: "Failed", tone: "blocked" },
  unclear: { label: "Unclear", tone: "notRecorded" },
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
  toolNotAllowed: "It needs a tool that is not allowed. An admin allows it on the Team page under Tools.",
  agentUnavailable: "Its agent cannot run on this server now.",
  providerUnsupported: "Its agent uses Codex, and only Claude can act outside TermLoop.",
  agentCouldNotStart: "Its agent could not be started. Nothing was done.",
  agentReportedFailure: "Its agent said that it did not work.",
  noReport: "Its agent ended without saying whether it did it, so it may have happened.",
  timedOut: "Its agent took too long and was stopped, so it may have happened.",
  serverStopped: "The server stopped while the agent was at work, so it may have happened.",
};

export function actionReasonLabel(reason: PlaybookActionReason): string {
  return REASONS[reason] ?? `Reason: ${cleanLine(reason, 60)}.`;
}

/** What a step did about one change, the newest first. */
export function stepActionRuns(milestoneId: string, taskId: string, snapshot: TeamsProjectSnapshot, pullRequestUrl: string | null): readonly ActionRunView[] {
  return (snapshot.runtime?.actionRuns ?? [])
    .filter((run) => run.taskId === taskId && run.milestoneId === milestoneId)
    .map((run, index) => {
      const acts = run.kind === "agent";
      const state = (acts ? ACTING : STATES)[run.state] ?? { label: cleanLine(run.state, 40), tone: "notRecorded" as const };
      return {
        key: run.id ?? `${index}:${run.createdAtEpochMs}`,
        label: state.label,
        tone: state.tone,
        on: acts ? `${actionName(run)}, on ${run.answer}` : run.answer === "yes" ? "Comment on yes" : "Comment on no",
        headCommit: shortCommit(run.headCommit),
        reason: acts && run.reason === "actionRemoved" ? "The step no longer does this." : run.reason ? actionReasonLabel(run.reason) : run.state === "waiting" ? acts ? "An agent does it soon." : "It is posted soon." : "",
        message: cleanText(run.message, 600),
        repeatId: acts && run.id && (run.state === "failed" || run.state === "unclear") ? run.id : null,
        commentUrl: pullRequestUrl && run.commentId ? `${pullRequestUrl}#issuecomment-${run.commentId}` : null,
        atEpochMs: run.finishedAtEpochMs ?? run.createdAtEpochMs,
      };
    });
}
