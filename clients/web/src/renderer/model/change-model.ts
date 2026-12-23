import type {
  PlaybookDecisionActorDto,
  PlaybookDeterministicCheckDto,
  PlaybookDeterministicFallbackReason,
  PlaybookManualMoveDto,
  PlaybookEvaluationDto,
  PlaybookMilestoneDto,
  PlaybookStepEvaluator,
  PlaybookStepProgressDto,
  PlaybookWaitingOnDto,
  PlaybookWatchDto,
  TaskDto,
  TaskPullRequestLandingDto,
  TaskSourcePullRequestCandidateDto,
  TeamAgentDto,
} from "@termloop/contract/current";
import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";
import { heldForPerson, openedFor, stepActionRuns, type ActionRunView, type OpenedFor, type OpenedPullRequest } from "./action-model.js";
import { chainPlaces, changeLine, mergedLine, type LinePlace, leading, reportedPlaces, type ChangeLine, type Standing } from "./change-lines.js";
import { serviceName } from "./flow-tools.js";
import { changeFix, fixes, removedStepFixes, stepFixer, type ChangeFixView, type FixerRunView, type StepFixerView } from "./fixer-model.js";
import { decidingPullRequest, laterPullRequest, type LaterPullRequest } from "./later-pull-request.js";
import { changeRoute, stoppedTask, stopView, taskRoute, walkedSteps, type ChangeRouteView, type StopView } from "./route-model.js";
import { offChange } from "./off-change.js";
import { changeSessions, type ChangeSessionView } from "./session-model.js";
import { cleanLine, cleanText, httpsUrl, pullRequestRef, shortCommit } from "./untrusted.js";

/** How a step's gate is decided, as people talk about it. */
export type GateKind = "automatic" | "human" | "deterministic";

/** Where a change stands at one step of its path. `notRecorded` is a step the
    change is past but for which the server kept no answer. */
export type StepState = "passed" | "waiting" | "blocked" | "notReached" | "notRecorded";

/** The verdict shown on a card for the step the change stands at.
    `closedUnmerged` overrides the step's own verdict: the Task's pull request
    was closed without merging, so nothing lands until a person decides.
    `stopped`: an answer ended its walk before Done, until a person moves it.
    `off`: its developer is off, so nothing starts for it. */
export type CurrentVerdict = "passed" | "waiting" | "blocked" | "evaluating" | "pending" | "done" | "stopped" | "closedUnmerged" | "off";

export type AttentionKind = "closedUnmerged" | "stopped" | "blocked" | "noEvaluator" | "cannotEvaluate" | "humanGate" | "reverted";

export type Attention = Readonly<{ kind: AttentionKind; label: string }>;

export type PullRequestView = Readonly<{
  ref: string;
  number: number;
  url: string | null;
  title: string;
  authorLogin: string | null;
  headBranch: string;
  baseBranch: string;
  draft: boolean;
}>;

export type StepView = Readonly<{
  milestoneId: string;
  title: string;
  gate: GateKind;
  kind: StepKind;
  approver: string | null;
  checkLabel: string | null;
  state: StepState;
  isCurrent: boolean;
  evaluator: PlaybookStepEvaluator | null;
  evidence: string;
  reviewedCommit: string | null;
  /** The answer was given for a commit other than the pull request's head. */
  reviewedOlderCommit: boolean;
  decidedAtEpochMs: number | null;
  waitingSinceEpochMs: number | null;
  nextAttemptAtEpochMs: number | null;
  waitingOn: string | null;
  fallback: string | null;
  /** Said when the step's agent may run commands but could only read. */
  readingOnly: string | null;
  rewindCount: number;
  /** Who gave this answer by hand (cleaned display text), or null when an
      evaluator, check or routine gave it. */
  decidedBy: string | null;
  /** The reason given with a hand-given answer (cleaned), or "". */
  decisionReason: string;
  /** The agent that changes the pull request after this step was blocked. */
  fixer: StepFixerView | null;
  /** What the step did about its answers beside that, the newest first. */
  actions: readonly ActionRunView[];
  /** On the change's own path. Null when the server keeps no path for it:
      the steps are then walked in order. */
  walked: boolean | null;
}>;

