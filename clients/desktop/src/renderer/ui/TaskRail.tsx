import { Fragment, memo, useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useOverlayLease } from "./overlay-lease.js";
import type { TaskAgentStartView } from "../pending-task-agent-start.js";
import { useDraggable, useDroppable, type DraggableAttributes, type DraggableSyntheticListeners } from "@dnd-kit/core";
import type { AgentGroupLayout } from "../../layout/model.js";
import { agentName, basename, canDismissTaskWorktreeProvisioning, isLiveSession, sessionIsPlaybookEvaluator, taskJiraIssueKey, type AgentStatus, type BranchCommitSummary, type GitHostProjection, type RunConfiguration, type RunRuntime, type Session, type Task, type TaskDeleteWorktreeResult, type TaskDeleteWorktreeReview, type WorkflowConfiguration, type WorkflowExecution } from "../model.js";
import { agentActivityIsOlder, agentActivityPriority, agentAttention, agentGroupActivityPriority, agentLastKnownActivityAtEpochMs, sessionState } from "../session-presentation.js";
import { integrationTone, taskChangeCount, taskChangeLabel, taskChangedFileLabel, taskDivergence, taskIntegration, taskPrimaryAction, taskRowAccessibleName, taskRowTone, taskStage, type TaskDivergence, type TaskIntegration, type TaskNextStepKind, type TaskSignalTone, type TaskStage } from "../task-presentation.js";
import { Icon, agentIconName } from "./Icon.js";
import { OverlayPortal } from "./OverlayPortal.js";
import { AskToHelperRow, MenuButton, SessionRowButton, SessionRowClose, askToSessionGroups, sessionRelationshipLabel } from "./SessionRow.js";
import { BindBranchDialog } from "./task-dialogs/bind-branch-dialog.js";
import { ProvisionWorktreeDialog } from "./task-dialogs/provision-worktree-dialog.js";
import { DeleteTaskDialog } from "./task-dialogs/delete-task-dialog.js";
import { RepairWorktreeDialog } from "./task-dialogs/repair-worktree-dialog.js";
import { TaskEditor, type EditorState, type TaskCreateOutcome, type TaskStartSelection } from "./task-dialogs/task-editor.js";
import type { AgentCapabilityDto, AgentLibraryEntry, ProjectLocalBranchListResult, ProjectTaskAutomationGetResult, RunConfigurationCreateParams, RunConfigurationDto, RunConfigurationImproverTarget, RunConfigurationUpdateParams, TaskDeveloperNoteDto, TaskProvisionWorktreeParams, TaskRepairWorktreeParams, TaskWorktreeCleanupPreviewDto, TaskWorktreeRepairPreviewDto } from "@termloop/contract/current";
import { pullRequestIdentity, type ChangesOpenSource } from "../change-source.js";
import { isAssistantSession } from "./AssistantRail.js";
import { isProjectRelocationDragCandidate, isTaskRelocationDragCandidate, useOptionalSidebarSessionDnd, type SessionDropPlacement } from "./SidebarSessionDnd.js";
import { readWorktreeParentPath, writeWorktreeParentPath } from "../worktree-parent-memory.js";
import { readWorktreeFiles, rememberWorktreeFile } from "../worktree-file-memory.js";
import { readWorktreeBaseRef, writeWorktreeBaseRef } from "../worktree-base-ref-memory.js";
import { readTaskCollapsed, writeTaskCollapsed } from "../task-collapse-memory.js";
import { readFavoriteTaskIds, writeFavoriteTaskIds } from "../task-favorite-memory.js";
import { readParkedTaskIds, writeParkedTaskIds } from "../task-park-memory.js";
import { RunSessionLine, TaskRunLaunchers, runCommandsBySessionId, runtimesBySessionId } from "./TaskRuns.js";
import type { RunImprovement } from "./TaskRuns.js";
import { TaskWorkflowLaunchers } from "./TaskWorkflows.js";
import { TaskWorkflowActivity } from "./TaskWorkflowActivity.js";
import { AgentGroupFrame, agentSessionClusterMembers, agentSessionClusters, type AgentSessionCluster } from "./AgentGroup.js";
import { TaskDeveloperNotes } from "./TaskDeveloperNotes.js";
import { compactBranchName, plainTaskBrief, taskCardStatus, taskCardTitle } from "../task-card-copy.js";

type MenuState = { taskId: string; x: number; y: number; invoker: HTMLElement };
let taskRowRenderCount = 0;

/// Archive paging keeps a Project with hundreds of closed Tasks from mounting
/// every row at once; search appears once the list outgrows a single glance.
/// The active board stays a glanceable stack of cards until it no longer fits
/// one glance; past that a filter finds a Task faster than scrolling does.
const ACTIVE_SEARCH_THRESHOLD = 4;

/// Case-insensitive match over the facts a person remembers a Task by: its
/// title, brief, branch, and ticket key. Every whitespace-separated word must hit.
export function filterTasks(tasks: readonly Task[], query: string): Task[] {
  const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) return [...tasks];
  return tasks.filter((task) => {
    const haystack = [task.title, task.brief ?? "", task.branch?.name ?? "", task.jira_url ? taskJiraIssueKey(task.jira_url) ?? "" : ""]
      .join(" ")
      .toLowerCase();
    return words.every((word) => haystack.includes(word));
  });
}

/// The board shows every Task with work in flight: an open one, and any Task
/// still holding a worktree on disk, even after close or archive, because a
/// worktree left behind must stay visible until it is removed.
export function taskShownOnBoard(task: Task): boolean {
  return task.status === "open" || task.worktree !== null;
}

export function taskRowRenders(): number {
  return taskRowRenderCount;
}

/// Sessions are Project-scoped; grouping them under a Task is a read-only
/// projection, never a stored link. Live containment comes from core's presence
/// projection. A stopped descriptor retains only its original canonical cwd,
/// so it stays with the Task only when that cwd exactly equals the current
/// worktree root.
export function taskAttachedSessionIds(
  tasks: readonly Task[],
  sessionsById: ReadonlyMap<string, Session>,
): ReadonlySet<string> {
  const ids = new Set<string>();
  for (const task of tasks) {
    for (const attached of task.worktree_presence?.attached_sessions ?? []) {
      const session = sessionsById.get(attached.session_id);
      if (session && !isAssistantSession(session)) ids.add(attached.session_id);
    }
    const worktreePath = task.worktree?.path;
    if (!worktreePath) continue;
    for (const session of sessionsById.values()) {
      if (session.process.cwd === worktreePath
        && !isAssistantSession(session)) ids.add(session.id);
    }
  }
  return ids;
}

/// A Session's own Task is never a relocation target: it already lives inside
/// that worktree, so the group must not light up or accept the drop for it.
export function taskRelocationDropEnabled(
  task: Task,
  sessionsById: ReadonlyMap<string, Session>,
  deleting: boolean,
  draggedSession: Session | undefined,
): boolean {
  return task.status === "open"
    && task.archived_at_epoch_ms === null
    && !deleting
    && draggedSession !== undefined
    && isTaskRelocationDragCandidate(draggedSession)
    && !taskAttachedSessionIds([task], sessionsById).has(draggedSession.id);
}

/// The Sessions a Task shows: the ones running in its checkout, plus the
/// projected descendants those Sessions launched. Shared with the Task detail page so both
/// surfaces answer "who is working on this Task" the same way.
/// `attachedToAnyTask` keeps a fork or helper that lives in another Task's
/// worktree out of this Task, even though it still descends from one of ours.
export function taskSessions(
  task: Task,
  sessionsById: ReadonlyMap<string, Session>,
  attachedToAnyTask: ReadonlySet<string> = new Set(),
): Session[] {
  const ids = taskAttachedSessionIds([task], sessionsById);
  const attachedElsewhere = new Set([...attachedToAnyTask].filter((sessionId) => !ids.has(sessionId)));
  const nestedHelpers = askToHelpersForSources(ids, sessionsById, attachedElsewhere);
  const presentationIds = new Set([...ids, ...nestedHelpers]);
  return [...presentationIds].flatMap((sessionId) => {
    const session = sessionsById.get(sessionId);
    return session ? [session] : [];
  });
}

/// The agent a Task click opens: a live agent, else the Task's last own agent
/// that is neither archived nor an ask_to helper, whose terminal offers the
/// resume.
export function taskAgentToOpen(sessions: readonly Session[]): Session | undefined {
  return sessions.find((session) => session.kind === "Agent" && isLiveSession(session))
    ?? sessions.filter((session) => session.kind === "Agent"
      && session.archived_at_epoch_ms === null
      && session.ask_to_source_session_id === null).at(-1);
}

function liveAgentMembers(group: AgentSessionCluster): Session[] {
  return agentSessionClusterMembers(group).filter(
    (session) => session.kind === "Agent" && isLiveSession(session),
  );
}

function taskGroupHasOlderActivity(
  group: AgentSessionCluster,
  statusesById: ReadonlyMap<string, AgentStatus>,
  reviewReadySessionIds: ReadonlySet<string>,
  nowEpochMs: number,
): boolean {
  const members = liveAgentMembers(group);
  return members.length > 0
    && agentGroupActivityPriority(members, statusesById, reviewReadySessionIds) >= 4
    && members.every((session) => agentActivityIsOlder(session, statusesById.get(session.id), nowEpochMs));
}

/// Task rows keep terminals and stopped context in their existing slots while
/// live Agent groups follow the same activity order as All Active Agents.
/// Ask-To helpers move with their exact source and contribute their loudest
/// state to the aggregate group priority.
function taskSessionGroupsByActivity(
  sessions: readonly Session[],
  statusesById: ReadonlyMap<string, AgentStatus>,
  reviewReadySessionIds: ReadonlySet<string>,
  nowEpochMs: number,
  manualGroups: readonly AgentGroupLayout[],
  detachedRelationshipSessionIds: ReadonlySet<string>,
): AgentSessionCluster[] {
  const groups = agentSessionClusters(sessions, manualGroups, detachedRelationshipSessionIds);
  const activeGroups = groups.filter((group) => liveAgentMembers(group).length > 0);
  const priority = (group: AgentSessionCluster) => agentGroupActivityPriority(
    liveAgentMembers(group),
    statusesById,
    reviewReadySessionIds,
  );
  const latestObservation = (group: AgentSessionCluster) => Math.max(...liveAgentMembers(group).map(
    (session) => agentLastKnownActivityAtEpochMs(statusesById.get(session.id)),
  ));
  activeGroups.sort((left, right) => {
    const leftPriority = priority(left);
    const rightPriority = priority(right);
    const priorityDifference = leftPriority - rightPriority;
    if (priorityDifference !== 0) return priorityDifference;
    const ageDifference = Number(taskGroupHasOlderActivity(left, statusesById, reviewReadySessionIds, nowEpochMs))
      - Number(taskGroupHasOlderActivity(right, statusesById, reviewReadySessionIds, nowEpochMs));
    if (ageDifference !== 0) return ageDifference;
    return latestObservation(right) - latestObservation(left);
  });

  let activeIndex = 0;
  return groups.map((group) => liveAgentMembers(group).length > 0
    ? activeGroups[activeIndex++]!
    : group);
}

