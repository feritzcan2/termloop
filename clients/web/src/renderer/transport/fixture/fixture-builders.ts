import type {
  PlaybookChangePath,
  ReleasePullRequestDto,
  TaskChangePullRequestDto,
  UnmatchedPullRequestDto,
  PlaybookActionRunDto,
  PlaybookDeterministicCheckDto,
  PlaybookDto,
  PlaybookEvaluationDto,
  PlaybookFixerRunDto,
  PlaybookGateKind,
  PlaybookManualMoveDto,
  PlaybookMilestoneDto,
  PlaybookRuntimeResult,
  PlaybookStepProgressDto,
  PlaybookStoppedTaskDto,
  PlaybookTaskLineDto,
  PlaybookTaskRouteDto,
  SessionDto,
  TaskDto,
  TaskPullRequestLandingDto,
  TaskSourcePullRequestCandidateDto,
  TaskSourcePullRequestDto,
} from "@termloop/contract/current";
import { withDevelopers, type DeveloperSpec } from "./fixture-developers.js";
import { fixtureEnvironment } from "./fixture-run-environment.js";
import type { TeamsProjectSnapshot } from "../../state/teams-snapshot.js";

/** Builders that turn a compact fixture description into complete generated
    contract DTOs. Every value is typed against `@termloop/contract`, so a
    protocol change that the dashboard depends on breaks this file's type
    check instead of drifting silently. */

export type MilestoneSpec = Readonly<{
  id: string;
  title: string;
  gate?: PlaybookGateKind;
  approver?: string;
  check?: PlaybookDeterministicCheckDto;
  completeWhen?: string;
  /** The Team agent that decides it. */
  teamAgentId?: string;
  /** The Team agent that fixes what it blocked. */
  fixerTeamAgentId?: string;
  checkId?: string;
  onYes?: PlaybookMilestoneDto["onYes"];
  onNo?: PlaybookMilestoneDto["onNo"];
  onYesActions?: PlaybookMilestoneDto["onYesActions"];
  onNoActions?: PlaybookMilestoneDto["onNoActions"];
  fixerJob?: PlaybookMilestoneDto["fixerJob"];
  trials?: PlaybookMilestoneDto["trials"];
}>;

export type AnswerSpec = Readonly<Omit<PlaybookStepProgressDto, "taskId" | "evaluator" | "deterministicFallback"> & {
  evaluator?: PlaybookStepProgressDto["evaluator"];
  deterministicFallback?: PlaybookStepProgressDto["deterministicFallback"];
}>;

/** A landing as the server sends it, minus `short_oid`, which the builder
    derives from `commit_oid` the way the server does. */
export type LandingSpec = Readonly<Omit<TaskPullRequestLandingDto, "short_oid">>;

export type ChangeSpec = Readonly<{
  taskId: string;
  title: string;
  createdAtEpochMs: number;
  /** Milestone id the runtime lists the Task at, `done`, `stopped`, or
      `unplaced`. */
  at: string;
  answers: Readonly<Record<string, AnswerSpec>>;
  /** Why it stopped, for `at: "stopped"`. */
  stopped?: Readonly<Omit<PlaybookStoppedTaskDto, "taskId">>;
  /** Its own path, when the workflow has exits. */
  route?: Readonly<Omit<PlaybookTaskRouteDto, "taskId">>;
  /** Where it is on each line, in a workflow with independent lines. */
  lines?: readonly PlaybookTaskLineDto[];
  closed?: boolean;
  evaluating?: boolean;
  evaluationReason?: PlaybookEvaluationDto["reason"];
  pullRequest?: Readonly<{
    number: number;
    owner: string;
    repository: string;
    title?: string;
    url?: string;
    headBranch: string;
    baseBranch: string;
    draft?: boolean;
    author: string | null;
  }>;
  headOid?: string;
  /** Oldest first, as `TaskDto.pull_request_landings`. */
  landings?: readonly LandingSpec[];
  /** The pull requests that bring it to later branches. */
  later?: readonly TaskChangePullRequestDto[];
  /** The pull request was closed without merging (`pull_request_closed_unmerged`). */
  closedUnmerged?: boolean;
  /** A Task Agent reported on this milestone and is still running. */
  agentAt?: string;
  /** The last hand-given move the server keeps for this Task. */
  manualMove?: Readonly<Omit<PlaybookManualMoveDto, "taskId" | "playbookRevision">>;
  /** The runs of its steps' fixers, the newest first. */
  fixerRuns?: readonly Readonly<Omit<PlaybookFixerRunDto, "id" | "taskId">>[];
  /** What its steps did about its answers, the newest first. */
  actionRuns?: readonly Readonly<Omit<PlaybookActionRunDto, "taskId">>[];
}>;