/** The last time a person moved the change by hand, as the server keeps it
    (current state only, not a history). */
export type ManualMoveView = Readonly<{
  by: string;
  reason: string;
  direction: "forward" | "backward" | "same";
  from: string;
  to: string;
  atEpochMs: number;
  /** The move was made on an earlier version of the Playbook, so the step
      names may not match the positions it recorded. */
  earlierPipeline: boolean;
}>;

/** One tracked branch the change reached, as the server reported it. */
export type LandingView = Readonly<{
  branch: string;
  /** Seven-hex short commit of the merge result on that branch, or null when
      the server sent something that is not one. */
  commit: string | null;
  pullRequestNumber: number;
  /** `own`: the Task's own pull request merged it here. `promotion`: a pull
      request between two tracked branches carried it on. `later`: one of its
      own did. */
  carrier: "own" | "later" | "promotion";
  landedAtEpochMs: number;
}>;

export type ChangePosition =
  | Readonly<{ kind: "step"; milestoneId: string; index: number }>
  | Readonly<{ kind: "done" }>
  /** Ended at a step before Done; `index` is -1 once that step is gone. */
  | Readonly<{ kind: "stopped"; milestoneId: string; index: number }>
  | Readonly<{ kind: "unplaced" }>;

export type ChangeView = Readonly<{
  projectId: string;
  projectName: string;
  taskId: string;
  title: string;
  /** The Task is closed (or archived): the change has left the board. */
  closed: boolean;
  /** Its developer is off in this Project (see off-change). */
  off: boolean;
  pullRequest: PullRequestView | null;
  /** The pull request's head commit when the source reports it, otherwise
      the commit the current step last reviewed (see `headCommitReported`). */
  headCommit: string | null;
  /** False when the source carries no head commit (the daemon does not yet),
      so `headCommit` is only the last reviewed one. */
  headCommitReported: boolean;
  /** With independent lines, the step of `standings` that matters most. */
  position: ChangePosition;
  positionTitle: string;
  /** Its state on every line of the workflow, in the lines' order. */
  lines: readonly ChangeLine[];
  /** The lines start by themselves, and the server says where it is on each. */
  independent: boolean;
  /** Every step it stands at: at most one, unless lines are independent. */
  standings: readonly Standing[];
  verdict: CurrentVerdict;
  /** When the change arrived at (or was last re-asked at) its current step. */
  sinceEpochMs: number;
  attention: Attention | null;
  /** The current step's answer was given for an older commit. */
  verdictOnOlderCommit: boolean;
  steps: readonly StepView[];
  /** Null when the server keeps no path for the change. */
  route: ChangeRouteView | null;
  /** Set while the change is stopped and needs a person. */
  stop: StopView | null;
  /** The agent that fixes, or fixed, the pull request at any step. */
  fix: ChangeFixView | null;
  /** Pull requests its steps opened, the newest first. */
  opened: readonly OpenedPullRequest[];
  /** The changes it was opened for, when a workflow opened it. */
  openedFor: readonly OpenedFor[];
  /** Every change needs a pull request of its own to the next branch. */
  perChange: boolean;
  /** Fixes pushed at steps that have since left the Playbook. */
  removedStepFixes: readonly FixerRunView[];
  /** Where the change has landed, in order of arrival. Empty when the server
      reports no landing (an older server never reports one). */
  landings: readonly LandingView[];
  /** The branch the change reached last, or null when it reached none. */
  furthestBranch: string | null;
  /** The pull requests that bring it to later branches, the newest first. */
  later: readonly LaterPullRequest[];
  /** The Task's pull request was closed without merging; the Task stays open. */
  closedUnmerged: boolean;
  lastManualMove: ManualMoveView | null;
  /** What a hand-given decision is checked against: the Playbook's revision
      and how many steps the change has passed. Null when there is no
      Playbook or the change is not placed on it. */
  decisionBasis: Readonly<{ playbookRevision: number; passedMilestoneCount: number }> | null;
  /** The Sessions whose terminals belong to this change (see session-model). */
  sessions: readonly ChangeSessionView[];
}>;