/// Favorites form the leading group and parked Tasks the trailing one; parking
/// wins over favoriting. Within each group, live work floats loudest-first
/// using the same activity ranking as the row's agent dots. Equal entries
/// retain their durable order.
export function openTasksByActivity(
  tasks: readonly Task[],
  sessionsById: ReadonlyMap<string, Session>,
  statusesById: ReadonlyMap<string, AgentStatus>,
  reviewReadySessionIds: ReadonlySet<string>,
  favoriteTaskIds: ReadonlySet<string> = new Set(),
  parkedTaskIds: ReadonlySet<string> = new Set(),
): Task[] {
  const quiet = Number.MAX_SAFE_INTEGER;
  const attachedToAnyTask = taskAttachedSessionIds(tasks, sessionsById);
  const priority = (task: Task): number => {
    const liveAgents = taskSessions(task, sessionsById, attachedToAnyTask)
      .filter((session) => session.kind === "Agent" && isLiveSession(session));
    return liveAgents.length === 0
      ? quiet
      : agentGroupActivityPriority(liveAgents, statusesById, reviewReadySessionIds);
  };
  return tasks
    .map((task, index) => ({
      task,
      index,
      priority: priority(task),
      group: parkedTaskIds.has(task.id) ? 2 : favoriteTaskIds.has(task.id) ? 0 : 1,
    }))
    .sort((left, right) => left.group !== right.group
      ? left.group - right.group
      : left.priority === right.priority
        ? left.index - right.index
        : left.priority - right.priority)
    .map((entry) => entry.task);
}

/// Playbook evaluators belong to the Steward panel, so Task cards drop them.
/// The runtime evaluation list alone lags the Session list on both ends of an
/// evaluation, so the evaluator's own launch provenance also hides it.
export function withoutPlaybookEvaluators(
  sessionsById: ReadonlyMap<string, Session>,
  evaluations: readonly { sessionId: string | null }[],
): ReadonlyMap<string, Session> {
  const evaluatorIds = new Set(evaluations.flatMap((evaluation) => evaluation.sessionId ? [evaluation.sessionId] : []));
  const isEvaluator = (session: Session) => evaluatorIds.has(session.id)
    || sessionIsPlaybookEvaluator(session);
  if (![...sessionsById.values()].some(isEvaluator)) return sessionsById;
  return new Map([...sessionsById].filter(([, session]) => !isEvaluator(session)));
}

/// Helper nesting is an independent exact source-Session projection. It does
/// not make the helper Task-attached or place it under Task lifecycle authority.
/// A helper in `attachedElsewhere` belongs to another Task's worktree, so it
/// and its own descendants stay out of this one.
export function askToHelpersForSources(
  sourceIds: ReadonlySet<string>,
  sessionsById: ReadonlyMap<string, Session>,
  attachedElsewhere: ReadonlySet<string> = new Set(),
): ReadonlySet<string> {
  const helpers = new Set<string>();
  const attached = new Set(sourceIds);
  // Helpers arrive parent-first, so a descendant joins only through a kept parent.
  for (const group of askToSessionGroups([...sessionsById.values()])) {
    for (const helper of group.helpers) {
      if (attachedElsewhere.has(helper.session.id)) continue;
      if (attached.has(helper.source.id) || helpers.has(helper.source.id)) helpers.add(helper.session.id);
    }
  }
  return helpers;
}

export type TaskRailProps = {
  projectId: string | undefined;
  projectFolder: string | undefined;
  tasks: readonly Task[];
  gitHostProjections: readonly GitHostProjection[];
  branchCommitSummaries: readonly BranchCommitSummary[];
  runConfigurations: readonly RunConfiguration[];
  workflowConfigurations: readonly WorkflowConfiguration[];
  workflowExecutions: readonly WorkflowExecution[];
  agentProfiles: readonly AgentLibraryEntry[];
  runRuntimes: readonly RunRuntime[];
  runStateRevision: number;
  sessionsById: ReadonlyMap<string, Session>;
  agentGroups?: readonly AgentGroupLayout[] | undefined;
  detachedRelationshipSessionIds?: ReadonlySet<string> | undefined;
  detachRelationship?: ((sessionId: string) => void) | undefined;
  renameAgentGroup?: ((sessionId: string, name: string) => void) | undefined;
  ungroupAgentGroup?: ((sessionId: string) => void) | undefined;
  statusesById: ReadonlyMap<string, AgentStatus>;
  reviewReadySessionIds: ReadonlySet<string>;
  selectedSessionId: string | undefined;
  visibleSessionIds: ReadonlySet<string>;
  menuSessionId: string | undefined;
  deletingTaskIds: ReadonlySet<string>;
  provisioningTaskIds?: ReadonlySet<string> | undefined;
  /// The pending or failed first Agent of an approved Jira Task, by Task ID.
  agentStarts?: ReadonlyMap<string, TaskAgentStartView> | undefined;
  retryAgentStart?: ((taskId: string) => void) | undefined;
  dismissAgentStart?: ((taskId: string) => void) | undefined;
  selectSession(sessionId: string): void;
  openSessionMenu(sessionId: string, x: number, y: number, invoker: HTMLElement): void;
  dismissSession(sessionId: string): void;
  resumeSession(sessionId: string): void;
  disabled: boolean;
  createTask(title: string, brief: string | null): Promise<TaskCreateOutcome>;
  updateTask(taskId: string, title: string, brief: string | null): Promise<string | undefined>;
  updateTaskDeveloperNotes(taskId: string, expected: readonly TaskDeveloperNoteDto[], next: readonly TaskDeveloperNoteDto[]): Promise<string | undefined>;
  bindTaskBranch(taskId: string, repositoryPath: string, branchName: string): Promise<string | undefined>;
  listProjectLocalBranches(projectId: string): Promise<ProjectLocalBranchListResult>;
  loadProjectTaskAutomation?(projectId: string): Promise<ProjectTaskAutomationGetResult>;
  provisionTaskWorktree(params: TaskProvisionWorktreeParams): Promise<string | undefined>;
  dismissTaskWorktreeProvisioning(taskId: string, operationId: string): Promise<string | undefined>;
  /** Present only on the local connection, where the OS can open the worktree. */
  revealTaskWorktree?: ((projectId: string, taskId: string) => Promise<void>) | undefined;
  openTaskWorktreeFile?: ((projectId: string, taskId: string, relativePath: string | null) => Promise<string | null>) | undefined;
  inspectTaskWorktreeCleanup(taskId: string): Promise<TaskWorktreeCleanupPreviewDto>;
  /** Re-reads the Task's changes, pull requests, and commits on demand. */
  refreshTask?: ((taskId: string) => Promise<void>) | undefined;
  openTaskChanges(taskId: string, source: ChangesOpenSource): void;
  /// Clicking a Task row puts it on the stage. The rail only raises the intent;
  /// the Shell owns which surface the stage is showing.
  openTaskDetail(taskId: string): void;
  detailTaskId: string | undefined;
  /// Pointing at or clicking a Task card lets the Shell highlight that Task
  /// wherever else it is shown, such as the Steward's Playbook. Both must be
  /// stable callbacks: Task cards are memoized.
  taskHovered?: ((taskId: string | undefined) => void) | undefined;
  taskClicked?: ((taskId: string) => void) | undefined;
  /// The Task pointed at elsewhere, such as on the Steward's Playbook; its
  /// card looks pointed at here too.
  hoveredElsewhereTaskId?: string | undefined;
  /// A request from elsewhere, such as the Steward's Playbook, to reveal one
  /// Task's card: it grows back, scrolls into view, and its live agent takes
  /// focus. Each new nonce is one request.
  revealRequest?: { taskId: string; nonce: number } | undefined;
  /// Called once a reveal request was carried out, so its owner drops it and
  /// a card that mounts later (a section move, a view switch) never replays it.
  revealHandled?: ((nonce: number) => void) | undefined;
  agentCapabilities: readonly AgentCapabilityDto[];
  launchTaskTerminal(taskId: string): Promise<string | undefined>;
  launchTaskAgent(taskId: string, agentId: string, model?: string, permission?: AgentCapabilityDto["permissions"][number], reasoning?: AgentCapabilityDto["reasoning"][number], kickoffMessage?: string): Promise<string | undefined>;
  launchTaskWorkflow(taskId: string, workflowId: string, goal: string): Promise<string | undefined>;
  openWorkflowEditor(workflowId?: string, taskId?: string): void;
  runImprovement: RunImprovement;
  setupRunImprovement(projectId: string, target: RunConfigurationImproverTarget): void;
  saveRunConfiguration(params: RunConfigurationCreateParams | RunConfigurationUpdateParams): Promise<RunConfigurationDto | string>;
  deleteRunConfiguration(configurationId: string): Promise<string | undefined>;
  cancelWorkflowExecution(executionId: string): Promise<string | undefined>;
  launchTaskRun(taskId: string, configurationId: string, restart: boolean, forceSetup?: boolean): Promise<string | undefined>;
  inspectTaskWorktreeRepair(taskId: string, candidatePath: string): Promise<TaskWorktreeRepairPreviewDto>;
  repairTaskWorktree(params: TaskRepairWorktreeParams): Promise<string | undefined>;
  dismissTaskWorktreeRepair(taskId: string, operationId: string): Promise<string | undefined>;
  setTaskClosed(taskId: string, closed: boolean): Promise<void>;
  /// Archived Tasks are rendered by the dedicated Archived section; this rail
  /// only uses the count to pick its first-visit empty state.
  archivedTaskCount: number;
  closeTaskAndWorktree(taskId: string, review?: TaskDeleteWorktreeReview): Promise<TaskDeleteWorktreeResult>;
  openExternal(url: string, runSessionId?: string): Promise<void>;
  provisionRequestedTaskId?: string | undefined;
  provisionRequestHandled?(): void;
  /// The Create Task action lives in the Shell's tab bar now that this rail has
  /// no title row; the Shell raises the request and this rail opens its editor.
  createRequested?: boolean | undefined;
  createRequestHandled?(): void;
  overlayVisibilityChanged(visible: boolean): void;
  overlayContainer: Element | undefined;
  nowEpochMs?: number | undefined;
};