export type ProjectSpec = Readonly<{
  id: string;
  name: string;
  folder: string;
  pipelineName: string;
  milestones: readonly MilestoneSpec[];
  changes: readonly ChangeSpec[];
  trackedBranches: readonly string[];
  sourceState?: TaskSourcePullRequestDto["runtimeState"];
  sourceFailure?: TaskSourcePullRequestDto["failureReason"];
  changePath?: PlaybookChangePath;
  independentLines?: boolean;
  releasePullRequests?: readonly ReleasePullRequestDto[];
  unmatchedPullRequests?: readonly UnmatchedPullRequestDto[];
  /** Its results are written to its pull requests. */
  publishResults?: boolean;
  /** Agents work only on the pull requests of those that are on. */
  developers?: readonly DeveloperSpec[];
  /** Agents work for all of them, not only for those that are on. */
  everyone?: boolean;
}>;

/** A healthy pull-request source. */
export function pullRequestSource(projectId: string, id: string, trackedBranches: readonly string[], publishResults: boolean, now: number): TaskSourcePullRequestDto {
  return {
    id,
    projectId,
    provider: "githubPullRequests",
    name: "GitHub pull requests",
    enabled: true,
    generation: 1,
    trackedBranches: [...trackedBranches],
    importPolicy: "autoAdd",
    autoImportActiveTaskLimit: 50,
    refreshIntervalSeconds: 120,
    runtimeState: "idle",
    failureReason: null,
    lastAttemptAtEpochMs: now - 90_000,
    lastSuccessfulAtEpochMs: now - 90_000,
    retryAfterEpochMs: null,
    candidateCount: 0,
    truncated: false,
    createdAtEpochMs: now - 30 * 86_400_000,
    updatedAtEpochMs: now - 90_000,
    ...(publishResults ? { publishVerdicts: true, verdictPublication: { failureReason: null, failedTaskCount: 0, retryAfterEpochMs: null, lastPublishedAtEpochMs: now - 12 * 60_000 } } : {}),
  };
}

export function milestone(spec: MilestoneSpec): PlaybookMilestoneDto {
  return {
    id: spec.id,
    title: spec.title,
    gate: spec.gate ?? "automatic",
    routineId: `routine-${spec.id}`,
    retryDelaySeconds: 600,
    completeWhen: spec.completeWhen ?? `${spec.title} is done.`,
    whileWaiting: { mode: "off", instructions: "" },
    approver: spec.approver ?? null,
    deterministicCheck: spec.check ?? null,
    agentReport: "off",
    ...(spec.teamAgentId ? { teamAgentId: spec.teamAgentId } : {}),
    ...(spec.fixerTeamAgentId ? { fixerTeamAgentId: spec.fixerTeamAgentId } : {}),
    ...(spec.fixerJob ? { fixerJob: spec.fixerJob } : {}),
    ...(spec.trials ? { trials: spec.trials } : {}),
    ...(spec.checkId ? { checkId: spec.checkId } : {}),
    ...(spec.onYes ? { onYes: spec.onYes } : {}),
    ...(spec.onNo ? { onNo: spec.onNo } : {}),
    ...(spec.onYesActions ? { onYesActions: spec.onYesActions } : {}),
    ...(spec.onNoActions ? { onNoActions: spec.onNoActions } : {}),
  };
}

function task(spec: ChangeSpec, project: ProjectSpec, rank: number, now: number): TaskDto {
  const answerTimes = Object.values(spec.answers).map((answer) => answer.decidedAtEpochMs);
  return {
    id: spec.taskId,
    project_id: project.id,
    title: spec.title,
    brief: null,
    jira_url: null,
    status: spec.closed ? "closed" : "open",
    archived_at_epoch_ms: null,
    branch: spec.pullRequest ? { repository_root: project.folder, name: spec.pullRequest.headBranch } : null,
    worktree: null,
    rank,
    created_at_epoch_ms: spec.createdAtEpochMs,
    updated_at_epoch_ms: Math.min(now, Math.max(spec.createdAtEpochMs, ...answerTimes)),
    // Both fields are optional on the wire and omitted when empty or false.
    ...(spec.landings?.length ? {
      pull_request_landings: spec.landings.map((landing) => ({ ...landing, short_oid: landing.commit_oid.slice(0, 7) })),
    } : {}),
    ...(spec.later?.length ? { change_pull_requests: [...spec.later] } : {}),
    ...(spec.closedUnmerged ? { pull_request_closed_unmerged: true } : {}),
  };
}

