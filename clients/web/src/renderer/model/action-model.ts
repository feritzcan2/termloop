import type { PlaybookActionReason, PlaybookActionRunDto } from "@termloop/contract/current";
import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";
import type { StatusTone } from "../ui/icons.js";
import { actionName } from "./workflow-actions.js";
import { sentTo, type SentTo } from "./developer-message.js";
import { workWaitLabel } from "./work-model.js";
import { cleanLine, cleanText, httpsUrl, shortCommit } from "./untrusted.js";
import { waitRemedy, type WaitRemedy } from "./wait-remedy.js";

/** One thing a step did, or has to do, about an answer of one change. */
export type ActionRunView = Readonly<{
  key: string;
  /** Its name at the server; null from one that gives none. */
  id: string | null;
  label: string;
  tone: StatusTone;
  kind: PlaybookActionRunDto["kind"];
  answer: PlaybookActionRunDto["answer"];
  /** Which answer it follows. */
  on: string;
  headCommit: string | null;
  /** Why it waits or failed; empty when there is nothing to say. */
  reason: string;
  /** What TermLoop itself says about how it went. */
  note: string;
  /** What the acting agent said about it, its own words. */
  message: string;
  /** What it waits for or failed on is the Project's environment. */
  remedy: WaitRemedy | null;
  /** It could not be done, or nobody knows whether it was. */
  error: boolean;
  /** Trying it again may do it twice. */
  mayRepeat: boolean;
  /** Its name for asking once more; null when that is not possible. */
  repeatId: string | null;
  commentUrl: string | null;
  /** The pull request it opened, or the one of another change it shares. */
  pullRequest: OpenedPullRequest | null;
  /** The ones an agent that works on GitHub opened. */
  pullRequests: readonly Readonly<{ number: number; url: string | null }>[];
  /** The developer it wrote to, once it did. */
  sentTo: SentTo | null;
  atEpochMs: number;
}>;

/** A pull request a step opened for this change. */
export type OpenedPullRequest = Readonly<{
  /** "Fix: #12", or "Pull request: #12" for anything else. */
  label: string;
  url: string | null;
  /** Where it stands, in a few words. */
  short: string;
  /** Where it stands and what this change does meanwhile. */
  standing: string;
  taskId: string | null;
}>;

const STATES: Record<PlaybookActionRunDto["state"], Readonly<{ label: string; tone: StatusTone }>> = {
  waiting: { label: "Waiting", tone: "waiting" },
  done: { label: "Posted", tone: "passed" },
  failed: { label: "Technical error", tone: "error" },
  running: { label: "Posting", tone: "evaluating" },
  unclear: { label: "Technical error", tone: "error" },
};

const ACTING: typeof STATES = {
  waiting: { label: "Waiting", tone: "waiting" },
  running: { label: "Running", tone: "evaluating" },
  done: { label: "Done", tone: "passed" },
  failed: { label: "Technical error", tone: "error" },
  unclear: { label: "Technical error", tone: "error" },
};