export function TaskRail(props: TaskRailProps) {
  const [activeQuery, setActiveQuery] = useState("");
  const [favoriteTaskIds, setFavoriteTaskIds] = useState<ReadonlySet<string>>(() => readFavoriteTaskIds(props.projectId));
  const [parkedTaskIds, setParkedTaskIds] = useState<ReadonlySet<string>>(() => readParkedTaskIds(props.projectId));
  const [renamingTaskTab, setRenamingTaskTab] = useState<{ taskId: string; title: string; busy: boolean; error: string | undefined }>();
  const taskListId = useId();
  const [editor, setEditor] = useState<EditorState>();
  const [menu, setMenu] = useState<MenuState>();
  const [taskMenuPosition, setTaskMenuPosition] = useState({ left: 8, top: 8 });
  const [clockNowEpochMs, setClockNowEpochMs] = useState(Date.now);
  useEffect(() => {
    if (props.nowEpochMs !== undefined) return;
    const handle = window.setInterval(() => setClockNowEpochMs(Date.now()), 60_000);
    return () => window.clearInterval(handle);
  }, [props.nowEpochMs]);
  const nowEpochMs = props.nowEpochMs ?? clockNowEpochMs;
  const [closeTarget, setCloseTarget] = useState<Task>();
  const [bindTarget, setBindTarget] = useState<Task>();
  const [provisionTarget, setProvisionTarget] = useState<Task>();
  /// Seeded from the per-Project client-local memory so the suggestion
  /// survives app restarts; every write refreshes both the state and the store.
  const [lastWorktreeParentPath, setLastWorktreeParentPath] = useState<string | undefined>(
    () => readWorktreeParentPath(props.projectId),
  );
  useEffect(() => {
    setLastWorktreeParentPath(readWorktreeParentPath(props.projectId));
  }, [props.projectId]);
  const rememberParentPath = useCallback((parentPath: string) => {
    setLastWorktreeParentPath(parentPath);
    writeWorktreeParentPath(props.projectId, parentPath);
  }, [props.projectId]);
  const lastWorktreeBaseRef = useMemo(
    () => readWorktreeBaseRef(props.projectId),
    [editor, props.projectId, provisionTarget],
  );
  const rememberBaseRef = useCallback((baseRef: string) => {
    writeWorktreeBaseRef(props.projectId, baseRef);
  }, [props.projectId]);
  const [rememberedWorktreeFiles, setRememberedWorktreeFiles] = useState<readonly string[]>(
    () => readWorktreeFiles(props.projectId),
  );
  useEffect(() => {
    setRememberedWorktreeFiles(readWorktreeFiles(props.projectId));
  }, [props.projectId]);
  const openWorktreeFile = useCallback(async (task: Task, relativePath: string | null) => {
    if (!props.openTaskWorktreeFile) return;
    const opened = await props.openTaskWorktreeFile(task.project_id, task.id, relativePath);
    if (opened) setRememberedWorktreeFiles(rememberWorktreeFile(props.projectId, opened));
  }, [props.openTaskWorktreeFile, props.projectId]);
  const [repairTarget, setRepairTarget] = useState<Task>();
  /// Launches the create flow requested for a Task whose worktree is still
  /// provisioning. Client-local intent only — nothing here is durable, and a
  /// Task that lands anywhere other than launch-ready silently drops its entry
  /// so the row's ordinary failure surface stays the single authority.
  const [pendingLaunches, setPendingLaunches] = useState<ReadonlyMap<string, readonly TaskStartSelection[]>>(new Map());
  const firedLaunchesRef = useRef(new Set<string>());
  const taskMenuRef = useRef<HTMLDivElement>(null);
  const gitHostByTask = useMemo(
    () => new Map(props.gitHostProjections.map((projection) => [projection.task_id, projection])),
    [props.gitHostProjections],
  );
  const branchCommitsByTask = useMemo(
    () => new Map(props.branchCommitSummaries.map((summary) => [summary.task_id, summary])),
    [props.branchCommitSummaries],
  );
  const attachedToAnyTask = useMemo(
    () => taskAttachedSessionIds(props.tasks, props.sessionsById),
    [props.tasks, props.sessionsById],
  );
  const allOpenTasks = openTasksByActivity(
    props.tasks.filter(taskShownOnBoard),
    props.sessionsById,
    props.statusesById,
    props.reviewReadySessionIds,
    favoriteTaskIds,
    parkedTaskIds,
  );
  const activeSearchVisible = allOpenTasks.length >= ACTIVE_SEARCH_THRESHOLD;
  const openTasks = activeSearchVisible ? filterTasks(allOpenTasks, activeQuery) : allOpenTasks;
  /// A reveal targets one card, so a filter that hides it gives way.
  const revealTaskId = props.revealRequest?.taskId;
  const revealHiddenByFilter = revealTaskId !== undefined
    && activeQuery !== ""
    && allOpenTasks.some((task) => task.id === revealTaskId)
    && !openTasks.some((task) => task.id === revealTaskId);
  useEffect(() => {
    if (revealHiddenByFilter) setActiveQuery("");
  }, [revealHiddenByFilter]);
  const menuTask = menu ? props.tasks.find((task) => task.id === menu.taskId) : undefined;
  const currentCloseTarget = closeTarget
    ? props.tasks.find((task) => task.id === closeTarget.id) ?? closeTarget
    : undefined;
  const overlayVisible = Boolean(
    menu || editor || currentCloseTarget || bindTarget || provisionTarget ||
    repairTarget,
  );
  const renderTask = (task: Task, focused = false) => (
    <TaskGroup
      key={`${props.projectId ?? "unknown"}:${task.id}`}
      projectId={props.projectId}
      task={task}
      favorite={favoriteTaskIds.has(task.id)}
      toggleFavorite={task.status === "open" ? toggleTaskFavorite : undefined}
      parked={task.status === "open" && parkedTaskIds.has(task.id)}
      togglePark={task.status === "open" ? toggleTaskPark : undefined}
      renaming={renamingTaskTab?.taskId === task.id ? renamingTaskTab : undefined}
      changeRename={changeTaskRename}
      cancelRename={cancelTaskRename}
      commitRename={commitTaskTabRename}
      updateDeveloperNotes={props.updateTaskDeveloperNotes}
      disabled={props.disabled ?? false}
      gitHostProjection={gitHostByTask.get(task.id)}
      branchCommitSummary={branchCommitsByTask.get(task.id)}
      runConfigurations={props.runConfigurations}
      workflowConfigurations={props.workflowConfigurations}
      workflowExecutions={props.workflowExecutions}
      agentProfiles={props.agentProfiles}
      runRuntimes={props.runRuntimes}
      runStateRevision={props.runStateRevision}
      openExternal={props.openExternal}
      sessionsById={props.sessionsById}
      attachedToAnyTask={attachedToAnyTask}
      agentGroups={props.agentGroups}
      detachedRelationshipSessionIds={props.detachedRelationshipSessionIds}
      detachRelationship={props.detachRelationship}
      renameAgentGroup={props.renameAgentGroup}
      ungroupAgentGroup={props.ungroupAgentGroup}
      statusesById={props.statusesById}
      reviewReadySessionIds={props.reviewReadySessionIds}
      selectedSessionId={props.selectedSessionId}
      visibleSessionIds={props.visibleSessionIds}
      menuSessionId={props.menuSessionId}
      selectSession={props.selectSession}
      openSessionMenu={props.openSessionMenu}
      dismissSession={props.dismissSession}
      resumeSession={props.resumeSession}
      openMenu={openMenu}
      createWorktree={setProvisionTarget}
      inspectRepair={setRepairTarget}
      agentCapabilities={props.agentCapabilities}
      launchTerminal={props.launchTaskTerminal}
      launchAgent={props.launchTaskAgent}
      launchWorkflow={props.launchTaskWorkflow}
      openWorkflowEditor={props.openWorkflowEditor}
      cancelWorkflowExecution={props.cancelWorkflowExecution}
      runImprovement={props.runImprovement}
      setupRunImprovement={props.setupRunImprovement}
      saveRunConfiguration={props.saveRunConfiguration}
      deleteRunConfiguration={props.deleteRunConfiguration}
      launchTaskRun={props.launchTaskRun}
      overlayContainer={props.overlayContainer}
      overlayVisibilityChanged={props.overlayVisibilityChanged}
      openChanges={props.openTaskChanges}
      openDetail={props.openTaskDetail}
      refresh={task.status === "open" ? props.refreshTask : undefined}
      taskHovered={props.taskHovered}
      taskClicked={props.taskClicked}
      hoveredElsewhere={props.hoveredElsewhereTaskId === task.id}
      revealNonce={props.revealRequest?.taskId === task.id ? props.revealRequest.nonce : undefined}
      revealHandled={props.revealHandled}
      detailOpen={props.detailTaskId === task.id}
      deleting={props.deletingTaskIds.has(task.id)}
      provisioning={props.provisioningTaskIds?.has(task.id) ?? false}
      agentStart={props.agentStarts?.get(task.id)}
      retryAgentStart={props.retryAgentStart}
      dismissAgentStart={props.dismissAgentStart}
      nowEpochMs={nowEpochMs}
      focused={focused}
    />
  );

  useEffect(() => {
    setActiveQuery("");
    setFavoriteTaskIds(readFavoriteTaskIds(props.projectId));
    setParkedTaskIds(readParkedTaskIds(props.projectId));
    setRenamingTaskTab(undefined);
    setEditor(undefined);
    setMenu(undefined);
    setCloseTarget(undefined);
    setBindTarget(undefined);
    setProvisionTarget(undefined);
    setRepairTarget(undefined);
    setPendingLaunches(new Map());
  }, [props.projectId]);
  useEffect(() => {
    if (pendingLaunches.size === 0) return;
    const settled: string[] = [];
    for (const [taskId, starts] of pendingLaunches) {
      const task = props.tasks.find((candidate) => candidate.id === taskId);
      const stage = task ? taskStage(task, props.deletingTaskIds.has(taskId), props.provisioningTaskIds?.has(taskId)) : undefined;
      /// Still on its way to ready — or not yet visible in this projection —
      /// keep waiting for the next one. Entries clear on Project switch.
      if (!stage || stage.id === "provisioning" || stage.id === "planning" || stage.id === "branchOnly" || stage.id === "observing") continue;
      if (stage?.id === "ready" && !firedLaunchesRef.current.has(taskId)) {
        firedLaunchesRef.current.add(taskId);
        void (async () => {
          for (const start of starts) {
            if (start === "terminal") await props.launchTaskTerminal(taskId);
            else if (start.kind === "workflow") await props.launchTaskWorkflow(taskId, start.workflowId, start.goal);
            else await props.launchTaskAgent(
              taskId,
              start.agentId,
              start.model,
              start.permission,
              start.reasoning,
              start.kickoffMessage ?? undefined,
            );
          }
        })();
      }
      settled.push(taskId);
    }
    if (settled.length === 0) return;
    setPendingLaunches((current) => {
      const next = new Map(current);
      for (const taskId of settled) next.delete(taskId);
      return next;
    });
  }, [pendingLaunches, props.tasks, props.deletingTaskIds, props.launchTaskTerminal, props.launchTaskAgent, props.launchTaskWorkflow]);
  useEffect(() => {
    if (!props.provisionRequestedTaskId) return;
    const task = props.tasks.find((candidate) => candidate.id === props.provisionRequestedTaskId);
    if (!task) return;
    if (!task.worktree) setProvisionTarget(task);
    props.provisionRequestHandled?.();
  }, [props.provisionRequestHandled, props.provisionRequestedTaskId, props.tasks]);
  useEffect(() => {
    if (!props.createRequested) return;
    setEditor({ mode: "create" });
    props.createRequestHandled?.();
  }, [props.createRequestHandled, props.createRequested]);
  useEffect(() => { if (menu && !menuTask) setMenu(undefined); }, [menu, menuTask]);
  useLayoutEffect(() => {
    if (!menu || !menuTask) return;
    const rect = taskMenuRef.current?.getBoundingClientRect();
    if (!rect) return;
    setTaskMenuPosition({
      left: Math.max(8, Math.min(menu.x, window.innerWidth - rect.width - 8)),
      top: Math.max(8, Math.min(menu.y, window.innerHeight - rect.height - 8)),
    });
  }, [menu, menuTask]);
  useOverlayLease(overlayVisible, props.overlayVisibilityChanged);
  useEffect(() => {
    if (!menu) return;
    requestAnimationFrame(() => taskMenuRef.current?.querySelector<HTMLButtonElement>('button[role="menuitem"]:not(:disabled)')?.focus());
  }, [menu]);

  const openMenu = useCallback((task: Task, x: number, y: number, invoker: HTMLElement) =>
    setMenu({ taskId: task.id, x, y, invoker }), []);
  const setEditTask = useCallback((task: Task) => setEditor({ mode: "edit", task }), []);
  const queueLaunches = useCallback((taskId: string, starts: readonly TaskStartSelection[]) => {
    if (starts.length === 0) return;
    setPendingLaunches((current) => new Map(current).set(taskId, starts));
  }, []);
  const closeMenu = () => {
    const invoker = menu?.invoker;
    setMenu(undefined);
    if (invoker) requestAnimationFrame(() => invoker.focus());
  };
  const perform = (action: () => unknown | Promise<unknown>) => {
    closeMenu();
    void action();
  };
  const toggleTaskFavorite = useCallback((taskId: string) => {
    setFavoriteTaskIds((current) => {
      const next = new Set(current);
      if (next.has(taskId)) next.delete(taskId);
      else next.add(taskId);
      writeFavoriteTaskIds(props.projectId, next);
      return next;
    });
  }, [props.projectId]);
  const toggleTaskPark = useCallback((taskId: string) => {
    setParkedTaskIds((current) => {
      const next = new Set(current);
      if (next.has(taskId)) next.delete(taskId);
      else next.add(taskId);
      writeParkedTaskIds(props.projectId, next);
      return next;
    });
  }, [props.projectId]);
  const beginTaskRename = useCallback((task: Task) => setRenamingTaskTab({ taskId: task.id, title: task.title, busy: false, error: undefined }), []);
  const changeTaskRename = useCallback((taskId: string, title: string) =>
    setRenamingTaskTab((current) => current?.taskId === taskId ? { ...current, title, error: undefined } : current), []);
  const cancelTaskRename = useCallback(() => setRenamingTaskTab(undefined), []);
  const commitTaskTabRename = async (task: Task) => {
    if (!renamingTaskTab || renamingTaskTab.taskId !== task.id || renamingTaskTab.busy) return;
    const title = renamingTaskTab.title.trim();
    if (!title || title === task.title) {
      setRenamingTaskTab(undefined);
      return;
    }
    setRenamingTaskTab((current) => current?.taskId === task.id ? { ...current, busy: true, error: undefined } : current);
    const failure = await props.updateTask(task.id, title, task.brief);
    if (failure) {
      setRenamingTaskTab((current) => current?.taskId === task.id ? { ...current, busy: false, error: failure } : current);
    } else {
      setRenamingTaskTab(undefined);
    }
  };

  return (
    <section className="rail-section task-section" aria-label="Project Tasks">
      <div className="task-board-head">
        <h3 className="task-board-title">
          Active
          {allOpenTasks.length > 0 ? <span className="task-board-count" aria-label={`${allOpenTasks.length} active ${allOpenTasks.length === 1 ? "Task" : "Tasks"}`}>{allOpenTasks.length}</span> : null}
        </h3>
        <button type="button" className="task-board-create" aria-label="Create Task" title="Create Task" disabled={props.disabled} onClick={() => setEditor({ mode: "create" })}><Icon name="add" /></button>
      </div>
      {activeSearchVisible ? (
        <input
          type="search"
          className="task-archive-search task-board-search"
          placeholder="Filter by key, title, or branch"
          aria-label="Filter active Tasks"
          value={activeQuery}
          onChange={(event) => setActiveQuery(event.target.value)}
          onKeyDown={(event) => { if (event.key === "Escape" && activeQuery) { event.preventDefault(); setActiveQuery(""); } }}
        />
      ) : null}
      {/* Every active Task is on the board at once: with a handful open there is
          nothing to select between, so each one renders as its own full card. */}
      <div className="task-list task-board" role="list" aria-label="Active Tasks">
        {openTasks.map((task) => renderTask(task, true))}
        {/* A first-ever visitor gets the one-sentence model and the primary
            action; anyone with existing closed or archived Tasks already
            knows it and gets the quiet line back. */}
        {openTasks.length === 0 && allOpenTasks.length > 0 ? <p className="rail-empty">No active Tasks match.</p> : null}
        {allOpenTasks.length === 0 ? (
          props.tasks.length === 0 && props.archivedTaskCount === 0 ? (
            <div className="task-empty">
              <p className="task-empty-copy">A Task is one piece of work with its own Git checkout — a worktree. Terminals and agents you start inside it stay grouped under it.</p>
              <button type="button" className="task-empty-create" disabled={props.disabled} onClick={() => setEditor({ mode: "create" })}><Icon name="add" />Create your first Task</button>
              <p className="task-empty-hint">Just exploring? The buttons above open a Terminal, Claude, or Codex in the Project folder without a Task.</p>
            </div>
          ) : <p className="rail-empty">No active Tasks. Create one to start.</p>
        ) : null}
      </div>
      <OverlayPortal container={props.overlayContainer}>
      {menu && menuTask && !props.deletingTaskIds.has(menuTask.id) ? (
        <div className="context-menu-layer" onKeyDown={(event) => { if (event.key === "Escape") closeMenu(); }}>
          <button className="context-menu-backdrop" aria-label="Close Task menu" onClick={closeMenu} />
          <div ref={taskMenuRef} className="context-menu task-context-menu" role="menu" aria-label={`${menuTask.title} actions`} style={taskMenuPosition}>
            <header><strong>{menuTask.title}</strong><span>{menuTask.worktree ? menuTask.worktree.path : "No worktree yet"}</span></header>
            <MenuButton icon="focus" label="Open details" detail="Pipeline, changes, and Sessions" action={() => perform(() => props.openTaskDetail(menuTask.id))} />
            <MenuButton icon="edit" label="Edit Task" detail="Title and brief" action={() => perform(() => setEditTask(menuTask))} />
            {menuTask.status === "open" ? <MenuButton icon="edit" label="Rename" detail="Inline · Enter to save" action={() => {
              // The input owns focus; restoring the menu invoker would blur and save it immediately.
              setMenu(undefined);
              beginTaskRename(menuTask);
            }} /> : null}
            {menuTask.worktree && props.revealTaskWorktree ? <MenuButton icon="folder" label="Open worktree folder" detail="In the system file manager" action={() => perform(() => props.revealTaskWorktree?.(menuTask.project_id, menuTask.id))} /> : null}
            {menuTask.worktree && props.openTaskWorktreeFile ? <>
              {rememberedWorktreeFiles.map((file) => (
                <MenuButton key={file} icon="fileText" label={`Open ${worktreeFileName(file)}`} detail={file} action={() => perform(() => openWorktreeFile(menuTask, file))} />
              ))}
              <MenuButton icon="fileText" label="Open file…" detail="Pick a file from the worktree" action={() => perform(() => openWorktreeFile(menuTask, null))} />
            </> : null}
            {!menuTask.branch ? <MenuButton icon="branch" label="Use existing branch" detail="Link a local branch to this Task" action={() => perform(() => setBindTarget(menuTask))} /> : null}
            {!menuTask.worktree ? <MenuButton icon="terminal" label="Create worktree" detail={menuTask.worktree_provisioning?.status === "failed" ? "Retry with reviewed values" : "A separate checkout for this Task"} action={() => perform(() => setProvisionTarget(menuTask))} /> : null}
            {canDismissTaskWorktreeProvisioning(menuTask) ? <MenuButton icon="close" label="Dismiss failure" detail="Clear the failed attempt" action={() => perform(() => props.dismissTaskWorktreeProvisioning(menuTask.id, menuTask.worktree_provisioning!.operation_id))} /> : null}
            {menuTask.worktree_repair?.dismissible ? <MenuButton icon="close" label="Dismiss repair" detail="No Git mutation was invoked" action={() => perform(() => props.dismissTaskWorktreeRepair(menuTask.id, menuTask.worktree_repair!.operation_id))} /> : null}
            {menuTask.status === "open" ? (
              <MenuButton icon="archive" label="Close Task" detail={menuTask.worktree ? "Remove its worktree, then close" : "Close completed work"} action={() => perform(() => menuTask.worktree ? setCloseTarget(menuTask) : props.setTaskClosed(menuTask.id, true))} />
            ) : null}
            {menuTask.status !== "open" && menuTask.worktree ? (
              /// An archived Task's earlier removal stopped midway; closing it
              /// again resumes that removal. A closed one is reviewed first.
              <MenuButton icon="archive" label="Remove worktree" detail="Delete the worktree this closed Task left behind" action={() => perform(() => menuTask.archived_at_epoch_ms === null ? setCloseTarget(menuTask) : props.setTaskClosed(menuTask.id, true))} />
            ) : null}
            {menuTask.status !== "open" && menuTask.archived_at_epoch_ms === null ? (
              <MenuButton icon="reopen" label="Reopen Task" detail="Return it to open work" action={() => perform(() => props.setTaskClosed(menuTask.id, false))} />
            ) : null}
          </div>
        </div>
      ) : null}
      {editor ? <TaskEditor
        state={editor}
        close={() => setEditor(undefined)}
        createTask={props.createTask}
        updateTask={props.updateTask}
        createFlow={{
          projectId: props.projectId,
          repositoryPath: props.projectFolder ?? "",
          rememberedParentPath: lastWorktreeParentPath,
          rememberParentPath,
          rememberedBaseRef: lastWorktreeBaseRef,
          rememberBaseRef,
          listBranches: props.listProjectLocalBranches,
          ...(props.loadProjectTaskAutomation
            ? { loadProjectAutomation: props.loadProjectTaskAutomation }
            : {}),
          agentCapabilities: props.agentCapabilities,
          workflowConfigurations: props.workflowConfigurations,
          provisionWorktree: props.provisionTaskWorktree,
          queueLaunches,
        }}
      /> : null}
      {bindTarget ? <BindBranchDialog task={bindTarget} initialRepositoryPath={props.projectFolder ?? ""} close={() => setBindTarget(undefined)} bind={props.bindTaskBranch} /> : null}
      {provisionTarget ? <ProvisionWorktreeDialog task={provisionTarget} projectId={props.projectId} repositoryPath={props.projectFolder ?? ""} rememberedParentPath={lastWorktreeParentPath} rememberParentPath={rememberParentPath} rememberedBaseRef={lastWorktreeBaseRef} rememberBaseRef={rememberBaseRef} listBranches={props.listProjectLocalBranches} close={() => setProvisionTarget(undefined)} provision={props.provisionTaskWorktree} /> : null}
      {repairTarget ? <RepairWorktreeDialog task={repairTarget} close={() => setRepairTarget(undefined)} inspect={props.inspectTaskWorktreeRepair} repair={props.repairTaskWorktree} /> : null}
      {currentCloseTarget ? <DeleteTaskDialog
        task={currentCloseTarget}
        inspect={props.inspectTaskWorktreeCleanup}
        close={() => setCloseTarget(undefined)}
        closeAfterWorktreeRemoval
        remove={(review) => { void props.closeTaskAndWorktree(currentCloseTarget.id, review); }}
      /> : null}
      </OverlayPortal>
    </section>
  );
}