function candidate(spec: ChangeSpec, sourceId: string): TaskSourcePullRequestCandidateDto | null {
  const pr = spec.pullRequest;
  if (!pr) return null;
  return {
    sourceId,
    externalId: String(pr.number),
    number: pr.number,
    repositoryOwner: pr.owner,
    repositoryName: pr.repository,
    url: pr.url ?? `https://github.com/${pr.owner}/${pr.repository}/pull/${pr.number}`,
    title: pr.title ?? spec.title,
    baseBranch: pr.baseBranch,
    headBranch: pr.headBranch,
    draft: pr.draft ?? false,
    authorLogin: pr.author,
    updatedAtEpochMs: spec.createdAtEpochMs,
    state: "added",
    taskId: spec.taskId,
    observedGeneration: 1,
    observationSequence: 1,
  };
}

function progress(taskId: string, answer: AnswerSpec, gate: PlaybookMilestoneDto): PlaybookStepProgressDto {
  return {
    evaluator: answer.evaluator ?? (gate.deterministicCheck ? "deterministic" : gate.gate === "human" ? "user" : gate.teamAgentId ? "routine" : "agent"),
    deterministicFallback: answer.deterministicFallback ?? null,
    taskId,
    verdict: answer.verdict,
    evidence: answer.evidence,
    decidedAtEpochMs: answer.decidedAtEpochMs,
    nextAttemptAtEpochMs: answer.nextAttemptAtEpochMs,
    ...(answer.reviewedHeadOid !== undefined ? { reviewedHeadOid: answer.reviewedHeadOid } : {}),
    ...(answer.technicalError !== undefined ? { technicalError: answer.technicalError } : {}),
    ...(answer.waitingOn !== undefined ? { waitingOn: answer.waitingOn } : {}),
    ...(answer.waitingSinceEpochMs !== undefined ? { waitingSinceEpochMs: answer.waitingSinceEpochMs } : {}),
    ...(answer.pullRequestNumber !== undefined ? { pullRequestNumber: answer.pullRequestNumber } : {}),
    ...(answer.rewindCount !== undefined ? { rewindCount: answer.rewindCount } : {}),
    ...(answer.decidedBy !== undefined ? { decidedBy: answer.decidedBy } : {}),
    ...(answer.decisionReason !== undefined ? { decisionReason: answer.decisionReason } : {}),
  };
}

export const FIXTURE_PLAYBOOK_REVISION = 3;

/** A stable Session id (a UUID, as the daemon's) for a fixture Task. */
export function fixtureSessionId(taskId: string, role: "evaluator" | "agent"): string {
  let hash = 0x811c9dc5;
  for (const char of `${role}:${taskId}`) hash = Math.imul(hash ^ char.charCodeAt(0), 0x01000193) >>> 0;
  const hex = hash.toString(16).padStart(8, "0");
  return `${hex}-0000-4000-8000-${role === "evaluator" ? "00000000e7a1" : "00000000a9e7"}`;
}

function fixtureSession(project: ProjectSpec, change: ChangeSpec, role: "evaluator" | "agent"): SessionDto {
  return {
    id: fixtureSessionId(change.taskId, role),
    project_id: project.id,
    name: role === "evaluator" ? "Playbook evaluator" : `Agent: ${change.title}`,
    kind: "Agent",
    process: {
      program: role === "evaluator" ? "claude" : "codex",
      args: [],
      cwd: project.folder,
      agent_id: null,
      template_ref: role === "evaluator" ? "builtin.agent.playbook-evaluator" : null,
      template_version: null,
    },
    lifecycle_state: "running",
    runtime_epoch: 1,
    archived_at_epoch_ms: null,
    resume_failure_reason: null,
    retryable: false,
    closable: true,
    forkable: false,
    ask_to_source_session_id: null,
    run_configuration_id: null,
  };
}