/** Who decided, as display text. The name is the one the server's owner gave
    the device's pairing code: untrusted, cleaned to one line. */
export function actorLabel(actor: PlaybookDecisionActorDto): string {
  if (actor.kind === "local") return "the server's owner";
  return cleanLine(actor.deviceName ?? "", 80) || "a paired device";
}

function positionLabel(passed: number, milestones: readonly PlaybookMilestoneDto[]): string {
  const milestone = milestones[passed];
  if (!milestone) return passed >= milestones.length ? "Done" : `step ${passed + 1}`;
  return `${passed + 1}. ${cleanLine(milestone.title, 120) || "Untitled step"}`;
}

function manualMoveView(move: PlaybookManualMoveDto, milestones: readonly PlaybookMilestoneDto[], playbookRevision: number | null): ManualMoveView {
  const from = move.fromPassedMilestoneCount;
  const to = move.toPassedMilestoneCount;
  return {
    by: actorLabel(move.movedBy),
    reason: cleanText(move.reason ?? ""),
    direction: to > from ? "forward" : to < from ? "backward" : "same",
    from: positionLabel(from, milestones),
    to: positionLabel(to, milestones),
    atEpochMs: move.movedAtEpochMs,
    earlierPipeline: playbookRevision !== null && move.playbookRevision !== playbookRevision,
  };
}

const FALLBACK_LABELS: Record<PlaybookDeterministicFallbackReason, string> = {
  noTaskBranch: "the Task has no branch",
  unsupportedRepository: "the repository host is not supported",
  providerUnavailable: "the Git host is unavailable",
  unauthorized: "the Git host refused the server's credentials",
  offline: "the server is offline",
  rateLimited: "the Git host rate-limited the server",
  timeout: "the Git host timed out",
  providerFailure: "the Git host returned an error",
  multipleMatches: "more than one pull request matches",
  checksUnsupported: "checks are not supported for this repository",
  commitsUnavailable: "commits could not be read",
  changeComparison: "the code of the change's two pull requests differs",
};

/** Fallbacks that will not clear without someone changing configuration. */
const STUCK_FALLBACKS: ReadonlySet<PlaybookDeterministicFallbackReason> = new Set([
  "unauthorized",
  "unsupportedRepository",
  "noTaskBranch",
  "multipleMatches",
]);

const NO_EVALUATOR_REASONS: ReadonlySet<NonNullable<PlaybookEvaluationDto["reason"]>> = new Set([
  "noEvaluatorAgent",
  "evaluatorUnavailable",
]);

/** Waits of a step whose agent runs commands. */
const RUN_ENVIRONMENT_REASONS: Partial<Record<NonNullable<PlaybookEvaluationDto["reason"]>, string>> = {
  runEnvironmentMissing: "its agent runs commands, and this Project has no run environment turned on",
  containerRuntimeUnavailable: "the server cannot run containers now",
  runImageMissing: "the run environment's image is not on the server",
  runContainerFailed: "the container for its commands could not be started",
  runDiskLimit: "its run used more disk than the run environment allows and was stopped; an admin can raise the limit in the Project's settings",
  runCacheMissing: "the dependency cache is gone from the server's container engine; an admin must warm it again in the Project's settings",
  runNetworkUnavailable: "the server's container engine cannot limit its run to the allowed hosts; it needs Docker 28 or newer",
  runProxyImageMissing: "the proxy image its allowed hosts need is not on the server; an admin must pull it",
  runProxyFailed: "the proxy for its allowed hosts could not be started",
};

/** A step whose agent may run commands, in a Project that gives it nothing to
    run them in. A fact, not something a person has to do. */
export const READS_ONLY_HERE = "This agent runs no tests or other commands here, because the Project has no run environment turned on. It answers from what it reads.";
const ANSWERED_READING_ONLY = "The agent ran no tests or other commands for this answer, because the Project had no run environment turned on. It answered from what it read.";

/** The server says it about the step as it is now. */
export function readsOnlyHere(snapshot: TeamsProjectSnapshot, milestone: Pick<PlaybookMilestoneDto, "id" | "deterministicCheck">): boolean {
  return milestone.deterministicCheck === null && snapshot.runtime?.steps.find((step) => step.milestoneId === milestone.id)?.readingOnly === true;
}