type TaskGroupProps = {
  projectId: string | undefined;
  task: Task;
  gitHostProjection: GitHostProjection | undefined;
  branchCommitSummary: BranchCommitSummary | undefined;
  runConfigurations: readonly RunConfiguration[];
  workflowConfigurations: readonly WorkflowConfiguration[];
  workflowExecutions: readonly WorkflowExecution[];
  agentProfiles: readonly AgentLibraryEntry[];
  runRuntimes: readonly RunRuntime[];
  runStateRevision: number;
  openExternal(url: string, runSessionId?: string): Promise<void>;
  sessionsById: ReadonlyMap<string, Session>;
  attachedToAnyTask: ReadonlySet<string>;
  agentGroups?: readonly AgentGroupLayout[] | undefined;
  detachedRelationshipSessionIds?: ReadonlySet<string> | undefined;
  detachRelationship?: ((sessionId: string) => void) | undefined;
  renameAgentGroup?: ((sessionId: string, name: string) => void) | undefined;
  ungroupAgentGroup?: ((sessionId: string) => void) | undefined;
  statusesById: ReadonlyMap<string, AgentStatus>;
  reviewReadySessionIds: ReadonlySet<string>;
  selectedSessionId: string | undefined;
  visibleSessionIds: ReadonlySet<string>;
  menuSessionId: string | undefined;
  selectSession(sessionId: string): void;
  openSessionMenu(sessionId: string, x: number, y: number, invoker: HTMLElement): void;
  dismissSession(sessionId: string): void;
  resumeSession(sessionId: string): void;
  openMenu(task: Task, x: number, y: number, invoker: HTMLElement): void;
  createWorktree(task: Task): void;
  inspectRepair(task: Task): void;
  agentCapabilities: readonly AgentCapabilityDto[];
  launchTerminal(taskId: string): Promise<string | undefined>;
  launchAgent(taskId: string, agentId: string): Promise<string | undefined>;
  launchWorkflow(taskId: string, workflowId: string, goal: string): Promise<string | undefined>;
  openWorkflowEditor(workflowId?: string, taskId?: string): void;
  cancelWorkflowExecution(executionId: string): Promise<string | undefined>;
  runImprovement: RunImprovement;
  setupRunImprovement(projectId: string, target: RunConfigurationImproverTarget): void;
  saveRunConfiguration(params: RunConfigurationCreateParams | RunConfigurationUpdateParams): Promise<RunConfigurationDto | string>;
  deleteRunConfiguration(configurationId: string): Promise<string | undefined>;
  launchTaskRun(taskId: string, configurationId: string, restart: boolean, forceSetup?: boolean): Promise<string | undefined>;
  overlayContainer: Element | undefined;
  overlayVisibilityChanged(visible: boolean): void;
  openChanges(taskId: string, source: ChangesOpenSource): void;
  openDetail(taskId: string): void;
  refresh: ((taskId: string) => Promise<void>) | undefined;
  taskHovered: ((taskId: string | undefined) => void) | undefined;
  taskClicked: ((taskId: string) => void) | undefined;
  hoveredElsewhere: boolean;
  revealNonce: number | undefined;
  revealHandled: ((nonce: number) => void) | undefined;
  detailOpen: boolean;
  deleting: boolean;
  provisioning: boolean;
  agentStart: TaskAgentStartView | undefined;
  retryAgentStart: ((taskId: string) => void) | undefined;
  dismissAgentStart: ((taskId: string) => void) | undefined;
  nowEpochMs: number;
  focused: boolean;
  favorite: boolean;
  toggleFavorite: ((taskId: string) => void) | undefined;
  /// A parked Task renders as its title line only, sunk below the active work.
  parked: boolean;
  togglePark: ((taskId: string) => void) | undefined;
  renaming: { title: string; busy: boolean; error: string | undefined } | undefined;
  changeRename(taskId: string, title: string): void;
  cancelRename(): void;
  commitRename(task: Task): Promise<void>;
  updateDeveloperNotes(taskId: string, expected: readonly TaskDeveloperNoteDto[], next: readonly TaskDeveloperNoteDto[]): Promise<string | undefined>;
  disabled: boolean;
};

