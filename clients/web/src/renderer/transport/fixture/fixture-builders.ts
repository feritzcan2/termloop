import type {
  PlaybookDeterministicCheckDto,
  PlaybookDto,
  PlaybookEvaluationDto,
  PlaybookGateKind,
  PlaybookManualMoveDto,
  PlaybookMilestoneDto,
  PlaybookRuntimeResult,
  PlaybookStepProgressDto,
  TaskDto,
  TaskPullRequestLandingDto,
  TaskSourcePullRequestCandidateDto,
  TaskSourcePullRequestDto,
} from "@termloop/contract/current";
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
  /** Milestone id the runtime lists the Task at, `done`, or `unplaced`. */
  at: string;
  answers: Readonly<Record<string, AnswerSpec>>;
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
  /** The pull request was closed without merging (`pull_request_closed_unmerged`). */
  closedUnmerged?: boolean;
  /** The last hand-given move the server keeps for this Task. */
  manualMove?: Readonly<Omit<PlaybookManualMoveDto, "taskId" | "playbookRevision">>;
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
}>;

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
    evaluator: answer.evaluator ?? (gate.deterministicCheck ? "deterministic" : gate.gate === "human" ? "user" : "agent"),
    deterministicFallback: answer.deterministicFallback ?? null,
    taskId,
    verdict: answer.verdict,
    evidence: answer.evidence,
    decidedAtEpochMs: answer.decidedAtEpochMs,
    nextAttemptAtEpochMs: answer.nextAttemptAtEpochMs,
    ...(answer.reviewedHeadOid !== undefined ? { reviewedHeadOid: answer.reviewedHeadOid } : {}),
    ...(answer.waitingOn !== undefined ? { waitingOn: answer.waitingOn } : {}),
    ...(answer.waitingSinceEpochMs !== undefined ? { waitingSinceEpochMs: answer.waitingSinceEpochMs } : {}),
    ...(answer.pullRequestNumber !== undefined ? { pullRequestNumber: answer.pullRequestNumber } : {}),
    ...(answer.rewindCount !== undefined ? { rewindCount: answer.rewindCount } : {}),
    ...(answer.decidedBy !== undefined ? { decidedBy: answer.decidedBy } : {}),
    ...(answer.decisionReason !== undefined ? { decisionReason: answer.decisionReason } : {}),
  };
}

export const FIXTURE_PLAYBOOK_REVISION = 3;

export function projectSnapshot(project: ProjectSpec, now: number): TeamsProjectSnapshot {
  const milestones = project.milestones.map(milestone);
  const sourceId = `source-${project.id}`;
  const playbook: PlaybookDto | null = milestones.length ? {
    projectId: project.id,
    revision: FIXTURE_PLAYBOOK_REVISION,
    activePipelineName: project.pipelineName,
    milestones,
    savedPipelines: [],
    watches: [],
    updatedAtEpochMs: now - 14 * 86_400_000,
  } : null;
  const open = project.changes.filter((change) => !change.closed);
  const runtime: PlaybookRuntimeResult | null = playbook ? {
    processingTaskIds: open.filter((change) => change.evaluating || change.evaluationReason).map((change) => change.taskId),
    evaluations: open.filter((change) => change.evaluating || change.evaluationReason).map((change) => ({
      routineId: `routine-${change.at}`,
      taskId: change.taskId,
      mode: change.evaluationReason ? "waitingForTaskAgent" : "freshEvaluator",
      sessionId: change.evaluationReason ? null : `session-eval-${change.taskId}`,
      sourceSessionId: null,
      reason: change.evaluationReason ?? null,
    })),
    activePipelineName: project.pipelineName,
    evaluation: null,
    processingTaskId: null,
    steps: milestones.map((value) => ({
      milestoneId: value.id,
      routineId: value.routineId,
      waitingTaskIds: open.filter((change) => change.at === value.id).map((change) => change.taskId),
      progress: project.changes.flatMap((change) => {
        const answer = change.answers[value.id];
        return answer ? [progress(change.taskId, answer, value)] : [];
      }),
      agentReports: [],
      nextAttemptAtEpochMs: null,
    })),
    doneTaskIds: open.filter((change) => change.at === "done").map((change) => change.taskId),
    ...(project.changes.some((change) => change.manualMove) ? {
      lastManualMoves: project.changes.flatMap((change) => change.manualMove
        ? [{ taskId: change.taskId, playbookRevision: FIXTURE_PLAYBOOK_REVISION, ...change.manualMove }]
        : []),
    } : {}),
    stateRevision: 1,
  } : null;
  const candidates = project.changes.flatMap((change) => {
    const value = candidate(change, sourceId);
    return value ? [value] : [];
  });
  const source: TaskSourcePullRequestDto = {
    id: sourceId,
    projectId: project.id,
    provider: "githubPullRequests",
    name: "GitHub pull requests",
    enabled: true,
    generation: 1,
    trackedBranches: [...project.trackedBranches],
    importPolicy: "autoAdd",
    autoImportActiveTaskLimit: 50,
    refreshIntervalSeconds: 120,
    runtimeState: project.sourceState ?? "idle",
    failureReason: project.sourceFailure ?? null,
    lastAttemptAtEpochMs: now - 90_000,
    lastSuccessfulAtEpochMs: project.sourceFailure ? now - 3 * 3_600_000 : now - 90_000,
    retryAfterEpochMs: null,
    candidateCount: candidates.length,
    truncated: false,
    createdAtEpochMs: now - 30 * 86_400_000,
    updatedAtEpochMs: now - 90_000,
  };
  const changeFacts = Object.fromEntries(project.changes.flatMap((change) =>
    change.headOid ? [[change.taskId, { headOid: change.headOid }]] : []));
  return {
    project: { id: project.id, name: project.name, folder_path: project.folder },
    playbook,
    runtime,
    tasks: project.changes.map((change, index) => task(change, project, index, now)),
    pullRequestSources: [source],
    pullRequestCandidates: candidates,
    changeFacts,
  };
}