export function gateKind(milestone: PlaybookMilestoneDto): GateKind {
  if (milestone.deterministicCheck) return "deterministic";
  return milestone.gate === "human" ? "human" : "automatic";
}

/** The branch an automatic step waits for a change to reach, when its check
    names one. */
export function awaitedBranch(milestone: Pick<PlaybookMilestoneDto, "deterministicCheck">): string | null {
  const check = milestone.deterministicCheck;
  if (!check?.baseBranch) return null;
  return check.kind === "changeReachedBranch" || check.kind === "pullRequestMerged" || check.kind === "branchCommitted"
    ? cleanLine(check.baseBranch, 300) || null : null;
}

/** How a step is shown: automatic steps about a branch have a look of their own. */
export type StepKind = GateKind | "branch";

export function stepKind(milestone: PlaybookMilestoneDto): StepKind {
  return awaitedBranch(milestone) === null ? gateKind(milestone) : "branch";
}

export function checkLabel(milestone: PlaybookMilestoneDto): string | null {
  return milestone.deterministicCheck ? deterministicCheckLabel(milestone.deterministicCheck) : null;
}

export function deterministicCheckLabel(check: PlaybookDeterministicCheckDto): string {
  const base = check.baseBranch ? cleanLine(check.baseBranch, 120) : null;
  switch (check.kind) {
    case "pullRequestOpen": return "Pull request is open";
    case "pullRequestChecksPassing": return "Pull request checks pass";
    case "pullRequestMerged": return base ? `Pull request merged into ${base}` : "Pull request merged";
    case "branchCommitted": return base ? `Commit reached ${base}` : "Branch has commits";
    case "changeReachedBranch": return base ? `Change reached ${base}` : "Change reached the branch";
    default: return "Deterministic check";
  }
}

export function waitingOnLabel(waitingOn: PlaybookWaitingOnDto | undefined, watches: readonly PlaybookWatchDto[]): string | null {
  if (!waitingOn) return null;
  const reference = waitingOn.reference ? cleanLine(waitingOn.reference, 160) : "";
  const suffix = reference ? ` ${reference}` : "";
  switch (waitingOn.kind) {
    case "githubRun": return `GitHub run${suffix}`;
    case "pullRequest": return `Pull request${suffix}`;
    case "jiraIssue": return `Jira${suffix}`;
    case "agentWork": return "Agent work on the Task";
    case "connector": return `Connector${suffix} (unavailable)`;
    case "watch": {
      const watch = watches.find((value) => value.id === waitingOn.watchId);
      return `Watch: ${cleanLine(watch?.title ?? waitingOn.watchId ?? "unnamed", 160)}`;
    }
    default: return reference || "Something outside TermLoop";
  }
}

/** Pull request candidate for each Task, by Task id. A Task may be linked
    from several sources; the most recently updated candidate wins. */
export function candidatesByTask(candidates: readonly TaskSourcePullRequestCandidateDto[]): Map<string, TaskSourcePullRequestCandidateDto> {
  const byTask = new Map<string, TaskSourcePullRequestCandidateDto>();
  for (const candidate of candidates) {
    if (!candidate.taskId) continue;
    const existing = byTask.get(candidate.taskId);
    if (!existing || existing.updatedAtEpochMs < candidate.updatedAtEpochMs) byTask.set(candidate.taskId, candidate);
  }
  return byTask;
}

function pullRequestView(candidate: TaskSourcePullRequestCandidateDto): PullRequestView {
  return {
    ref: pullRequestRef(candidate.repositoryOwner, candidate.repositoryName, candidate.number),
    number: candidate.number,
    url: httpsUrl(candidate.url),
    title: cleanLine(candidate.title, 300),
    authorLogin: candidate.authorLogin ? cleanLine(candidate.authorLogin, 80) : null,
    headBranch: cleanLine(candidate.headBranch, 200),
    baseBranch: cleanLine(candidate.baseBranch, 200),
    draft: candidate.draft,
  };
}

/** The runtime is the authority for a Task's position: the first step that
    lists it as waiting, else done, else stopped, else not placed yet. */