/** Nothing broke: the change moved on, or a person decided. */
const OVERTAKEN: ReadonlySet<PlaybookActionReason> = new Set(["headMoved", "actionRemoved", "openedByWorkflow", "noLongerNeeded", "cancelled"]);
/** Its agent was at work. */
const PERHAPS_DONE: ReadonlySet<PlaybookActionReason> = new Set(["agentReportedFailure", "noReport", "timedOut", "serverStopped", "outcomeUnknown"]);
const NOT_DONE = { label: "Not done", tone: "notReached" } as const;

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
  toolNotAllowed: "It needs a tool that is not allowed. An admin allows it under Agents, Outside tools.",
  agentUnavailable: "Its agent cannot run on this server now.",
  providerUnsupported: "Its agent uses Codex, and only Claude can act outside TermLoop.",
  agentCouldNotStart: "Its agent could not be started. Nothing was done.",
  agentReportedFailure: "Its agent said that it did not work.",
  noReport: "Its agent ended without saying whether it did it, so it may have happened.",
  timedOut: "Its agent took too long and was stopped, so it may have happened.",
  serverStopped: "The server stopped while the agent was at work, so it may have happened.",
  runEnvironmentOff: "Agents cannot write or test code in this Project yet.",
  branchNotTracked: "The Project does not follow the branch it would go to.",
  agentCannotWrite: "Its agent may not write code. Ask the assistant to change that, or to name another agent.",
  tooManyAtOnce: "Another pull request is being written. It starts when that one is ready.",
  dailyLimit: "This Project got as many pull requests from its workflow as one day allows. It starts when a day has passed.",
  behindAnother: "Another change failed on the same branch, and an agent is looking into that first.",
  openedByWorkflow: "A workflow opened this pull request itself, so no other one is opened for it. A person decides.",
  noLongerNeeded: "The change moved on before it was done.",
  notStartedInTime: "What it needs was missing for a day, so it was given up.",
  notCausedByChange: "Its agent found that this change did not cause the problem, so nothing was opened. A person decides.",
  causeUnsure: "Its agent could not tell what caused the problem, so nothing was opened. A person decides.",
  nothingToSubmit: "Its agent changed nothing, so no pull request was opened.",
  changeNotSubmitted: "The change could not be handed in, so no pull request was opened.",
  pullRequestNotOpened: "The branch was pushed, but its pull request could not be opened. You can open it on GitHub.",
  cancelled: "A person stopped it.",
  repositoryUnavailable: "The server could not get the repository for its agent. Nothing was done.",
  githubNotConnected: "The server is not connected to GitHub for this repository. An admin adds its GitHub App or an access token on the GitHub page.",
};

/** The same reasons, where the words above are about a comment. */
const OPENING_REASONS: Partial<typeof REASONS> = {
  githubAppNotInstalled: "The server has no GitHub App and no access token that may write to this repository. An admin adds one on the GitHub page.",
  permissionDenied: "GitHub does not allow the server's App or access token to push or to open pull requests here.",
  rejected: "GitHub refused it.",
  outcomeUnknown: "GitHub never confirmed it, so it was not tried again. Look for the branch on GitHub.",
  actionRemoved: "The step no longer opens this pull request.",
  timedOut: "Its agent took too long and was stopped.",
  serverStopped: "The server stopped while the agent was at work, so look on GitHub before you run it again.",
};

export function actionReasonLabel(reason: PlaybookActionReason): string {
  return REASONS[reason] ?? `Reason: ${cleanLine(reason, 60)}.`;
}

/** What a pull request a step opened is to the change it is for. */
export function isFix(run: Pick<PlaybookActionRunDto, "kind" | "answer" | "waits">): boolean {
  return run.kind === "pullRequest" && run.answer === "no" && run.waits === true;
}

function openedPullRequest(run: PlaybookActionRunDto): OpenedPullRequest | null {
  const pull = run.pullRequest;
  if (!pull) return null;
  const branch = cleanLine(pull.baseBranch, 255);
  const standing = pull.state === "merged" ? `Merged into ${branch}.${isFix(run) ? " The step is asked again with it." : ""}`
    : pull.state === "closedUnmerged" ? `Closed without merging.${run.waits ? " A person decides." : ""}`
    : `Open, to ${branch}.${run.waits ? " This change waits until it is merged." : " This change does not wait for it."}`;
  return {
    label: `${isFix(run) ? "Fix" : "Pull request"}: #${pull.number}`,
    url: httpsUrl(pull.url),
    short: `#${pull.number} ${pull.state === "merged" ? "is merged" : pull.state === "closedUnmerged" ? "was closed without merging" : "is open"}`,
    standing: `${standing}${pull.shared ? " It was opened for another change that failed on the same branch." : ""}`,
    taskId: pull.taskId ?? null,
  };
}

/** Whether somebody has to do something before the pull request a change
    waits for can land; null when the change waits for none. */