/// Only value props are compared. The callbacks are re-created per render, and a
/// scoped Task patch must re-render exactly the one Task it changed — every
/// value listed here keeps its identity while its own Task is untouched. A
/// Playbook reveal and hover reach a card only through `revealNonce` and
/// `hoveredElsewhere`, so a card that skipped them would open its agent late,
/// on some unrelated later change, or not at all.
export function taskGroupPropsEqual(left: TaskGroupProps, right: TaskGroupProps): boolean {
  return left.task === right.task
    && left.gitHostProjection === right.gitHostProjection
    && left.branchCommitSummary === right.branchCommitSummary
    && left.runConfigurations === right.runConfigurations
    && left.workflowConfigurations === right.workflowConfigurations
    && left.workflowExecutions === right.workflowExecutions
    && left.runRuntimes === right.runRuntimes
    && left.runStateRevision === right.runStateRevision
    && left.sessionsById === right.sessionsById
    && left.agentGroups === right.agentGroups
    && left.renameAgentGroup === right.renameAgentGroup
    && left.ungroupAgentGroup === right.ungroupAgentGroup
    && left.statusesById === right.statusesById
    && left.reviewReadySessionIds === right.reviewReadySessionIds
    && left.selectedSessionId === right.selectedSessionId
    && left.visibleSessionIds === right.visibleSessionIds
    && left.menuSessionId === right.menuSessionId
    && left.deleting === right.deleting
    && left.agentStart === right.agentStart
    && left.nowEpochMs === right.nowEpochMs
    && left.agentCapabilities === right.agentCapabilities
    && left.setupRunImprovement === right.setupRunImprovement
    && left.focused === right.focused
    && left.detailOpen === right.detailOpen
    && left.favorite === right.favorite
    && left.parked === right.parked
    && left.renaming === right.renaming
    && left.disabled === right.disabled
    && left.revealNonce === right.revealNonce
    && left.hoveredElsewhere === right.hoveredElsewhere;
}