export function positionOf(taskId: string, snapshot: TeamsProjectSnapshot): ChangePosition {
  const milestones = snapshot.playbook?.milestones ?? [];
  for (const step of snapshot.runtime?.steps ?? []) {
    if (!step.waitingTaskIds.includes(taskId)) continue;
    const index = milestones.findIndex((milestone) => milestone.id === step.milestoneId);
    if (index >= 0) return { kind: "step", milestoneId: step.milestoneId, index };
  }
  if (snapshot.runtime?.doneTaskIds.includes(taskId)) return { kind: "done" };
  const stopped = stoppedTask(taskId, snapshot);
  if (stopped) return { kind: "stopped", milestoneId: stopped.milestoneId, index: milestones.findIndex((milestone) => milestone.id === stopped.milestoneId) };
  return { kind: "unplaced" };
}

function progressFor(snapshot: TeamsProjectSnapshot, milestoneId: string, taskId: string): PlaybookStepProgressDto | undefined {
  const found = snapshot.runtime?.steps
    .find((step) => step.milestoneId === milestoneId)
    ?.progress.find((progress) => progress.taskId === taskId);
  // Without the service it asks, an agent answered neither yes nor no.
  return found?.verdict === "blocked" && found.waitingOn?.kind === "connector" ? { ...found, verdict: "waiting" } : found;
}

function attentionFor(
  milestone: PlaybookMilestoneDto,
  progress: PlaybookStepProgressDto | undefined,
  evaluation: PlaybookEvaluationDto | undefined,
): Attention | null {
  const title = cleanLine(milestone.title, 120);
  if (progress?.verdict === "blocked") return { kind: "blocked", label: `Blocked at ${title}` };
  if (evaluation?.reason === "teamAgentMissing") return { kind: "noEvaluator", label: `The agent ${title} names is not on this server` };
  if (evaluation?.reason === "teamAgentUnavailable") return { kind: "noEvaluator", label: `The agent ${title} names cannot run on this server` };
  if (evaluation?.reason === "outsideToolNotAllowed") return { kind: "cannotEvaluate", label: `Cannot check ${title}: its agent uses an outside tool that is not allowed on this server` };
  const cannotRun = evaluation?.reason ? RUN_ENVIRONMENT_REASONS[evaluation.reason] : undefined;
  if (cannotRun) return { kind: "cannotEvaluate", label: `Cannot check ${title}: ${cannotRun}` };
  if (evaluation?.reason && NO_EVALUATOR_REASONS.has(evaluation.reason)) {
    return { kind: "noEvaluator", label: `No evaluator agent can check ${title}` };
  }
  if (progress?.waitingOn?.kind === "connector") {
    return { kind: "cannotEvaluate", label: `Cannot check ${title}: no access to ${serviceName(progress.waitingOn.reference)}` };
  }
  if (progress?.deterministicFallback && STUCK_FALLBACKS.has(progress.deterministicFallback)) {
    return { kind: "cannotEvaluate", label: `Cannot check ${title}: ${FALLBACK_LABELS[progress.deterministicFallback]}` };
  }
  if (gateKind(milestone) === "human" && progress?.verdict !== "passed") {
    const approver = milestone.approver ? cleanLine(milestone.approver, 80) : "a person";
    return { kind: "humanGate", label: `Waiting for ${approver} to approve ${title}` };
  }
  return null;
}

const CLOSED_UNMERGED_ATTENTION: Attention = {
  kind: "closedUnmerged",
  label: "Pull request closed without merging",
};

/** The server's landings, oldest first, cleaned for display. The DTO is
    already in order of arrival; the stable sort only guards against a server
    that is not. The Task's own pull request is the one its candidate names;
    without a candidate, the first landing is its own (the DTO's promise). */