export function projectSnapshot(project: ProjectSpec, now: number): TeamsProjectSnapshot {
  const milestones = project.milestones.map(milestone);
  const sourceId = `source-${project.id}`;
  const playbook: PlaybookDto | null = milestones.length ? {
    projectId: project.id,
    revision: FIXTURE_PLAYBOOK_REVISION,
    activePipelineName: project.pipelineName,
    milestones,
    ...(project.changePath ? { changePath: project.changePath } : {}),
    ...(project.independentLines ? { independentLines: true } : {}),
    savedPipelines: [],
    watches: [],
    updatedAtEpochMs: now - 14 * 86_400_000,
  } : null;
  const open = project.changes.filter((change) => !change.closed);
  // The reviewer is the fixture's one agent that may run commands.
  const readsOnly = (value: PlaybookMilestoneDto) => value.teamAgentId === "pr-reviewer" && !fixtureEnvironment(project.id).enabled;
  const runtime: PlaybookRuntimeResult | null = playbook ? {
    processingTaskIds: open.filter((change) => change.evaluating || change.evaluationReason).map((change) => change.taskId),
    evaluations: open.filter((change) => change.evaluating || change.evaluationReason).map((change) => ({
      routineId: `routine-${change.at}`,
      taskId: change.taskId,
      mode: change.evaluationReason ? "waitingForTaskAgent" : "freshEvaluator",
      sessionId: change.evaluationReason ? null : fixtureSessionId(change.taskId, "evaluator"),
      sourceSessionId: null,
      reason: change.evaluationReason ?? null,
    })),
    activePipelineName: project.pipelineName,
    evaluation: null,
    processingTaskId: null,
    steps: milestones.map((value) => ({
      ...(readsOnly(value) ? { readingOnly: true } : {}),
      milestoneId: value.id,
      routineId: value.routineId,
      waitingTaskIds: open.filter((change) => change.at === value.id).map((change) => change.taskId),
      progress: project.changes.flatMap((change) => {
        const answer = change.answers[value.id];
        return answer ? [{ ...progress(change.taskId, answer, value), ...(readsOnly(value) ? { readingOnly: true } : {}) }] : [];
      }),
      agentReports: open.filter((change) => change.agentAt === value.id).map((change) => ({
        taskId: change.taskId,
        sessionId: fixtureSessionId(change.taskId, "agent"),
        status: "reached" as const,
        evidence: "Tests pass locally; asking for the step to be checked.",
        reportedAtEpochMs: now - 20 * 60_000,
      })),
      nextAttemptAtEpochMs: null,
    })),
    doneTaskIds: open.filter((change) => change.at === "done").map((change) => change.taskId),
    ...(open.some((change) => change.stopped) ? {
      stoppedTasks: open.flatMap((change) => change.stopped ? [{ taskId: change.taskId, ...change.stopped }] : []),
    } : {}),
    ...(open.some((change) => change.route) ? {
      taskRoutes: open.flatMap((change) => change.route ? [{ taskId: change.taskId, ...change.route }] : []),
    } : {}),
    ...(project.independentLines ? {
      taskLines: open.flatMap((change) => change.lines ? [{ taskId: change.taskId, lines: [...change.lines] }] : []),
    } : {}),
    ...(project.changes.some((change) => change.manualMove) ? {
      lastManualMoves: project.changes.flatMap((change) => change.manualMove
        ? [{ taskId: change.taskId, playbookRevision: FIXTURE_PLAYBOOK_REVISION, ...change.manualMove }]
        : []),
    } : {}),
    ...(project.changes.some((change) => change.fixerRuns) ? {
      fixerRuns: project.changes.flatMap((change) => (change.fixerRuns ?? []).map((run) => ({ ...run, id: `fix-${change.taskId}-${run.milestoneId}-${run.attempt}`, taskId: change.taskId }))),
    } : {}),
    ...(project.changes.some((change) => change.actionRuns) ? {
      actionRuns: project.changes.flatMap((change) => (change.actionRuns ?? []).map((run) => ({ ...run, taskId: change.taskId }))),
    } : {}),
    stateRevision: 1,
  } : null;
  const candidates = project.changes.flatMap((change) => {
    const value = candidate(change, sourceId);
    return value ? [value] : [];
  });
  const source: TaskSourcePullRequestDto = {
    ...pullRequestSource(project.id, sourceId, project.trackedBranches, project.publishResults ?? false, now),
    runtimeState: project.sourceState ?? "idle",
    failureReason: project.sourceFailure ?? null,
    lastSuccessfulAtEpochMs: project.sourceFailure ? now - 3 * 3_600_000 : now - 90_000,
    candidateCount: candidates.length,
    ...(project.releasePullRequests ? { releasePullRequests: [...project.releasePullRequests] } : {}),
    ...(project.unmatchedPullRequests ? { unmatchedPullRequests: [...project.unmatchedPullRequests] } : {}),
  };
  const changeFacts = Object.fromEntries(project.changes.flatMap((change) =>
    change.headOid ? [[change.taskId, { headOid: change.headOid }]] : []));
  const snapshot: TeamsProjectSnapshot = {
    project: { id: project.id, name: project.name, folder_path: project.folder },
    playbook,
    runtime,
    tasks: project.changes.map((change, index) => task(change, project, index, now)),
    pullRequestSources: [source],
    pullRequestCandidates: candidates,
    changeFacts,
    sessions: open.flatMap((change) => [
      ...(change.evaluating && !change.evaluationReason ? [fixtureSession(project, change, "evaluator")] : []),
      ...(change.agentAt ? [fixtureSession(project, change, "agent")] : []),
    ]),
  };
  return project.developers ? withDevelopers(snapshot, project.developers, project.everyone) : snapshot;
}