/// One Task rendered as the legacy worktree group: a quiet header line, then the
/// Sessions running inside its checkout and the launchers for that checkout.
const TaskGroup = memo(function TaskGroup(props: TaskGroupProps) {
  const { task, sessionsById } = props;
  const sidebarDnd = useOptionalSidebarSessionDnd();
  const relocationDropEnabled = taskRelocationDropEnabled(task, sessionsById, props.deleting, sidebarDnd?.draggedSession);
  const relocationDrop = useDroppable({
    id: `task:${task.id}`,
    data: { kind: "task", taskId: task.id },
    disabled: !relocationDropEnabled,
  });
  const [storedCollapsed, setStoredCollapsed] = useState(() => readTaskCollapsed(
    props.projectId,
    task.id,
    task.status === "closed",
  ));
  /// While an open Task has a live agent it discloses itself, so active work
  /// never hides behind a chevron preference recorded when the Task was quiet.
  /// A chevron click during that window wins, but only until the Task goes
  /// quiet: disclosure then returns to the stored preference and auto-open
  /// re-arms for the next agent.
  const [liveCollapsed, setLiveCollapsed] = useState<boolean>();
  const [refreshing, setRefreshing] = useState(false);
  const stage = taskStage(task, props.deleting, props.provisioning);
  const divergence = taskDivergence(task);
  const changeCount = taskChangeCount(task);
  /// `ready` is exactly "a healthy worktree with nothing in front of it", which
  /// is the same gate the launchers need. Deriving it from the stage keeps the
  /// two from drifting and drops a second `taskWorktreeInlineAction` call.
  const launchable = stage.id === "ready";
  const workflowExecution = props.workflowExecutions.find((execution) => execution.taskId === task.id && execution.projectId === task.project_id);
  const workflowExecutionVisible = workflowExecution !== undefined;
  const commitCount = props.branchCommitSummary?.freshness === "fresh"
    ? props.branchCommitSummary.count
    : null;
  const integration = taskIntegration(props.gitHostProjection, props.branchCommitSummary);
  const sessions = useMemo(
    () => taskSessions(task, sessionsById, props.attachedToAnyTask),
    [task, sessionsById, props.attachedToAnyTask],
  );
  const attention = useMemo(
    () => agentAttention(sessions, props.statusesById, props.reviewReadySessionIds),
    [sessions, props.statusesById, props.reviewReadySessionIds],
  );
  const liveAgents = sessions
    .filter((session) => session.kind === "Agent" && isLiveSession(session))
    .map((session) => ({
      session,
      state: sessionState(session, props.statusesById.get(session.id), props.reviewReadySessionIds.has(session.id)),
      priority: agentActivityPriority(session, props.statusesById.get(session.id), props.reviewReadySessionIds.has(session.id)),
    }))
    .sort((left, right) => left.priority - right.priority);
  /// The card's one click target: the loudest live agent, else any live
  /// Session, else nothing — and then the click falls through to the detail.
  const primarySession = liveAgents[0]?.session ?? sessions.find((session) => isLiveSession(session));
  const primaryLabel = primarySession
    ? primarySession.kind === "Agent" ? agentName(primarySession) : "Terminal"
    : undefined;
  /// Closed Tasks stay quiet by design, so only an open Task self-discloses.
  const hasLiveAgent = task.status === "open" && liveAgents.length > 0;
  useEffect(() => {
    if (!hasLiveAgent) setLiveCollapsed(undefined);
  }, [hasLiveAgent]);
  const parked = props.parked && !props.deleting;
  const collapsed = parked || (hasLiveAgent ? liveCollapsed ?? false : storedCollapsed);
  const toggleCollapsed = () => {
    /// A parked card has no folded preference of its own: the chevron is the
    /// way back to the full card.
    if (parked) {
      props.togglePark?.(task.id);
      return;
    }
    const next = !collapsed;
    if (hasLiveAgent) setLiveCollapsed(next);
    setStoredCollapsed(next);
    writeTaskCollapsed(props.projectId, task.id, next);
  };
  /// A card click is "take me to this Task's work": a parked or folded card
  /// grows back first, then a live Session takes focus, and only a Task with
  /// nothing running opens its detail page. Folding stays on the chevron.
  const focusCard = () => {
    props.taskClicked?.(task.id);
    if (collapsed) toggleCollapsed();
    if (primarySession) props.selectSession(primarySession.id);
  };
  const rowClick = () => {
    focusCard();
    if (!primarySession) props.openDetail(task.id);
  };
  /// A reveal is a card click followed by scrolling the card into view. With
  /// nothing live it lands on the Task's last stopped agent, whose terminal
  /// offers the resume, and a Task with no agent left opens its detail page,
  /// so a reveal always opens something.
  const revealCard = () => {
    focusCard();
    if (primarySession) return;
    const stoppedAgent = taskAgentToOpen(sessions);
    if (stoppedAgent) props.selectSession(stoppedAgent.id);
    else props.openDetail(task.id);
  };
  const cardRef = useRef<HTMLDivElement | null>(null);
  const setCardRef = useCallback((node: HTMLDivElement | null) => {
    cardRef.current = node;
    relocationDrop.setNodeRef(node);
  }, [relocationDrop.setNodeRef]);
  const revealRef = useRef(revealCard);
  revealRef.current = revealCard;
  const revealHandledRef = useRef(props.revealHandled);
  revealHandledRef.current = props.revealHandled;
  useEffect(() => {
    const nonce = props.revealNonce;
    if (nonce === undefined) return;
    revealRef.current();
    /// Reported after the scroll: dropping the request changes this effect's
    /// dependency, and its cleanup would cancel a still-pending frame.
    const frame = requestAnimationFrame(() => {
      cardRef.current?.scrollIntoView({ block: "nearest", behavior: "smooth" });
      revealHandledRef.current?.(nonce);
    });
    return () => cancelAnimationFrame(frame);
  }, [props.revealNonce]);
  /// The execution owns these exact Sessions, so its progress card is their
  /// only rail home. Unrelated Task Sessions keep the ordinary row anatomy.
  const workflowSessionIds = useMemo(() => new Set(workflowExecution
    ? [workflowExecution.coordinatorSessionId, ...workflowExecution.participants.map((participant) => participant.sessionId)]
    : []), [workflowExecution]);
  const standaloneSessions = useMemo(
    () => sessions.filter((session) => !workflowSessionIds.has(session.id)),
    [sessions, workflowSessionIds],
  );
  const sessionGroups = useMemo(
    () => taskSessionGroupsByActivity(standaloneSessions, props.statusesById, props.reviewReadySessionIds, props.nowEpochMs, props.agentGroups ?? [], props.detachedRelationshipSessionIds ?? new Set()),
    [standaloneSessions, props.agentGroups, props.detachedRelationshipSessionIds, props.statusesById, props.reviewReadySessionIds, props.nowEpochMs],
  );
  const agents = useMemo(
    () => props.agentCapabilities.filter((capability) => capability.available),
    [props.agentCapabilities],
  );
  const runtimeBySession = useMemo(
    () => runtimesBySessionId(props.runRuntimes),
    [props.runRuntimes],
  );
  const runCommandBySession = useMemo(
    () => runCommandsBySessionId(props.runRuntimes, props.runConfigurations),
    [props.runRuntimes, props.runConfigurations],
  );
  useEffect(() => {
    taskRowRenderCount += 1;
  });
  const openPullRequest = (pullRequest: GitHostProjection["matches"][number]) => props.openChanges(task.id, {
    kind: "pullRequest",
    pullRequest: pullRequestIdentity(pullRequest),
    freshnessGeneration: props.gitHostProjection?.freshness_generation ?? 0,
  });
  const firstPullRequest = props.gitHostProjection?.matches[0];
  const branchChanges = commitCount
    ? {
        label: `${commitCount} ${commitCount === 1 ? "commit" : "commits"}`,
        title: `Review the combined changes from ${commitCount} ${commitCount === 1 ? "commit" : "commits"} on this Task branch since its base.`,
        ariaLabel: `Review all branch changes in ${task.title}`,
        open: () => props.openChanges(task.id, { kind: "commits" } as const),
      }
    : firstPullRequest
      ? {
          label: `${props.gitHostProjection!.matches.length} pushed ${props.gitHostProjection!.matches.length === 1 ? "PR" : "PRs"}`,
          title: `The recorded Task branch is unavailable; review pushed changes through ${props.gitHostProjection!.matches.length} matching ${props.gitHostProjection!.matches.length === 1 ? "pull request" : "pull requests"}.`,
          ariaLabel: `Review pushed pull request changes in ${task.title}`,
          open: () => openPullRequest(firstPullRequest),
        }
      : undefined;
  /// The integration signal opens whichever pull request the projection already
  /// chose for its label, so the two cannot disagree.
  const openIntegration = integration?.action === "pullRequest" && integration.pullRequest
    ? () => openPullRequest(integration.pullRequest!)
    : integration?.action === "commits"
      ? () => props.openChanges(task.id, { kind: "commits" })
      : undefined;
  /// Every row keeps the same anatomy whether collapsed or expanded: one status
  /// dot, one single-line title, the live agent dots, one mono meta line, and at
  /// most one action. The chevron only folds the children away.
  ///
  /// The agent cue stands in for the agent rows the chevron folded away, so it
  /// exists only while they are hidden — expanded, the waiting agent's own row
  /// sits directly below and the cue would say the same thing twice. Structural
  /// next steps have no expanded counterpart and stay on every row.
  const action = props.deleting ? undefined : taskPrimaryAction(stage, collapsed ? attention : undefined);
  const issueKey = task.jira_url ? taskJiraIssueKey(task.jira_url) : undefined;
  const cardTitle = taskCardTitle(task.title, issueKey);
  const cardBrief = plainTaskBrief(task.brief);
  const cardStatus = props.deleting || task.status !== "open" ? undefined : taskCardStatus({
    stage,
    attention,
    integration,
    hasLocalChanges: Boolean(changeCount),
    hasOpenPullRequest: props.gitHostProjection?.matches.some((match) => match.state === "open" || match.state === "draft") ?? false,
    attentionShownElsewhere: action?.kind === "agent",
  });
  const [noteAddRequest, setNoteAddRequest] = useState(0);
  const workflowManageable = props.workflowConfigurations.length > 0;
  const taskLaunch = launchable || workflowExecutionVisible || workflowManageable ? (
      <TaskWorkflowLaunchers
        task={task}
        configurations={props.workflowConfigurations}
        executions={props.workflowExecutions}
        agentProfiles={props.agentProfiles}
        launchable={launchable}
        showLaunchers={launchable || workflowManageable}
        renderLaunchers={(workflowButton) => !launchable && !workflowButton ? null : <div className="task-launch" role="group" aria-label={launchable
          ? `Start a new Session in ${task.title}`
          : `Manage workflows for ${task.title}`}>
          {launchable ? <>
            <span className="task-launch-label" aria-hidden="true">Start</span>
            <button type="button" className="task-launch-icon" title="New Terminal" aria-label={`Open a terminal in ${task.title}`} onClick={() => void props.launchTerminal(task.id)}><Icon name="terminal" /></button>
            {agents.map((capability) => (
              <button
                key={capability.agent_id}
                type="button"
                className={`task-launch-icon agent-${capability.agent_id}`}
                title={`New ${capability.label} Session${capability.integration_level === "launchOnly" ? " (launch only)" : ""}`}
                aria-label={`Start ${capability.label} in ${task.title}`}
                onClick={() => void props.launchAgent(task.id, capability.agent_id)}
              ><Icon name={agentIconName(capability.agent_id)} /></button>
            ))}
          </> : null}
          {workflowButton}
          {launchable ? <TaskRunLaunchers
            projectId={task.project_id}
            task={task}
            configurations={props.runConfigurations}
            runtimes={props.runRuntimes}
            sessionsById={props.sessionsById}
            stateRevision={props.runStateRevision}
            launchable={launchable}
            overlayContainer={props.overlayContainer}
            overlayVisibilityChanged={props.overlayVisibilityChanged}
            improvement={props.runImprovement}
            setupImprovement={props.setupRunImprovement}
            save={props.saveRunConfiguration}
            remove={props.deleteRunConfiguration}
            launch={props.launchTaskRun}
          /> : null}
        </div>}
        overlayContainer={props.overlayContainer}
        overlayVisibilityChanged={props.overlayVisibilityChanged}
        edit={(configuration) => props.openWorkflowEditor(configuration?.id, task.id)}
        launch={props.launchWorkflow}
        cancel={props.cancelWorkflowExecution}
        openSession={props.selectSession}
        sessionPresentation={(sessionId) => {
          const session = props.sessionsById.get(sessionId);
          if (!session) return undefined;
          const state = sessionState(session, props.statusesById.get(sessionId), props.reviewReadySessionIds.has(sessionId));
          return {
            agentLabel: agentName(session),
            stateLabel: state.label ?? (state.id === "idle" ? "Idle" : state.id === "live" ? "Running" : "No status"),
            tone: state.tone,
          };
        }}
      />
  ) : null;
  return (
    <div
      ref={setCardRef}
      role="listitem"
      className={`task-group${props.focused ? " focused" : ""}${parked ? " parked" : ""}${props.hoveredElsewhere ? " hovered-elsewhere" : ""}${relocationDrop.isOver ? " session-drop-target" : ""}`}
      data-task-stage={stage.id}
      data-status-tone={cardStatus?.tone}
      data-disclosed={!collapsed && !props.deleting ? "true" : undefined}
      data-session-drop-target={task.status === "open" && task.archived_at_epoch_ms === null && !props.deleting ? task.id : undefined}
      onMouseEnter={props.taskHovered ? () => props.taskHovered?.(task.id) : undefined}
      onMouseLeave={props.taskHovered ? () => props.taskHovered?.(undefined) : undefined}
      /* The whole card is the click target — pointing at the title is never
         required. Clicks that land on a real control (or inside the Session
         list, whose rows have their own targets) keep their own meaning. */
      onClick={props.deleting ? undefined : (event) => {
        const target = event.target as HTMLElement;
        if (event.defaultPrevented || target.closest("button, input, a, summary, .task-children")) return;
        rowClick();
      }}
      /* A double click is "show me the Task itself": the detail page, from the
         card surface and the title row alike. Controls with their own meaning
         (hover actions, launchers, Session rows) stay out of it. */
      onDoubleClick={props.deleting ? undefined : (event) => {
        const target = event.target as HTMLElement;
        const control = target.closest("button, input, a, summary");
        if (control && !control.classList.contains("task-item")) return;
        if (target.closest(".task-children, [data-issue-link]")) return;
        props.openDetail(task.id);
      }}
    >
      {props.focused && !props.deleting ? (
        <span className="task-open-hint" aria-hidden="true">{primaryLabel ? `Open ${primaryLabel}` : "Open details"}</span>
      ) : null}
      <div className={`task-row${props.deleting ? " deleting" : ""}`}>
        <button
          type="button"
          className="task-toggle"
          aria-expanded={!collapsed}
          disabled={props.deleting}
          aria-label={`${parked ? "Unpark" : collapsed ? "Expand" : "Collapse"} ${task.title}`}
          onClick={toggleCollapsed}
        ><Icon name="chevronDown" /></button>
        {/* Clicking the row opens the Task on the stage, where the pipeline and
            the rest of its detail live, and discloses the row's own Sessions in
            place at the same time; with the detail already showing, the click
            toggles that disclosure instead. Editing stays in the actions menu
            so a first click can never open a modal. */}
        {/* Inline rename takes the title button's own grid cell so the card keeps
            its shape; Enter saves, Escape cancels, blur saves. */}
        {props.renaming ? <input
          autoFocus
          className="task-rename"
          data-task-rename-id={task.id}
          value={props.renaming.title}
          maxLength={160}
          disabled={props.renaming.busy}
          aria-label={`Rename ${task.title}`}
          aria-invalid={Boolean(props.renaming.error)}
          title={props.renaming.error ?? "Enter to save · Escape to cancel"}
          onFocus={(event) => event.currentTarget.select()}
          onChange={(event) => props.changeRename(task.id, event.target.value)}
          onClick={(event) => event.stopPropagation()}
          onBlur={() => { void props.commitRename(task); }}
          onKeyDown={(event) => {
            event.stopPropagation();
            if (event.key === "Enter") event.currentTarget.blur();
            if (event.key === "Escape") {
              event.preventDefault();
              props.cancelRename();
            }
          }}
        /> :         <button
          type="button"
          className={`task-item ${task.status}${props.detailOpen ? " showing-detail" : ""}`}
          disabled={props.deleting}
          data-task-id={task.id}
          aria-current={props.detailOpen ? "true" : undefined}
          aria-label={`Open ${primaryLabel ? `${primaryLabel} in ` : ""}${taskRowAccessibleName({ task, stage, attention, divergence, changeCount, integration, commitCount })}`}
          title={task.brief ? `${task.title} — ${task.brief}` : task.title}
          onClick={(event) => {
            /// The key sits inside the title button, so it is routed here
            /// rather than nested as a second button.
            if (task.jira_url && (event.target as HTMLElement).closest("[data-issue-link]")) {
              void props.openExternal(task.jira_url);
              return;
            }
            rowClick();
          }}
          onContextMenu={(event) => { event.preventDefault(); props.openMenu(task, event.clientX, event.clientY, event.currentTarget); }}
          onKeyDown={(event) => {
            if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) {
              event.preventDefault();
              const rect = event.currentTarget.getBoundingClientRect();
              props.openMenu(task, rect.left + 14, rect.top + 14, event.currentTarget);
            }
          }}
        >
          <span className="task-headline">
            <i className={`task-dot ${taskRowTone(stage, attention)}`} aria-hidden="true" />
            {props.focused ? <span className="task-focus-copy">
              {cardTitle.key || cardTitle.scope || cardStatus ? <span className="task-card-ids">
                {cardTitle.key ? <span className={`task-card-key${task.jira_url ? " linked" : ""}`} {...(task.jira_url ? { "data-issue-link": "", title: `Open ${cardTitle.key} in browser` } : {})}>{cardTitle.key}</span> : null}
                {cardStatus ? <span className="task-card-status" data-tone={cardStatus.tone} title={cardStatus.title}>{cardStatus.label}</span> : null}
                {cardTitle.scope ? <span className="task-card-scope" title={cardTitle.scope}>{cardTitle.scope}</span> : null}
              </span> : null}
              <strong className="task-title">{cardTitle.title}</strong>
              {cardBrief && !collapsed ? <small className="task-focus-brief">{cardBrief}</small> : null}
            </span> : <strong className="task-title">{task.title}</strong>}
          </span>
        </button>}
        {/* One dot per live agent, loudest first, capped so the title keeps its
            width. Clicking a dot opens that agent's terminal without expanding
            the Task; the full Session rows stay behind the chevron. */}
        {liveAgents.length > 0 && !props.deleting && (!props.focused || parked) ? (
          <span className="task-agents" role="group" aria-label={`${liveAgents.length} live ${liveAgents.length === 1 ? "agent" : "agents"} in ${task.title}`}>
            {liveAgents.slice(0, 4).map(({ session, state }) => (
              <button
                key={session.id}
                type="button"
                className={`task-agent-dot${session.process.agent_id ? ` agent-${session.process.agent_id}` : ""}`}
                data-tone={state.tone}
                title={`${agentName(session)}: ${state.label ?? "Idle"}. Opens its terminal without expanding the Task.`}
                aria-label={`Open ${agentName(session)} terminal — ${state.label ?? "idle"}`}
                onClick={() => props.selectSession(session.id)}
              ><i aria-hidden="true" /></button>
            ))}
            {liveAgents.length > 4 ? <span className="task-agents-more" aria-hidden="true">+{liveAgents.length - 4}</span> : null}
          </span>
        ) : null}
        <div className={`row-actions${props.favorite ? " has-favorite" : ""}${parked ? " has-parked" : ""}`}>
          {props.refresh && !props.deleting ? <button
            type="button"
            className="row-action task-refresh"
            aria-label={`Refresh ${task.title}`}
            aria-busy={refreshing}
            title="Refresh changes, pull requests, and commits"
            disabled={refreshing}
            onClick={() => {
              setRefreshing(true);
              void props.refresh!(task.id).finally(() => setRefreshing(false));
            }}
          ><Icon name="restart" /></button> : null}
          {props.toggleFavorite && !props.deleting ? <button
            type="button"
            className="row-action task-favorite"
            aria-label={`${props.favorite ? "Unfavorite" : "Favorite"} ${task.title}`}
            aria-pressed={props.favorite}
            title={props.favorite ? "Remove from favorites" : "Favorite Task"}
            onClick={() => props.toggleFavorite!(task.id)}
          ><Icon name="star" /></button> : null}
          {props.togglePark && !props.deleting ? <button
            type="button"
            className="row-action task-park"
            aria-label={`${parked ? "Unpark" : "Park"} ${task.title}`}
            aria-pressed={parked}
            title={parked ? "Restore Task to the board" : "Park Task: shrink it and move it to the bottom"}
            onClick={() => props.togglePark!(task.id)}
          ><Icon name="minus" /></button> : null}
          {props.focused && task.status === "open" && !props.deleting && !parked ? <button
            type="button"
            className="row-action task-note-add"
            aria-label={`Add a developer note to ${task.title}`}
            title="Add developer note"
            onClick={() => setNoteAddRequest((current) => current + 1)}
          ><Icon name="edit" /></button> : null}
          <button
            type="button"
            className="row-action task-detail-open"
            aria-label={`Open details for ${task.title}`}
            title="Open Task details"
            disabled={props.deleting}
            onClick={() => props.openDetail(task.id)}
          ><Icon name="focus" /></button>
          <button
            type="button"
            className="row-action"
            aria-haspopup="menu"
            aria-label={`More actions for ${task.title}`}
            disabled={props.deleting}
            title="Task actions"
            onClick={(event) => {
              const rect = event.currentTarget.getBoundingClientRect();
              props.openMenu(task, rect.right, rect.bottom + 4, event.currentTarget);
            }}
          ><Icon name="more" /></button>
        </div>
      </div>
      {workflowExecution && !props.deleting && !parked ? <TaskWorkflowActivity
        execution={workflowExecution}
        sessionsById={props.sessionsById}
        statusesById={props.statusesById}
        reviewReadySessionIds={props.reviewReadySessionIds}
        openSession={props.selectSession}
      /> : null}
      {parked ? null : <TaskMetaLine
        task={task}
        stage={stage}
        divergence={divergence}
        changeCount={changeCount}
        branchChanges={branchChanges}
        integration={integration}
        openChanges={() => props.openChanges(task.id, { kind: "local" })}
        openIntegration={openIntegration}
        openIssue={() => { if (task.jira_url) void props.openExternal(task.jira_url); }}
        issueInHeadline={props.focused}
        compactBranch={props.focused}
      />}
      {action && !parked ? (
        action.kind === "nextStep" ? (
          <button
            type="button"
            className={`task-next-step ${action.nextStep.emphasis}`}
            aria-label={`${action.nextStep.label} for ${task.title}`}
            onClick={action.nextStep.kind === "repairWorktree" ? () => props.inspectRepair(task) : () => props.createWorktree(task)}
          >
            <Icon name={nextStepIcons[action.nextStep.kind]} />
            {action.nextStep.label}
          </button>
        ) : (
          <button
            type="button"
            className={`task-next-step ${action.attention.tone}`}
            title={`${action.attention.agent}: ${action.attention.label}. Opens its terminal without expanding the Task.`}
            aria-label={`Open ${action.attention.agent} terminal — ${action.attention.label}`}
            onClick={() => props.selectSession(action.attention.sessionId)}
          >
            <Icon name="play" />
            {action.attention.label} · open {action.attention.agent}
          </button>
        )
      ) : null}
      {props.focused && task.status === "open" && !props.deleting && !parked ? <TaskDeveloperNotes
        projectId={props.projectId}
        taskId={task.id}
        taskTitle={task.title}
        notes={task.developer_notes ?? []}
        addRequest={noteAddRequest}
        save={(expected, next) => props.updateDeveloperNotes(task.id, expected, next)}
      /> : null}
      {props.agentStart && !props.deleting ? <TaskAgentStartNotice
        taskId={task.id}
        start={props.agentStart}
        retry={props.retryAgentStart}
        dismiss={props.dismissAgentStart}
      /> : null}
      {collapsed || props.deleting ? null : (
        <div className="task-children">
          <GitHostPullRequests
            projection={props.gitHostProjection}
            openChanges={openPullRequest}
            openExternal={props.openExternal}
            compact
          />
          {workflowExecutionVisible ? taskLaunch : null}
          {sessionGroups.map((cluster) => (
            <Fragment key={cluster.key}>
              <AgentGroupFrame
                cluster={cluster}
                compact
                renameGroup={props.renameAgentGroup}
                ungroup={props.ungroupAgentGroup}
              >
                {cluster.groups.map(({ source, helpers }) => (
                  <Fragment key={source.id}>
                    <TaskSessionRow
                      session={source}
                      dropPlacement={sidebarDnd?.sessionDropTarget?.surface !== "group"
                        && sidebarDnd?.sessionDropTarget?.sessionId === source.id
                        ? sidebarDnd.sessionDropTarget.placement
                        : undefined}
                    >{({ dragAttributes, dragListeners }) => <>
                      <SessionRowButton
                        session={source}
                        agentStatus={props.statusesById.get(source.id)}
                        reviewReady={props.reviewReadySessionIds.has(source.id)}
                        runCommand={runCommandBySession.get(source.id)}
                        subtitle={relativeCwd(source.process.cwd, task.worktree?.path ?? "")}
                        agentGlyph={props.focused}
                        active={source.id === props.selectedSessionId}
                        visible={props.visibleSessionIds.has(source.id)}
                        menuOpen={source.id === props.menuSessionId}
                        {...(dragAttributes ? { dragAttributes, dragListeners } : {})}
                        select={() => props.selectSession(source.id)}
                        openMenu={(x, y, invoker) => props.openSessionMenu(source.id, x, y, invoker)}
                      />
                      <SessionRowClose session={source} dismiss={() => props.dismissSession(source.id)} resume={() => props.resumeSession(source.id)} />
                    </>}</TaskSessionRow>
                    {runtimeBySession.get(source.id) ? <RunSessionLine
                      session={source}
                      runtime={runtimeBySession.get(source.id)!}
                      restart={() => props.launchTaskRun(task.id, runtimeBySession.get(source.id)!.configurationId, true)}
                      stop={() => props.dismissSession(source.id)}
                      openExternal={props.openExternal}
                    /> : null}
                    {helpers.map(({ session: helper, source: helperSource, depth }) => (
                      <Fragment key={helper.id}>
                        <AskToHelperRow
                          source={helperSource}
                          helper={helper}
                          depth={depth}
                          relationshipLabel={sessionRelationshipLabel(helperSource, helper)}
                          agentStatus={props.statusesById.get(helper.id)}
                          reviewReady={props.reviewReadySessionIds.has(helper.id)}
                          subtitle={relativeCwd(helper.process.cwd, task.worktree?.path ?? "")}
                          active={helper.id === props.selectedSessionId}
                          visible={props.visibleSessionIds.has(helper.id)}
                          menuOpen={helper.id === props.menuSessionId}
                          compact
                          relocatable={isProjectRelocationDragCandidate(helper)}
                          select={() => props.selectSession(helper.id)}
                          openMenu={(x, y, invoker) => props.openSessionMenu(helper.id, x, y, invoker)}
                          dismiss={() => props.dismissSession(helper.id)}
                          resume={() => props.resumeSession(helper.id)}
                          {...(props.detachRelationship ? { detachRelationship: () => props.detachRelationship!(helper.id) } : {})}
                        />
                      </Fragment>
                    ))}
                  </Fragment>
                ))}
              </AgentGroupFrame>
            </Fragment>
          ))}
          {!workflowExecutionVisible ? taskLaunch : null}
        </div>
      )}
    </div>
  );
}, taskGroupPropsEqual);