export function landingViews(
  landings: readonly TaskPullRequestLandingDto[] | undefined,
  ownPullRequestNumber: number | null,
  later: readonly number[] = [],
): LandingView[] {
  return [...landings ?? []]
    .map((landing, index) => ({ landing, index }))
    .sort((left, right) => left.landing.landed_at_epoch_ms - right.landing.landed_at_epoch_ms || left.index - right.index)
    .map(({ landing, index }) => ({
      branch: cleanLine(landing.branch, 200) || "unnamed branch",
      commit: shortCommit(landing.short_oid) ?? shortCommit(landing.commit_oid),
      pullRequestNumber: landing.pull_request_number,
      carrier: (ownPullRequestNumber !== null ? landing.pull_request_number === ownPullRequestNumber : index === 0) ? "own" : later.includes(landing.pull_request_number) ? "later" : "promotion",
      landedAtEpochMs: landing.landed_at_epoch_ms,
    }));
}

/** For a line that stopped where the server kept no record of its own. */
function stopWithout(milestone: PlaybookMilestoneDto | undefined, progress: PlaybookStepProgressDto | undefined, atEpochMs: number): StopView {
  const stepTitle = cleanLine(milestone?.title, 120) || "a removed step";
  return { stepTitle, reason: `${stepTitle} was answered no, and its line ends there.`, evidence: cleanText(progress?.evidence ?? ""), atEpochMs };
}

/** One change (a pull-request Task) as the dashboard shows it. Closed Tasks
    are not changes on the board; callers filter them out first. */