export function heldForPerson(taskId: string, snapshot: TeamsProjectSnapshot): Readonly<{ milestoneId: string; name: string; person: boolean }> | null {
  const run = snapshot.runtime?.actionRuns?.find((value) => value.taskId === taskId && value.holds);
  if (!run) return null;
  const onItsWay = run.pullRequest ? run.pullRequest.state === "open"
    : run.state === "running" || run.state === "waiting" && (!run.reason || run.reason === "tooManyAtOnce" || run.reason === "dailyLimit" || run.reason === "behindAnother");
  return { milestoneId: run.milestoneId, name: actionName(run), person: !onItsWay };
}

/** For a pull request a workflow opened: the change and the step it is for. */
export type OpenedFor = Readonly<{ taskId: string; title: string; step: string; fix: boolean }>;

export function openedFor(taskId: string, snapshot: TeamsProjectSnapshot): readonly OpenedFor[] {
  return [...snapshot.runtime?.actionRuns ?? [], ...snapshot.runtime?.actionTrials ?? []].filter((run) => run.pullRequest?.taskId === taskId).flatMap((run) => {
    const task = snapshot.tasks.find((value) => value.id === run.taskId);
    return task ? [{ taskId: task.id, title: cleanLine(task.title, 300) || "Untitled change", step: cleanLine(run.milestoneTitle, 120), fix: isFix(run) }] : [];
  });
}

/** Said on both changes: each goes to later branches by itself. */
export const BELONG_TOGETHER = "They belong together, and each needs its own pull request to the next branch. Do not take one there without the other.";

/** What a step did about one change, the newest first. */
export function stepActionRuns(milestoneId: string, taskId: string, snapshot: TeamsProjectSnapshot, pullRequestUrl: string | null): readonly ActionRunView[] {
  return actionRunViews((snapshot.runtime?.actionRuns ?? []).filter((run) => run.taskId === taskId && run.milestoneId === milestoneId), pullRequestUrl);
}

/** Runs of actions for one change, whose pull request is at that address. */
export function actionRunViews(runs: readonly PlaybookActionRunDto[], pullRequestUrl: string | null): readonly ActionRunView[] {
  return runs.map((run, index) => {
      const opens = run.kind === "pullRequest";
      const acts = run.kind === "agent" || opens;
      const waits = run.reason ? opens && OPENING_REASONS[run.reason] || (acts && run.reason === "actionRemoved" ? "The step no longer does this." : actionReasonLabel(run.reason))
        : opens && run.waitReason ? workWaitLabel(run.waitReason)
        : run.state !== "waiting" ? "" : opens ? "An agent starts on it soon." : acts ? "An agent does it soon." : "It is posted soon.";
      const ended = run.state === "failed" || run.state === "unclear";
      const state = run.state === "failed" && run.reason && OVERTAKEN.has(run.reason) ? NOT_DONE : (acts ? ACTING : STATES)[run.state] ?? { label: cleanLine(run.state, 40), tone: "notRecorded" as const };
      const to = sentTo(run);
      return {
        key: run.id ?? `${index}:${run.createdAtEpochMs}`,
        id: run.id ?? null,
        label: to ? "Sent" : state.label,
        tone: state.tone,
        kind: run.kind,
        answer: run.answer,
        on: acts ? `${actionName(run)}, on ${run.answer}` : run.answer === "yes" ? "Comment on yes" : "Comment on no",
        headCommit: shortCommit(run.headCommit),
        reason: waits,
        remedy: waitRemedy(run.reason ?? (opens ? run.waitReason : null)),
        note: cleanLine(run.note, 600),
        message: cleanText(run.message, 600),
        error: state.tone === "error",
        // An agent that says it failed may have done a part of it.
        mayRepeat: run.state === "unclear" || run.reason !== undefined && PERHAPS_DONE.has(run.reason),
        repeatId: acts && run.id && ended ? run.id : null,
        commentUrl: pullRequestUrl && run.commentId ? `${pullRequestUrl}#issuecomment-${run.commentId}` : null,
        pullRequest: openedPullRequest(run),
        pullRequests: (run.pullRequests ?? []).map(({ number, url }) => ({ number, url: httpsUrl(url) })),
        sentTo: to,
        atEpochMs: run.finishedAtEpochMs ?? run.createdAtEpochMs,
      };
    });
}