/// A Jira Task's first Agent while it waits for the worktree, launches, or
/// failed. A failure stays here with Retry rather than vanishing as a message.
function TaskAgentStartNotice({ taskId, start, retry, dismiss }: {
  taskId: string;
  start: TaskAgentStartView;
  retry: ((taskId: string) => void) | undefined;
  dismiss: ((taskId: string) => void) | undefined;
}) {
  const agent = start.kind === "fork" ? "the forked agent" : "a fresh agent";
  if (start.phase !== "failed") {
    return <p className="task-agent-start" role="status" data-phase={start.phase}>
      {start.phase === "waiting" ? `Waiting for the worktree to start ${agent}…` : `Starting ${agent}…`}
    </p>;
  }
  return <div className="task-agent-start" role="alert" data-phase="failed">
    <p><strong>{start.kind === "fork" ? "The forked agent did not start." : "The fresh agent did not start."}</strong> {start.failure}</p>
    <div className="task-agent-start-actions">
      {retry ? <button type="button" className="secondary-button" onClick={() => retry(taskId)}>Retry</button> : null}
      {dismiss ? <button type="button" className="secondary-button quiet" onClick={() => dismiss(taskId)}>Dismiss</button> : null}
    </div>
  </div>;
}

function TaskSessionRow({ session, dropPlacement, children }: {
  session: Session;
  dropPlacement?: SessionDropPlacement | undefined;
  children(drag: {
    dragAttributes: DraggableAttributes | undefined;
    dragListeners: DraggableSyntheticListeners;
  }): ReactNode;
}) {
  const draggableAgent = session.kind === "Agent";
  const draggable = useDraggable({
    id: `task-session:${session.id}`,
    data: { kind: "session", sessionId: session.id },
    disabled: !draggableAgent,
  });
  const droppable = useDroppable({
    id: `task-session-target:${session.id}`,
    data: { kind: "session", sessionId: session.id },
    disabled: session.kind !== "Agent",
  });
  const setNodeRef = useCallback((node: HTMLDivElement | null) => {
    draggable.setNodeRef(node);
    droppable.setNodeRef(node);
  }, [draggable.setNodeRef, droppable.setNodeRef]);
  return (
    <div
      ref={setNodeRef}
      className={`session-row task-session${draggableAgent ? " with-drag-handle" : ""}${draggable.isDragging ? " dragging" : ""}${dropPlacement ? ` drop-${dropPlacement}` : ""}`}
      role="listitem"
      data-session-drop-target={session.kind === "Agent" ? session.id : undefined}
    >
      {draggableAgent ? <button
        className="session-drag-handle"
        type="button"
        aria-label={`Move ${session.name ?? session.process.agent_id ?? "Agent"}`}
        {...draggable.attributes}
        {...draggable.listeners}
        onClick={(event) => event.stopPropagation()}
      ><Icon name="grip" /></button> : null}
      {children({
        dragAttributes: draggableAgent ? draggable.attributes : undefined,
        dragListeners: draggableAgent ? draggable.listeners : undefined,
      })}
    </div>
  );
}