export function changeView(
  task: TaskDto,
  snapshot: TeamsProjectSnapshot,
  candidate: TaskSourcePullRequestCandidateDto | undefined,
  agents: readonly TeamAgentDto[] = [],
): ChangeView {
  const milestones = snapshot.playbook?.milestones ?? [];
  const watches = snapshot.playbook?.watches ?? [];
  const facts = snapshot.changeFacts?.[task.id];
  const headOid = facts?.headOid ?? null;
  const repository = candidate ? { owner: candidate.repositoryOwner, name: candidate.repositoryName } : null;
  const placed = positionOf(task.id, snapshot);
  const placedIndex = placed.kind === "step" || placed.kind === "stopped" ? placed.index : placed.kind === "done" ? milestones.length : -1;
  const reported = reportedPlaces(task.id, snapshot);
  const places = reported ?? chainPlaces(task.id, snapshot, placed);
  const placeOf = (index: number) => places.find(({ line }) => index >= line.first && index < line.end);

  const route = taskRoute(task.id, snapshot);
  const path = route ? reported ? route.path : walkedSteps(route, milestones[placedIndex]?.id) : [];
  const closed = task.status === "closed" || task.archived_at_epoch_ms !== null;
  const closedUnmerged = task.pull_request_closed_unmerged === true;
  const later = (task.change_pull_requests ?? []).map(laterPullRequest).sort((left, right) => right.number - left.number);
  const held = heldForPerson(task.id, snapshot);
  const evaluations = snapshot.runtime?.evaluations.filter((value) => value.taskId === task.id) ?? [];
  const processing = Boolean(snapshot.runtime?.processingTaskIds.includes(task.id));

  const standingAt = (index: number, stoppedAt: number | null): Standing => {
    const milestone = milestones[index];
    const progress = milestone && progressFor(snapshot, milestone.id, task.id);
    const evaluation = reported ? evaluations.find((value) => value.routineId === milestone?.routineId) : evaluations[0];
    const evaluating = processing && (evaluation ? !evaluation.reason : !reported);
    const awaited = milestone && awaitedBranch(milestone);
    const takenBack = awaited ? decidingPullRequest(later, awaited) : null;
    const waits = held && (!reported || held.milestoneId === milestone?.id) ? held : null;
    return {
      milestoneId: milestone?.id ?? "", index, stopped: stoppedAt !== null,
      verdict: stoppedAt !== null ? "stopped" : progress?.verdict === "blocked" ? "blocked" : evaluating ? "evaluating" : progress?.verdict ?? "pending",
      attention: stoppedAt !== null ? closed ? null : { kind: "stopped", label: `Stopped at ${cleanLine(milestone?.title, 120) || "a removed step"}` }
        : waits ? waits.person ? { kind: "blocked", label: `"${waits.name}" did not get merged. A person decides how this change goes on` } : null
        : milestone ? attentionFor(milestone, progress, evaluation) ?? (takenBack?.revertedBy ? { kind: "reverted", label: `#${takenBack.revertedBy} took it back from ${takenBack.branch}` } : null)
        : null,
      noAccessTo: progress?.verdict === "waiting" && progress.waitingOn?.kind === "connector" ? serviceName(progress.waitingOn.reference) : null,
      fixing: milestone !== undefined && fixes(task.id, milestone.id, snapshot),
      sinceEpochMs: stoppedAt ?? progress?.waitingSinceEpochMs ?? progress?.decidedAtEpochMs ?? task.created_at_epoch_ms,
    };
  };
  // Once it merged, nobody asks the pull request's steps any more.
  const settled = (place: LinePlace) => reported !== null && place.line.start === null && Boolean(task.pull_request_landings?.length) && (place.state === "at" || place.state === "stopped");
  const stoppedTasks = snapshot.runtime?.stoppedTasks?.filter((value) => value.taskId === task.id) ?? [];
  const standings: readonly Standing[] = reported
    ? reported.flatMap((place) => place.index === null || settled(place) || (place.state === "at" && place.index < 0) ? [] : [standingAt(place.index, place.state === "stopped"
      ? stoppedTasks.find((value) => value.milestoneId === milestones[place.index!]?.id)?.stoppedAtEpochMs ?? place.startedAtEpochMs ?? task.updated_at_epoch_ms : null)])
    : placed.kind === "step" ? [standingAt(placed.index, null)] : placed.kind === "stopped" ? [standingAt(placed.index, stoppedTasks[0]!.stoppedAtEpochMs)] : [];
  const lead = leading(standings);
  // Between two lines a change waits for the next branch.
  const next = reported?.find((place) => place.state === "notStarted" && place.line.start !== null);
  const position: ChangePosition = !reported ? placed
    : lead ? { kind: lead.stopped ? "stopped" : "step", milestoneId: lead.milestoneId, index: lead.index }
    : next ? { kind: "step", milestoneId: next.line.start!, index: next.line.first } : { kind: "done" };
  const stopped = lead?.stopped ? stoppedTasks.find((value) => !reported || value.milestoneId === lead.milestoneId) : undefined;
  const stop: StopView | null = stopped ? stopView(stopped, reported !== null) : lead?.stopped ? stopWithout(milestones[lead.index], progressFor(snapshot, lead.milestoneId, task.id), lead.sinceEpochMs) : null;

  const steps: StepView[] = milestones.map((milestone, index) => {
    const progress = progressFor(snapshot, milestone.id, task.id);
    const walked = route ? path.includes(milestone.id) : null;
    const isCurrent = standings.some((standing) => standing.index === index);
    const place = placeOf(index);
    const begins = place?.line.start === milestone.id;
    const reached = isCurrent || (!reported ? walked ?? index <= placedIndex
      : place?.state === "done" ? progress !== undefined || begins || (walked ?? true)
      : place?.state === "at" || place?.state === "stopped" ? progress !== undefined || index < place.index! && (walked ?? true)
      : place?.state === "notFollowed" && begins);
    // What starts an independent line is no question: it happened.
    const state: StepState = !reached ? "notReached" : progress ? progress.verdict : isCurrent ? "waiting" : reported && begins ? "passed" : "notRecorded";
    const reviewed = progress?.reviewedHeadOid ?? null;
    return {
      milestoneId: milestone.id,
      title: cleanLine(milestone.title, 120),
      gate: gateKind(milestone),
      kind: stepKind(milestone),
      approver: milestone.approver ? cleanLine(milestone.approver, 80) : null,
      checkLabel: checkLabel(milestone),
      state,
      isCurrent,
      evaluator: progress?.evaluator ?? null,
      evidence: cleanText(progress?.evidence ?? ""),
      reviewedCommit: shortCommit(reviewed),
      reviewedOlderCommit: Boolean(reviewed && headOid && reviewed.toLowerCase() !== headOid.toLowerCase()),
      decidedAtEpochMs: progress?.decidedAtEpochMs ?? null,
      waitingSinceEpochMs: progress?.waitingSinceEpochMs ?? null,
      nextAttemptAtEpochMs: progress?.nextAttemptAtEpochMs ?? null,
      waitingOn: progress?.verdict === "passed" ? null : waitingOnLabel(progress?.waitingOn, watches),
      fallback: progress?.deterministicFallback ? FALLBACK_LABELS[progress.deterministicFallback] : null,
      readingOnly: progress?.readingOnly ? ANSWERED_READING_ONLY : isCurrent && !lead?.stopped && readsOnlyHere(snapshot, milestone) ? READS_ONLY_HERE : null,
      rewindCount: progress?.rewindCount ?? 0,
      decidedBy: progress?.decidedBy ? actorLabel(progress.decidedBy) : null,
      decisionReason: cleanText(progress?.decisionReason ?? ""),
      fixer: stepFixer(milestone, task.id, snapshot, agents, repository),
      actions: stepActionRuns(milestone.id, task.id, snapshot, candidate ? httpsUrl(candidate.url) : null),
      walked,
    };
  });

  const current = lead && steps[lead.index];
  const landings = landingViews(task.pull_request_landings, candidate?.number ?? null, later.map((pull) => pull.number));
  const manualMove = snapshot.runtime?.lastManualMoves?.find((move) => move.taskId === task.id);

  const verdict: CurrentVerdict = closedUnmerged && !closed ? "closedUnmerged"
    : position.kind === "done" ? "done" : lead?.verdict ?? (next ? "waiting" : "pending");
  const lastAnswer = Math.max(task.updated_at_epoch_ms, ...steps.map((step) => step.decidedAtEpochMs ?? 0));

  const view: ChangeView = {
    projectId: snapshot.project.id,
    projectName: cleanLine(snapshot.project.name, 120),
    taskId: task.id,
    title: cleanLine(task.title, 300) || "Untitled change",
    closed,
    off: false,
    pullRequest: candidate ? pullRequestView(candidate) : null,
    headCommit: shortCommit(headOid) ?? current?.reviewedCommit ?? null,
    headCommitReported: shortCommit(headOid) !== null,
    position,
    positionTitle: position.kind === "step" ? steps[position.index]?.title ?? "" : position.kind === "done" ? "Done" : stop ? `Stopped at ${stop.stepTitle}` : "Not placed yet",
    lines: places.map((place) => settled(place) ? mergedLine(place, steps[place.index ?? -1]?.state === "blocked") : changeLine(place, standings.find((standing) => standing.index === place.index))),
    independent: reported !== null,
    standings,
    verdict,
    sinceEpochMs: lead?.sinceEpochMs ?? (position.kind === "unplaced" ? task.created_at_epoch_ms : lastAnswer),
    attention: closedUnmerged && !closed ? CLOSED_UNMERGED_ATTENTION
      : lead?.attention ?? null,
    verdictOnOlderCommit: current?.reviewedOlderCommit ?? false,
    steps,
    route: changeRoute(route, path, milestones),
    stop,
    fix: changeFix(task.id, snapshot),
    opened: steps.flatMap((step) => step.actions.flatMap((run) => run.pullRequest ? [run.pullRequest] : [])),
    openedFor: openedFor(task.id, snapshot),
    perChange: snapshot.playbook?.changePath === "pullRequestPerChange",
    removedStepFixes: removedStepFixes(milestones, task.id, snapshot, repository),
    landings,
    furthestBranch: landings.at(-1)?.branch ?? null,
    later,
    closedUnmerged,
    lastManualMove: manualMove ? manualMoveView(manualMove, milestones, snapshot.playbook?.revision ?? null) : null,
    decisionBasis: snapshot.playbook && snapshot.runtime && placedIndex >= 0
      ? { playbookRevision: snapshot.playbook.revision, passedMilestoneCount: placedIndex }
      : null,
    sessions: changeSessions(snapshot, task.id),
  };
  return !closed && snapshot.runtime?.offTaskIds?.includes(task.id) ? offChange(view) : view;
}

/** Every open change in a Project, in the runtime's order within each step. */
export function projectChanges(snapshot: TeamsProjectSnapshot): ChangeView[] {
  const candidates = candidatesByTask(snapshot.pullRequestCandidates);
  return snapshot.tasks
    .filter((task) => task.status === "open" && task.archived_at_epoch_ms === null)
    .map((task) => changeView(task, snapshot, candidates.get(task.id)));
}