export type TaskMetaLineProps = {
  task: Task;
  stage: TaskStage;
  divergence: TaskDivergence | undefined;
  changeCount: number | undefined;
  branchChanges: {
    label: string;
    title: string;
    ariaLabel: string;
    open(): void;
  } | undefined;
  integration: TaskIntegration | undefined;
  openChanges(): void;
  /// Already bound to the exact pull request or commit list the integration
  /// label describes; `undefined` when the fact is not openable.
  openIntegration: (() => void) | undefined;
  openIssue(): void;
  /// The board card already leads with the issue key, so the meta line keeps
  /// only the link affordance instead of printing the key twice.
  issueInHeadline?: boolean | undefined;
  /// The board card shows the branch leaf; the detail page keeps the full name.
  compactBranch?: boolean | undefined;
};

const nextStepIcons: Record<TaskNextStepKind, "add" | "focus"> = {
  createWorktree: "add",
  retryWorktree: "add",
  repairWorktree: "focus",
};

/// One inline machine fact. Renders as a button when it opens something and as
/// plain text when it only states something, so the call sites below differ only
/// in their content rather than repeating the element once per tag.
function Signal({ tone, label, title, ariaLabel, onClick }: {
  tone: TaskSignalTone | "issue";
  label: string;
  title: string;
  ariaLabel?: string;
  onClick?: (() => void) | undefined;
}) {
  const className = `task-signal ${tone}`;
  return onClick
    ? <button type="button" className={className} title={title} aria-label={ariaLabel} onClick={onClick}>{label}</button>
    : <small className={className} title={title}>{label}</small>;
}

/// Everything TermLoop derived about a Task lives on this one mono line, on
/// every row, collapsed or not: an off-nominal stage flag first, then the branch
/// (the only token that shrinks), then the derived Git facts. A settled Task
/// reads as one short dim line; a blocked one carries a single accent in a
/// position the eye already knows.
///
/// A Task being deleted states its stage and nothing else: every other item
/// here is a fact about to disappear.
export function TaskMetaLine(props: TaskMetaLineProps) {
  const { task, stage, divergence, changeCount, branchChanges, integration } = props;
  const deleting = stage.id === "deleting";
  /// A closed Task keeps its identity but stops asking for anything: its
  /// signals would spend attention colour on work the user explicitly parked,
  /// and every one of them survives on the detail page.
  const quiet = stage.id === "closed";
  const separator = <span className="task-meta-sep" aria-hidden="true">·</span>;
  /// The Jira key is a click affordance, not identity — when the user already
  /// put the key in the title, printing it again is pure repetition.
  const jiraKey = task.jira_url ? taskJiraIssueKey(task.jira_url) : undefined;
  const showJira = Boolean(task.jira_url && jiraKey && (props.issueInHeadline || !task.title.includes(jiraKey)));
  /// A branch named after the issue (`feature/NUCLEUS-1`) compacts to the very
  /// key the card headline already leads with; the detail page keeps the branch.
  const branchRepeatsHeadline = Boolean(props.issueInHeadline && props.compactBranch && !divergence
    && jiraKey && task.branch && compactBranchName(task.branch.name) === jiraKey);
  /// Active Tasks keep the worktree path in the branch tooltip. Closed Tasks
  /// surface the binding as a badge because that lingering checkout blocks
  /// Project deletion and needs to remain obvious even while the row is folded.
  const worktreeSuffix = task.worktree ? ` · Worktree ${task.worktree.path}` : "";
  return (
    <div className="task-meta">
      {stage.flag ? (
        <em className={`task-meta-flag ${stage.tone}`} title={stage.summary}>
          {stage.tone === "busy" ? <span className="task-pulse" aria-hidden="true" /> : null}
          {stage.flag}
        </em>
      ) : null}
      {quiet && task.worktree ? (
        <>
          <small
            className="task-meta-worktree"
            title={`Worktree still attached: ${task.worktree.path}`}
            aria-label={`Worktree attached at ${task.worktree.path}`}
          >
            <Icon name="folder" />
            Worktree attached
          </small>
          {separator}
        </>
      ) : null}
      {/* A diverged checkout replaces the branch token instead of joining it:
          "on <checked-out>" is the operative fact, and the Task branch it
          displaced stays in that signal's tooltip. */}
      {deleting || branchRepeatsHeadline ? null : divergence && !quiet ? (
        <Signal tone="attention" label={divergence.text} title={divergence.title} />
      ) : (
        <small
          className={`task-meta-branch${task.branch ? "" : " none"}`}
          title={task.branch ? `Task branch ${task.branch.name}${worktreeSuffix}` : `No branch is bound to this Task${worktreeSuffix}`}
        >
          {task.branch ? props.compactBranch ? compactBranchName(task.branch.name) : task.branch.name : "No branch"}
        </small>
      )}
      {deleting || quiet ? null : (
        <>
          {changeCount ? (
            <>
              {separator}
              <Signal
                tone="review"
                label={taskChangeLabel(changeCount)}
                title={`${taskChangedFileLabel(changeCount)} uncommitted in this checkout.`}
                ariaLabel={`Review ${taskChangedFileLabel(changeCount)} in ${task.title}`}
                onClick={props.openChanges}
              />
            </>
          ) : null}
          {branchChanges ? (
            <>
              {separator}
              <Signal
                tone="review"
                label={branchChanges.label}
                title={branchChanges.title}
                ariaLabel={branchChanges.ariaLabel}
                onClick={branchChanges.open}
              />
            </>
          ) : null}
          {integration ? (
            <>
              {separator}
              <Signal
                tone={integrationTone(integration, Boolean(changeCount))}
                label={integration.label}
                title={integration.title}
                onClick={props.openIntegration}
              />
            </>
          ) : null}
          {showJira ? (
            <>
              {separator}
              <Signal
                tone="issue"
                label={props.issueInHeadline ? "Jira ↗" : jiraKey!}
                title={`Open ${task.jira_url} in browser`}
                ariaLabel={`Open Jira ${jiraKey} in browser`}
                onClick={props.openIssue}
              />
            </>
          ) : null}
        </>
      )}
    </div>
  );
}

/// Shared with the Task detail page so a pull request reads the same in the
/// rail and on the page it opens; both derive it from the same projection.
///
/// `compact` is the rail's form: one mono line per pull request — number,
/// target, state. The head branch is almost always the Task branch printed one
/// line above, and the PR title is almost always the Task title, so both live
/// in the tooltip instead of being repeated on screen. The detail page keeps
/// the full two-line form.
export function GitHostPullRequests({ projection, openChanges, openExternal, compact = false }: {
  projection: GitHostProjection | undefined;
  openChanges(pullRequest: GitHostProjection["matches"][number]): void;
  openExternal(url: string, runSessionId?: string): Promise<void>;
  compact?: boolean;
}) {
  /// Owns its own emptiness so the parent never has to predict it: a projection
  /// with zero matches renders nothing rather than an empty list container.
  if (!projection || projection.matches.length === 0) return null;
  return (
    <div className="task-pr-list">
      {projection.matches.map((pullRequest) => (
        <div
          key={`${pullRequest.provider}|${pullRequest.host}|${pullRequest.repository_owner}|${pullRequest.repository_project ?? ""}|${pullRequest.repository_name}#${pullRequest.number}`}
          className="task-pr-actions"
        >
          <button
            type="button"
            className={`task-pr${compact ? " compact" : ""} task-signal ${projection.freshness}`}
            title={`${pullRequest.provider === "azureDevOps" ? "Azure DevOps" : "GitHub"} pull request #${pullRequest.number} · ${pullRequest.head_branch} → ${pullRequest.base_branch} · ${pullRequest.state} · ${pullRequest.title}`}
            onClick={() => openChanges(pullRequest)}
          >
            <span className="task-signal-label">#{pullRequest.number}</span>
            {compact ? (
              <span className="task-pr-base" aria-label={`targets ${pullRequest.base_branch}`}>→ {pullRequest.base_branch}</span>
            ) : (
              <span className="task-pr-copy">
                <span className="task-pr-branches" title={`${pullRequest.head_branch} → ${pullRequest.base_branch}`}>
                  <span className="task-pr-head">{pullRequest.head_branch}</span>
                  <span className="task-pr-base" aria-label={`targets ${pullRequest.base_branch}`}>→ {pullRequest.base_branch}</span>
                </span>
                <span className="task-pr-title" title={pullRequest.title}>{pullRequest.title}</span>
              </span>
            )}
            <span className="task-pr-state">{pullRequest.state}</span>
          </button>
          <button
            type="button"
            className="task-pr-external"
            aria-label={`Open pull request ${pullRequest.number} in browser`}
            title="Open in browser"
            onClick={() => void openExternal(pullRequest.url)}
          ><span aria-hidden="true">↗</span></button>
        </div>
      ))}
    </div>
  );
}

function relativeCwd(cwd: string, worktreePath: string): string {
  if (!worktreePath || cwd === worktreePath) return "";
  return cwd.startsWith(`${worktreePath}/`) ? cwd.slice(worktreePath.length + 1) : basename(cwd);
}

function worktreeFileName(relativePath: string): string {
  return relativePath.slice(relativePath.lastIndexOf("/") + 1);
}
