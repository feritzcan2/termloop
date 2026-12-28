import { useCallback, useEffect, useMemo, useRef, useState, type CSSProperties, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { useDraggable, useDroppable } from "@dnd-kit/core";
import type { AgentGroupLayout, AgentPinEdge, AgentPinsLayout } from "../../layout/model.js";
import type { AgentStatus, GitHostProjection, Session } from "../model.js";
import { pullRequestChip } from "../task-card-copy.js";
import { basename, isLiveSession, sessionIsPlaybookEvaluator, sessionLabel } from "../model.js";
import { agentActivityIsOlder, agentActivityPriority, agentGroupActivityPriority, agentLastKnownActivityAtEpochMs, sessionState } from "../session-presentation.js";
import { isAssistantSession } from "./AssistantRail.js";
import { Icon } from "./Icon.js";
import { SessionRowButton, SessionRowClose, sessionRelationshipLabel } from "./SessionRow.js";
import { taskChangeLabel } from "../task-presentation.js";
import { AgentGroupFrame, agentSessionClusterMembers, agentSessionClusters, type AgentSessionCluster } from "./AgentGroup.js";
import { useOptionalSidebarSessionDnd, type AgentRowPin } from "./SidebarSessionDnd.js";
import { AgentPinZone } from "./AgentPinZone.js";
import { activeAgentWorkflowAction, workflowAgentRuns, type ActiveAgentWorkflow, type WorkflowAgentGroup, type WorkflowAgentRun } from "./active-agent-workflows.js";
import { WorkflowAgentGroupFrame } from "./WorkflowAgentGroup.js";

export type ActiveAgentSections = {
  actionNeeded: readonly Session[];
  interrupted: readonly Session[];
  inProgress: readonly Session[];
  resting: readonly Session[];
  older: readonly Session[];
  /// Every Agent whose lifecycle is no longer running: a failed resume, an
  /// exited process, a stale terminal. They stay listed because this rail is
  /// the Project's whole Agent list, and a resume failure that appears nowhere
  /// here is a Session the user cannot retry, relocate, or dismiss from it.
  stopped: readonly Session[];
};

type ActiveAgentGroupSections = {
  /// Held at either end by the user, in the user's order, whatever their state.
  pinnedTop: readonly AgentSessionCluster[];
  pinnedBottom: readonly AgentSessionCluster[];
  actionNeeded: readonly AgentSessionCluster[];
  interrupted: readonly AgentSessionCluster[];
  inProgress: readonly AgentSessionCluster[];
  resting: readonly AgentSessionCluster[];
  older: readonly AgentSessionCluster[];
  stopped: readonly AgentSessionCluster[];
};

/// The Task an Agent works inside, named the way the Task board names it.
export type ActiveAgentTaskIdentity = {
  taskId: string;
  issueKey: string | undefined;
  issueUrl: string | undefined;
  title: string;
  /// At most the two newest pull requests, already ordered by the caller.
  pullRequests: readonly GitHostProjection["matches"][number][];
  /// Matches beyond `pullRequests`, shown only as a count.
  morePullRequests: number;
};

export type ActiveAgentWorktreeChanges = {
  taskId: string;
  taskTitle: string;
  changeCount: number;
};

function activeAgentPriority(
  session: Session,
  statusesById: ReadonlyMap<string, AgentStatus>,
  reviewReadySessionIds: ReadonlySet<string>,
): number {
  return agentActivityPriority(session, statusesById.get(session.id), reviewReadySessionIds.has(session.id));
}

/// Order inside the stopped bucket. A failed resume is still recoverable and
/// still holds a conversation, so it leads; a stale terminal only needs
/// reopening; an exited process is the quietest of the three.
function stoppedAgentOrder(session: Session): number {
  if (session.lifecycle_state === "resumeFailed") return 0;
  if (session.lifecycle_state === "stale") return 1;
  return 2;
}

/// This is a presentation-only projection across the selected Project. It does
/// not change Task ownership or manual Session order. State buckets move only
/// when an agent's state changes. Within each bucket, favorites lead and the
/// remaining Agents follow their last known activity. The bounded client-local
/// activity memory keeps that order when a restart resets live observations.
export function activeAgentSections(
  sessions: readonly Session[],
  statusesById: ReadonlyMap<string, AgentStatus>,
  reviewReadySessionIds: ReadonlySet<string>,
  favoriteSessionIds: ReadonlySet<string> = new Set(),
  nowEpochMs = Date.now(),
  rememberedActivityBySessionId: ReadonlyMap<string, number> = new Map(),
): ActiveAgentSections {
  const needsInput: Session[] = [];
  const needsReview: Session[] = [];
  const interrupted: Session[] = [];
  const inProgress: Session[] = [];
  const resting: Session[] = [];
  const older: Session[] = [];
  const stopped: Session[] = [];
  for (const session of sessions) {
    if (session.kind !== "Agent" || isAssistantSession(session)) continue;
    /// Lifecycle outranks the last observed status, exactly as `sessionState`
    /// reads it: an Agent that stopped is not described by whatever it last
    /// claimed to be doing, and it never re-enters an activity bucket.
    if (!isLiveSession(session)) {
      stopped.push(session);
      continue;
    }
    const state = sessionState(session, statusesById.get(session.id), reviewReadySessionIds.has(session.id));
    if (state.id === "awaitingInput") needsInput.push(session);
    else if (state.id === "review") needsReview.push(session);
    else if (state.id === "failed" || state.id === "interrupted") interrupted.push(session);
    else if (state.id === "working" || state.id === "compacting" || state.id === "resuming") inProgress.push(session);
    else if (agentActivityIsOlder(session, statusesById.get(session.id), nowEpochMs, rememberedActivityBySessionId.get(session.id))) older.push(session);
    else resting.push(session);
  }
  const favoriteOrder = (left: Session, right: Session) =>
    Number(favoriteSessionIds.has(right.id)) - Number(favoriteSessionIds.has(left.id));
  const activityOrder = (left: Session, right: Session) =>
    agentLastKnownActivityAtEpochMs(statusesById.get(right.id), rememberedActivityBySessionId.get(right.id))
      - agentLastKnownActivityAtEpochMs(statusesById.get(left.id), rememberedActivityBySessionId.get(left.id));
  const favoriteThenActivityOrder = (left: Session, right: Session) =>
    favoriteOrder(left, right) || activityOrder(left, right);
  const actionNeeded = [...needsInput, ...needsReview].sort((left, right) =>
    favoriteOrder(left, right)
      || activeAgentPriority(left, statusesById, reviewReadySessionIds)
        - activeAgentPriority(right, statusesById, reviewReadySessionIds)
      || activityOrder(left, right));
  interrupted.sort(favoriteThenActivityOrder);
  inProgress.sort(favoriteThenActivityOrder);
  resting.sort((left, right) => {
    const favoriteDifference = favoriteOrder(left, right);
    if (favoriteDifference !== 0) return favoriteDifference;
    return activityOrder(left, right);
  });
  older.sort((left, right) => {
    const favoriteDifference = favoriteOrder(left, right);
    if (favoriteDifference !== 0) return favoriteDifference;
    const priorityDifference = activeAgentPriority(left, statusesById, reviewReadySessionIds)
      - activeAgentPriority(right, statusesById, reviewReadySessionIds);
    if (priorityDifference !== 0) return priorityDifference;
    return activityOrder(left, right);
  });
  stopped.sort((left, right) => {
    const favoriteDifference = favoriteOrder(left, right);
    if (favoriteDifference !== 0) return favoriteDifference;
    const recoveryDifference = stoppedAgentOrder(left) - stoppedAgentOrder(right);
    if (recoveryDifference !== 0) return recoveryDifference;
    return activityOrder(left, right);
  });
  return { actionNeeded, interrupted, inProgress, resting, older, stopped };
}

/// One pinned member holds its whole cluster, so helpers stay with their source.
function clusterPin(cluster: AgentSessionCluster, pins: AgentPinsLayout | undefined): (AgentRowPin & { index: number }) | undefined {
  if (!pins) return undefined;
  const members = new Set(agentSessionClusterMembers(cluster).map((session) => session.id));
  for (const edge of ["top", "bottom"] as const satisfies readonly AgentPinEdge[]) {
    const index = pins[edge].findIndex((sessionId) => members.has(sessionId));
    if (index >= 0) return { edge, index, sessionId: pins[edge][index]! };
  }
  return undefined;
}

function activeAgentGroupSections(
  sessions: readonly Session[],
  statusesById: ReadonlyMap<string, AgentStatus>,
  reviewReadySessionIds: ReadonlySet<string>,
  favoriteSessionIds: ReadonlySet<string>,
  nowEpochMs: number,
  manualGroups: readonly AgentGroupLayout[] = [],
  detachedRelationshipSessionIds: ReadonlySet<string> = new Set(),
  rememberedActivityBySessionId: ReadonlyMap<string, number> = new Map(),
  pins?: AgentPinsLayout,
): ActiveAgentGroupSections {
  /// Every ordinary Project Agent, running or not. Clustering stays over the
  /// whole set so an Ask-To helper keeps its exact projected source even when
  /// one of the two has stopped.
  const projectAgents = sessions.filter(
    (session) => session.kind === "Agent" && !isAssistantSession(session),
  );
  const needsInput: AgentSessionCluster[] = [];
  const needsReview: AgentSessionCluster[] = [];
  const interrupted: AgentSessionCluster[] = [];
  const inProgress: AgentSessionCluster[] = [];
  const resting: AgentSessionCluster[] = [];
  const older: AgentSessionCluster[] = [];
  const stopped: AgentSessionCluster[] = [];

  const pinnedClusters: { cluster: AgentSessionCluster; edge: AgentPinEdge; index: number }[] = [];

  for (const group of agentSessionClusters(projectAgents, manualGroups, detachedRelationshipSessionIds)) {
    const pin = clusterPin(group, pins);
    if (pin) {
      pinnedClusters.push({ cluster: group, edge: pin.edge, index: pin.index });
      continue;
    }
    const members = agentSessionClusterMembers(group);
    /// A cluster is ranked by the members that can still be doing something.
    /// It is stopped only when none of them is live; a stopped member never
    /// quietens a group whose source is still working.
    const liveMembers = members.filter((session) => isLiveSession(session));
    if (liveMembers.length === 0) {
      stopped.push(group);
      continue;
    }
    const priority = agentGroupActivityPriority(liveMembers, statusesById, reviewReadySessionIds);
    if (priority === 0) needsInput.push(group);
    else if (priority === 1) needsReview.push(group);
    else if (priority === 2) interrupted.push(group);
    else if (priority === 3) inProgress.push(group);
    else if (priority >= 4 && liveMembers.every((session) => agentActivityIsOlder(session, statusesById.get(session.id), nowEpochMs, rememberedActivityBySessionId.get(session.id)))) older.push(group);
    else resting.push(group);
  }

  const pinnedAt = (edge: AgentPinEdge) => pinnedClusters
    .filter((pinned) => pinned.edge === edge)
    .sort((left, right) => left.index - right.index)
    .map(({ cluster }) => cluster);
  const pinned = { pinnedTop: pinnedAt("top"), pinnedBottom: pinnedAt("bottom") };

  const latestObservation = (group: AgentSessionCluster) => Math.max(
    ...agentSessionClusterMembers(group).map(
      (session) => agentLastKnownActivityAtEpochMs(statusesById.get(session.id), rememberedActivityBySessionId.get(session.id)),
    ),
  );
  const favoriteOrder = (left: AgentSessionCluster, right: AgentSessionCluster) => {
    const isFavorite = (group: AgentSessionCluster) =>
      agentSessionClusterMembers(group).some((session) => favoriteSessionIds.has(session.id));
    return Number(isFavorite(right)) - Number(isFavorite(left));
  };
  const activityOrder = (left: AgentSessionCluster, right: AgentSessionCluster) =>
    latestObservation(right) - latestObservation(left);
  const favoriteThenActivityOrder = (left: AgentSessionCluster, right: AgentSessionCluster) =>
    favoriteOrder(left, right) || activityOrder(left, right);
  const actionNeeded = [...needsInput, ...needsReview].sort((left, right) =>
    favoriteOrder(left, right)
      || agentGroupActivityPriority(agentSessionClusterMembers(left), statusesById, reviewReadySessionIds)
        - agentGroupActivityPriority(agentSessionClusterMembers(right), statusesById, reviewReadySessionIds)
      || activityOrder(left, right));
  interrupted.sort(favoriteThenActivityOrder);
  inProgress.sort(favoriteThenActivityOrder);
  resting.sort((left, right) => favoriteOrder(left, right) || latestObservation(right) - latestObservation(left));
  older.sort((left, right) => {
    const favoriteDifference = favoriteOrder(left, right);
    if (favoriteDifference !== 0) return favoriteDifference;
    const leftPriority = agentGroupActivityPriority(agentSessionClusterMembers(left), statusesById, reviewReadySessionIds);
    const rightPriority = agentGroupActivityPriority(agentSessionClusterMembers(right), statusesById, reviewReadySessionIds);
    return leftPriority - rightPriority || latestObservation(right) - latestObservation(left);
  });
  stopped.sort((left, right) => {
    const favoriteDifference = favoriteOrder(left, right);
    if (favoriteDifference !== 0) return favoriteDifference;
    const recoveryOrder = (group: AgentSessionCluster) => Math.min(
      ...agentSessionClusterMembers(group).map(stoppedAgentOrder),
    );
    return recoveryOrder(left) - recoveryOrder(right) || latestObservation(right) - latestObservation(left);
  });
  return { ...pinned, actionNeeded, interrupted, inProgress, resting, older, stopped };
}

/// Search matches the label, worktree folder and unfinished workflow context.
/// It never re-buckets, re-orders, or splits an Ask-To
/// group; a group stays whole when any member matches so helpers keep their
/// exact projected source.
export function activeAgentQueryMatches(session: Session, normalizedQuery: string, workflows: readonly ActiveAgentWorkflow[] = [], displayName?: string): boolean {
  return sessionLabel(session).toLowerCase().includes(normalizedQuery)
    || (displayName?.toLowerCase().includes(normalizedQuery) ?? false)
    || basename(session.process.cwd).toLowerCase().includes(normalizedQuery)
    || workflows.some((workflow) => workflow.context.toLowerCase().includes(normalizedQuery));
}

function filterActiveAgentGroupSections(sections: ActiveAgentGroupSections, query: string, workflows?: ReadonlyMap<string, readonly ActiveAgentWorkflow[]>, labels?: ReadonlyMap<string, string>): ActiveAgentGroupSections {
  const normalized = query.trim().toLowerCase();
  if (!normalized) return sections;
  const matching = (groups: readonly AgentSessionCluster[]) => groups.filter(
    (group) => agentSessionClusterMembers(group).some((session) => activeAgentQueryMatches(session, normalized, workflows?.get(session.id), labels?.get(session.id))),
  );
  return {
    pinnedTop: matching(sections.pinnedTop),
    pinnedBottom: matching(sections.pinnedBottom),
    actionNeeded: matching(sections.actionNeeded),
    interrupted: matching(sections.interrupted),
    inProgress: matching(sections.inProgress),
    resting: matching(sections.resting),
    older: matching(sections.older),
    stopped: matching(sections.stopped),
  };
}

/// Runs that are waiting on the user lead, then unfinished runs, then finished
/// ones kept for their outcome and whole-run close. Recency breaks ties.
function orderWorkflowRuns(
  runs: readonly WorkflowAgentRun[],
  statusesById: ReadonlyMap<string, AgentStatus>,
  reviewReadySessionIds: ReadonlySet<string>,
): { run: WorkflowAgentRun; attention: boolean }[] {
  return runs
    .map((run) => {
      const live = run.sessions.filter((session) => isLiveSession(session));
      return { run, attention: live.length > 0 && agentGroupActivityPriority(live, statusesById, reviewReadySessionIds) <= 2 };
    })
    .sort((left, right) => Number(right.attention) - Number(left.attention)
      || Number(left.run.workflow.status === "completed") - Number(right.run.workflow.status === "completed")
      || right.run.workflow.updatedAtEpochMs - left.run.workflow.updatedAtEpochMs);
}

function workflowRunMatches(run: WorkflowAgentRun, query: string, workflows?: ReadonlyMap<string, readonly ActiveAgentWorkflow[]>, labels?: ReadonlyMap<string, string>): boolean {
  const normalized = query.trim().toLowerCase();
  return !normalized
    || run.workflow.context.toLowerCase().includes(normalized)
    || (run.workflow.stepLabel?.toLowerCase().includes(normalized) ?? false)
    || run.sessions.some((session) => activeAgentQueryMatches(session, normalized, workflows?.get(session.id), labels?.get(session.id)));
}

/// Every row in shown order: pinned to top, workflow runs, state buckets,
/// pinned to bottom.
function flattenRail(runs: readonly { run: WorkflowAgentRun }[], sections: ActiveAgentGroupSections): Session[] {
  const members = (clusters: readonly AgentSessionCluster[]) => clusters.flatMap(agentSessionClusterMembers);
  return [
    ...members(sections.pinnedTop),
    ...runs.flatMap(({ run }) => run.sessions),
    ...members([...sections.actionNeeded, ...sections.interrupted, ...sections.inProgress, ...sections.resting, ...sections.older, ...sections.stopped]),
    ...members(sections.pinnedBottom),
  ];
}

export type ActiveAgentRailProps = {
  sessions: readonly Session[];
  projectFolder: string | undefined;
  selectedSession: Session | undefined;
  visibleSessionIds: ReadonlySet<string>;
  statusesById: ReadonlyMap<string, AgentStatus>;
  rememberedActivityBySessionId?: ReadonlyMap<string, number> | undefined;
  reviewReadySessionIds: ReadonlySet<string>;
  favoriteSessionIds: ReadonlySet<string>;
  taskAttachedSessionIds: ReadonlySet<string>;
  worktreeChangesBySessionId: ReadonlyMap<string, ActiveAgentWorktreeChanges>;
  /// A Task Agent's row is titled by its Task, not by the provider name every
  /// row would otherwise share. Helpers nest under that row and keep their name.
  taskIdentityBySessionId?: ReadonlyMap<string, ActiveAgentTaskIdentity> | undefined;
  /// Pointing at a Task Agent's row lets the Shell highlight its Task wherever
  /// else it is shown, such as the Steward's Playbook, as a Task card does.
  taskHovered?: ((taskId: string | undefined) => void) | undefined;
  workflowsBySessionId?: ReadonlyMap<string, readonly ActiveAgentWorkflow[]> | undefined;
  workflowAgentLabelsBySessionId?: ReadonlyMap<string, string> | undefined;
  workflowGroupsBySessionId?: ReadonlyMap<string, WorkflowAgentGroup> | undefined;
  closeWorkflow?: ((executionId: string) => void) | undefined;
  workflowActionsDisabled?: boolean | undefined;
  agentGroups?: readonly AgentGroupLayout[] | undefined;
  detachedRelationshipSessionIds?: ReadonlySet<string> | undefined;
  /// Absent where the surface offers no pinning.
  agentPins?: AgentPinsLayout | undefined;
  detachRelationship?: ((sessionId: string) => void) | undefined;
  renameAgentGroup?: ((sessionId: string, name: string) => void) | undefined;
  ungroupAgentGroup?: ((sessionId: string) => void) | undefined;
  menuSessionId: string | undefined;
  selectSession(sessionId: string): void;
  navigateSession(sessionId: string): void;
  openSessionMenu(sessionId: string, x: number, y: number, invoker: HTMLElement): void;
  dismissSession(sessionId: string): void;
  resumeSession(sessionId: string): void;
  archiveSession(sessionId: string): void;
  toggleFavoriteSession(sessionId: string): void;
  openTaskChanges(taskId: string): void;
  openExternal?: ((url: string) => void) | undefined;
  /// Core's exact Playbook evaluation fork and the agent it checks. The fork
  /// folds into its source's row instead of taking a row of its own.
  /** Running Playbook evaluation forks, one per independently checked Task. */
  playbookEvaluations?: readonly { sessionId: string; sourceSessionId: string }[] | undefined;
  /// Opens Quick Action, the same surface the Shift Shift chord reaches. Only
  /// the first-run empty state calls it; every other row here already exists.
  openQuickAction?: (() => void) | undefined;
  /// The search box is controlled from the Shell's tab bar: the rail has no
  /// title row left to carry its toggle, so the Shell owns whether search is
  /// open and the rail owns only the query typed into it.
  searchOpen: boolean;
  setSearchOpen(open: boolean): void;
  /// Changes when the user asks for search again while it is open.
  searchFocusRequest?: number;
  nowEpochMs?: number | undefined;
};

export function ActiveAgentRail(props: ActiveAgentRailProps) {
  // Search state is local to this rail so typing re-renders only the rail
  // subtree, never the Shell, transports, or terminal panes.
  const searchOpen = props.searchOpen;
  const [query, setQuery] = useState("");
  useEffect(() => {
    if (!props.searchOpen) setQuery("");
  }, [props.searchOpen]);
  const searchInputRef = useRef<HTMLInputElement>(null);
  useEffect(() => focusSearchField(searchInputRef.current), [props.searchFocusRequest]);
  const [clockNowEpochMs, setClockNowEpochMs] = useState(Date.now);
  useEffect(() => {
    if (props.nowEpochMs !== undefined) return;
    const handle = window.setInterval(() => setClockNowEpochMs(Date.now()), 60_000);
    return () => window.clearInterval(handle);
  }, [props.nowEpochMs]);
  const nowEpochMs = props.nowEpochMs ?? clockNowEpochMs;
  /// Workflow members live only in their run's entry, never also in a bucket.
  /// Only an evaluation whose source row exists folds into that row's badge.
  const foldedEvaluations = useMemo(() => (props.playbookEvaluations ?? []).filter((evaluation) =>
    props.sessions.some((session) => session.id === evaluation.sessionId)
    && props.sessions.some((session) => session.id === evaluation.sourceSessionId)), [props.playbookEvaluations, props.sessions]);
  /// Evaluators never take a row: the runtime evaluation list lags the Session
  /// list on both ends of an evaluation, so launch provenance hides them too.
  /// A running one stays reachable through its source row and the Steward panel.
  const rowSessions = useMemo(() => {
    const folded = new Set(foldedEvaluations.map((evaluation) => evaluation.sessionId));
    const hidden = (session: Session) => folded.has(session.id) || sessionIsPlaybookEvaluator(session);
    return props.sessions.some(hidden) ? props.sessions.filter((session) => !hidden(session)) : props.sessions;
  }, [foldedEvaluations, props.sessions]);
  const workflowRuns = useMemo(() => orderWorkflowRuns(
    workflowAgentRuns(rowSessions.filter((session) => session.kind === "Agent" && !isAssistantSession(session)), props.workflowGroupsBySessionId),
    props.statusesById, props.reviewReadySessionIds,
  ), [rowSessions, props.workflowGroupsBySessionId, props.statusesById, props.reviewReadySessionIds]);
  const bucketSessions = useMemo(() => {
    const members = new Set(workflowRuns.flatMap(({ run }) => run.sessions.map((session) => session.id)));
    return members.size ? rowSessions.filter((session) => !members.has(session.id)) : rowSessions;
  }, [rowSessions, workflowRuns]);
  const naturalSections = useMemo(
    () => activeAgentGroupSections(bucketSessions, props.statusesById, props.reviewReadySessionIds, props.favoriteSessionIds, nowEpochMs, props.agentGroups, props.detachedRelationshipSessionIds, props.rememberedActivityBySessionId, props.agentPins),
    [bucketSessions, nowEpochMs, props.agentGroups, props.agentPins, props.detachedRelationshipSessionIds, props.favoriteSessionIds, props.rememberedActivityBySessionId, props.reviewReadySessionIds, props.statusesById],
  );
  /// The selected row follows the current state immediately. Focus and the
  /// terminal stage remain stable; keeping a row under a stale section label
  /// would make the rail contradict the status it renders.
  const sections = naturalSections;
  /// A workflow member stays inside its run's entry, so it has no place to pin.
  const pinnableSessionIds = useMemo(
    () => new Set(props.agentPins ? bucketSessions.filter((session) => session.kind === "Agent").map((session) => session.id) : []),
    [bucketSessions, props.agentPins],
  );
  const allOrdered = useMemo(
    () => flattenRail(workflowRuns, sections),
    [sections, workflowRuns],
  );
  const visibleSections = useMemo(
    () => filterActiveAgentGroupSections(sections, query, props.workflowsBySessionId, props.workflowAgentLabelsBySessionId),
    [sections, query, props.workflowsBySessionId, props.workflowAgentLabelsBySessionId],
  );
  const filtering = visibleSections !== sections;
  const visibleWorkflowRuns = useMemo(
    () => (filtering ? workflowRuns.filter(({ run }) => workflowRunMatches(run, query, props.workflowsBySessionId, props.workflowAgentLabelsBySessionId)) : workflowRuns),
    [filtering, query, workflowRuns, props.workflowsBySessionId, props.workflowAgentLabelsBySessionId],
  );
  const ordered = useMemo(
    () => (filtering ? flattenRail(visibleWorkflowRuns, visibleSections) : allOrdered),
    [allOrdered, filtering, visibleSections, visibleWorkflowRuns],
  );
  const sessionsById = useMemo(
    () => new Map(props.sessions.map((session) => [session.id, session])),
    [props.sessions],
  );
  const closeSearch = () => {
    props.setSearchOpen(false);
    setQuery("");
  };
  /// The rows on screen, in the order the arrow keys walk them.
  const navigableSessions = (rail: HTMLElement) => {
    const visibleIds = new Set([...rail.querySelectorAll<HTMLElement>("[data-session-id]")]
      .filter((row) => !row.closest("[hidden]"))
      .map((row) => row.dataset.sessionId));
    return ordered.filter((session) => visibleIds.has(session.id));
  };
  /// From the search field, Enter opens the top match and ArrowDown steps
  /// onto it, as the rail's own arrows do, so the rest follow with the arrows.
  const searchKeyDown = (event: ReactKeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Escape") {
      event.stopPropagation();
      closeSearch();
      return;
    }
    if ((event.key !== "Enter" && event.key !== "ArrowDown") || event.nativeEvent.isComposing) return;
    const rail = event.currentTarget.closest<HTMLElement>(".active-agent-rail");
    const first = rail ? navigableSessions(rail)[0] : undefined;
    if (!first) return;
    event.preventDefault();
    if (event.key === "Enter") {
      props.selectSession(first.id);
      return;
    }
    props.navigateSession(first.id);
    requestAnimationFrame(() => rail?.querySelector<HTMLElement>(`[data-session-id="${first.id}"]`)?.focus());
  };
  const navigateAgents = (event: ReactKeyboardEvent<HTMLElement>) => {
    if ((event.target as HTMLElement).closest(".active-agent-search")) return;
    if (!(event.key === "ArrowDown" || event.key === "ArrowUp") || ordered.length === 0) return;
    event.preventDefault();
    const navigable = navigableSessions(event.currentTarget);
    if (!navigable.length) return;
    const selectedIndex = navigable.findIndex((session) => session.id === props.selectedSession?.id);
    const direction = event.key === "ArrowDown" ? 1 : -1;
    const nextIndex = selectedIndex < 0
      ? (direction > 0 ? 0 : navigable.length - 1)
      : (selectedIndex + direction + navigable.length) % navigable.length;
    const next = navigable[nextIndex];
    if (!next) return;
    props.navigateSession(next.id);
    requestAnimationFrame(() => document.querySelector<HTMLElement>(`[data-session-id="${next.id}"]`)?.focus());
  };

  return (
    <nav className="active-agent-rail" aria-label="All active agents" onKeyDown={navigateAgents}>
      {searchOpen ? (
        <div className="active-agent-search">
          <input
            type="search"
            value={query}
            placeholder="Search agents"
            aria-label="Search active agents"
            title="Enter opens the first match · ↓ steps through the matches"
            ref={searchInputRef}
            autoFocus
            spellCheck={false}
            onChange={(event) => setQuery(event.currentTarget.value)}
            onKeyDown={searchKeyDown}
          />
        </div>
      ) : null}
      {/* Nothing has ever run here, so the state buckets would print five
          empty labels and teach nothing. The rail says what it is for and
          hands over the chord that opens Quick Action, which is the only way
          in that no button on this view shows. A search that matched nothing
          keeps the ordinary bucket line instead: those agents exist. */}
      {allOrdered.length === 0 && !filtering ? (
        <div className="agent-empty">
          <p className="agent-empty-copy">Every Claude or Codex Session you start in this Project appears here, sorted by who is waiting on you.</p>
          {props.openQuickAction ? (
            <button type="button" className="agent-empty-create" onClick={props.openQuickAction}>
              <Icon name="agent" />Start your first Agent<kbd>Shift Shift</kbd>
            </button>
          ) : null}
          <p className="agent-empty-hint">Tap Shift twice anywhere in TermLoop to open Quick Action, pick an agent, and write its first prompt.</p>
        </div>
      ) : <>
        <AgentPinZone edge="top" pinnableSessionIds={pinnableSessionIds} />
        {visibleSections.pinnedTop.length > 0 ? (
          <ActiveAgentSection label="Pinned" sessions={visibleSections.pinnedTop} props={props} sessionsById={sessionsById} />
        ) : null}
        {visibleWorkflowRuns.length > 0 ? (
          <section className="active-agent-section" aria-label="Workflows" data-active-agent-section="Workflows">
            <div className="rail-subhead"><span>Workflows</span><span>{visibleWorkflowRuns.length}</span></div>
            <div className="active-agent-list" role="list">
              {visibleWorkflowRuns.map(({ run, attention }) => (
                <WorkflowRunEntry key={run.workflow.executionId} run={run} attention={attention} props={props} />
              ))}
            </div>
          </section>
        ) : null}
        {visibleSections.actionNeeded.length > 0 ? (
          <ActiveAgentSection label="Action needed" sessions={visibleSections.actionNeeded} props={props} sessionsById={sessionsById} />
        ) : null}
        {visibleSections.interrupted.length > 0 ? (
          <ActiveAgentSection label="Interrupted" sessions={visibleSections.interrupted} props={props} sessionsById={sessionsById} />
        ) : null}
        {visibleSections.inProgress.length > 0 ? (
          <ActiveAgentSection label="In progress" sessions={visibleSections.inProgress} props={props} sessionsById={sessionsById} />
        ) : null}
        <ActiveAgentSection
          label="Idle / paused"
          sessions={visibleSections.resting}
          props={props}
          sessionsById={sessionsById}
          empty={ordered.length === 0}
          emptyLabel={filtering ? "No matching agents" : "None running"}
        />
        {visibleSections.older.length > 0 ? (
          <ActiveAgentSection label="10m+ ago" sessions={visibleSections.older} props={props} sessionsById={sessionsById} />
        ) : null}
        {/* Last, because nothing here is running — but present, so a failed
            resume, an exited process, and a stale terminal are reachable from
            the rail that claims to hold every Agent in the Project. Each row
            prints its own lifecycle word and keeps its retry and dismiss. */}
        {visibleSections.stopped.length > 0 ? (
          <ActiveAgentSection label="Stopped" sessions={visibleSections.stopped} props={props} sessionsById={sessionsById} />
        ) : null}
        {visibleSections.pinnedBottom.length > 0 ? (
          <ActiveAgentSection label="Pinned to bottom" sessions={visibleSections.pinnedBottom} props={props} sessionsById={sessionsById} />
        ) : null}
        <AgentPinZone edge="bottom" pinnableSessionIds={pinnableSessionIds} />
      </>}
    </nav>
  );
}

function ActiveAgentSection({ label, sessions, props, sessionsById, empty = false, emptyLabel = "None running" }: {
  label: string;
  sessions: readonly AgentSessionCluster[];
  props: ActiveAgentRailProps;
  sessionsById: ReadonlyMap<string, Session>;
  empty?: boolean;
  emptyLabel?: string;
}) {
  if (sessions.length === 0 && !empty) return null;
  const sessionCount = sessions.reduce((count, group) => count + agentSessionClusterMembers(group).length, 0);
  return (
    <section className="active-agent-section" aria-label={label} data-active-agent-section={label}>
      <div className="rail-subhead"><span>{label}</span><span>{sessionCount}</span></div>
      {empty ? <p className="rail-empty">{emptyLabel}</p> : (
        <div className="active-agent-list" role="list">
          {sessions.map((cluster) => (
            <AgentGroupFrame
              key={cluster.key}
              cluster={cluster}
              renameGroup={props.renameAgentGroup}
              ungroup={props.ungroupAgentGroup}
            >
              {cluster.groups.flatMap(({ source, helpers }) => [
                { session: source, source: undefined as Session | undefined, depth: 0 },
                ...helpers,
              ].map(({ session, source: rowSource, depth }) => {
                const sourceId = session.ask_to_source_session_id ?? session.fork_source_session_id;
                const projectedSource = props.detachedRelationshipSessionIds?.has(session.id) ? undefined
                  : rowSource ?? (sourceId ? sessionsById.get(sourceId) : undefined);
                return <ActiveAgentRow
                  key={session.id}
                  session={session}
                  source={rowSource}
                  depth={depth}
                  projectedSource={projectedSource}
                  worktreeChanges={props.worktreeChangesBySessionId.get(session.id)
                    ?? (projectedSource ? props.worktreeChangesBySessionId.get(projectedSource.id) : undefined)}
                  compactWorkflow={false}
                  pin={props.agentPins ? clusterPin(cluster, props.agentPins) ?? null : undefined}
                  sharedCheckout={false}
                  sharedChanges={false}
                  props={props}
                />;
              }))}
            </AgentGroupFrame>
          ))}
        </div>
      )}
    </section>
  );
}

/// One entry per run. Members are listed flat under their role labels: the
/// role already says who asked whom, so no Ask-To nesting is drawn inside.
function WorkflowRunEntry({ run, attention, props }: {
  run: WorkflowAgentRun;
  attention: boolean;
  props: ActiveAgentRailProps;
}) {
  const { workflow } = run;
  const members = run.sessions.map((session) => {
    const sourceId = session.ask_to_source_session_id ?? session.fork_source_session_id;
    return {
      session,
      worktreeChanges: props.worktreeChangesBySessionId.get(session.id)
        ?? (sourceId ? props.worktreeChangesBySessionId.get(sourceId) : undefined),
    };
  });
  const first = members[0]!;
  // Share only exact checkout identities, never matching basenames.
  const checkout = first.session.process.cwd && members.every(({ session }) =>
    session.project_id === first.session.project_id && session.process.cwd === first.session.process.cwd)
    ? first.session.process.cwd : undefined;
  const changes = checkout && first.worktreeChanges && members.every(({ worktreeChanges }) =>
    worktreeChanges?.taskId === first.worktreeChanges!.taskId
    && worktreeChanges.taskTitle === first.worktreeChanges!.taskTitle
    && worktreeChanges.changeCount === first.worktreeChanges!.changeCount)
    ? first.worktreeChanges : undefined;
  const details = workflow.stepLabel || checkout ? <div className="workflow-agent-group-meta">
    {workflow.stepLabel ? <span className="workflow-agent-group-step">{workflow.stepLabel}</span> : null}
    {checkout ? <span className="workflow-agent-group-checkout" title={checkout}><Icon name="folder" /><span>{checkout === props.projectFolder ? "Project checkout" : basename(checkout)}</span></span> : null}
    {changes && changes.changeCount > 0 ? <button type="button" className="workflow-agent-group-changes"
      aria-label={`Review ${taskChangeLabel(changes.changeCount)} in ${changes.taskTitle}`}
      title={`Review ${taskChangeLabel(changes.changeCount)} in ${changes.taskTitle}`}
      onClick={() => props.openTaskChanges(changes.taskId)}>{taskChangeLabel(changes.changeCount)}</button> : null}
  </div> : undefined;
  return <WorkflowAgentGroupFrame
    workflow={workflow}
    details={details}
    attention={attention}
    containsSelection={run.sessions.some((session) => session.id === props.selectedSession?.id)}
    close={props.closeWorkflow ? () => props.closeWorkflow!(workflow.executionId) : undefined}
    disabled={props.workflowActionsDisabled}
    revealMembers={props.searchOpen}
  >
    {members.map((member) => <ActiveAgentRow
      key={member.session.id}
      session={member.session}
      projectedSource={undefined}
      worktreeChanges={changes ? undefined : member.worktreeChanges}
      compactWorkflow
      sharedCheckout={Boolean(checkout)}
      sharedChanges={Boolean(changes)}
      props={props}
    />)}
  </WorkflowAgentGroupFrame>;
}

function ActiveAgentRow({ session, source, depth = 0, projectedSource, worktreeChanges, compactWorkflow, pin, sharedCheckout, sharedChanges, props }: {
  session: Session;
  source?: Session | undefined;
  depth?: number;
  projectedSource: Session | undefined;
  worktreeChanges: ActiveAgentWorktreeChanges | undefined;
  compactWorkflow: boolean;
  pin?: AgentRowPin | null | undefined;
  sharedCheckout: boolean;
  sharedChanges: boolean;
  props: ActiveAgentRailProps;
}) {
  const draggable = useDraggable({
    id: `active-agent:${session.id}`,
    data: { kind: "session", sessionId: session.id },
  });
  const sidebarDnd = useOptionalSidebarSessionDnd();
  const droppable = useDroppable({
    id: `active-agent-target:${session.id}`,
    data: { kind: "session", sessionId: session.id, pin },
    disabled: !sidebarDnd,
  });
  const setNodeRef = useCallback((node: HTMLDivElement | null) => {
    draggable.setNodeRef(node);
    droppable.setNodeRef(node);
  }, [draggable.setNodeRef, droppable.setNodeRef]);
  const dropPlacement = sidebarDnd?.sessionDropTarget?.surface !== "group"
    && sidebarDnd?.sessionDropTarget?.sessionId === session.id
    ? sidebarDnd.sessionDropTarget.placement
    : undefined;
  const favorite = props.favoriteSessionIds.has(session.id);
  const agentStatus = props.statusesById.get(session.id);
  const reviewReady = props.reviewReadySessionIds.has(session.id);
  const workflows = props.workflowsBySessionId?.get(session.id) ?? [];
  const workflowAction = activeAgentWorkflowAction(session);
  const rowChanges = sharedChanges ? undefined : worktreeChanges;
  const nested = Boolean(source || projectedSource);
  /// A name the user gave the Session, or a workflow role, still wins.
  const workflowLabel = props.workflowAgentLabelsBySessionId?.get(session.id);
  const attachedTask = props.taskIdentityBySessionId?.get(session.id);
  const taskIdentity = compactWorkflow || session.name?.trim() || workflowLabel
    ? undefined
    : attachedTask;
  const taskTitled = Boolean(taskIdentity) && !nested;
  /// Every Agent in a Jira-linked Task carries its issue key, even one that
  /// keeps its own name or sits under another Agent.
  const issueKey = attachedTask?.issueKey;
  const pullRequests = (taskTitled ? taskIdentity!.pullRequests : []).map((pullRequest, index, all) => ({
    pullRequest,
    chip: pullRequestChip(pullRequest),
    more: index === all.length - 1 ? taskIdentity!.morePullRequests : 0,
  }));
  const delivery = Boolean(rowChanges) || pullRequests.length > 0;
  /// The delivery strip floats over the state line's right side, so the state
  /// line reserves room for it; a long branch then ellipsizes before the chips
  /// instead of running underneath them.
  const deliveryLabels = [
    ...(rowChanges ? [taskChangeLabel(rowChanges.changeCount)] : []),
    ...pullRequests.map(({ chip, more }) => `${chip.label}${more > 0 ? ` +${more}` : ""}`),
  ];
  const deliveryReserve = delivery
    ? `calc(${deliveryLabels.reduce((total, label) => total + label.length, 0)}ch + ${deliveryLabels.length * 8 + 6}px)`
    : undefined;
  const evaluationFork = props.playbookEvaluations
    ?.find((candidate) => candidate.sourceSessionId === session.id);
  const evaluation = evaluationFork
    ? props.sessions.find((candidate) => candidate.id === evaluationFork.sessionId)
    : undefined;
  const evaluationState = evaluation
    ? sessionState(evaluation, props.statusesById.get(evaluation.id), props.reviewReadySessionIds.has(evaluation.id))
    : undefined;
  const workflowActions = workflows.map((workflow) => <button
    key={workflow.executionId}
    type="button"
    className={`active-agent-workflow${compactWorkflow ? " compact" : ""}${workflowAction.resume ? " needs-resume" : ""}`}
    aria-label={`${workflowAction.label}: ${workflow.context}, ${sessionLabel(session)}`}
    title={`${workflow.context}\n${workflowAction.resume ? "Resume this agent’s existing conversation; no new workflow is started." : "Open this agent’s conversation to follow or continue the current step."}`}
    onClick={(event) => {
      event.stopPropagation();
      if (workflowAction.resume) props.resumeSession(session.id);
      else props.selectSession(session.id);
    }}
  >{compactWorkflow ? <Icon name={workflowAction.resume ? "play" : "arrowRight"} /> : <><span className="active-agent-workflow-action">{workflowAction.label}</span><span className="active-agent-workflow-step">{workflow.stepLabel}</span></>}</button>);
  const hoveredTaskId = props.taskHovered ? props.taskIdentityBySessionId?.get(session.id)?.taskId : undefined;
  const row = (
    <div ref={setNodeRef} className="active-agent-entry" role={source ? undefined : "listitem"} data-session-drop-target={session.id}
      onMouseEnter={hoveredTaskId ? () => props.taskHovered?.(hoveredTaskId) : undefined}
      onMouseLeave={hoveredTaskId ? () => props.taskHovered?.(undefined) : undefined}>
      {!compactWorkflow ? workflowActions : null}
      <div className={`session-row active-agent-row${delivery ? " has-worktree-changes" : ""}${draggable.isDragging ? " dragging" : ""}${dropPlacement ? ` drop-${dropPlacement}` : ""}`}
        style={deliveryReserve ? { "--active-agent-delivery-reserve": deliveryReserve } as CSSProperties : undefined}>
        <SessionRowButton
        session={session}
        displayName={taskTitled ? taskIdentity!.title : workflowLabel}
        titleKey={issueKey}
        openTitleKey={issueKey && attachedTask!.issueUrl && props.openExternal
          ? () => props.openExternal!(attachedTask!.issueUrl!)
          : undefined}
        presenceBadge={evaluation ? {
          glyph: "✦",
          title: `A Playbook evaluator is checking this work${evaluationState?.label ? ` · ${evaluationState.label}` : ""}. Click to open the evaluator.`,
          open: () => props.selectSession(evaluation.id),
        } : undefined}
        agentStatus={agentStatus}
        reviewReady={reviewReady}
        /// The Task title already says which checkout this is; a helper under a
        /// Task row inherits that and needs no folder either.
        subtitle={sharedCheckout || taskIdentity || issueKey || session.process.cwd === props.projectFolder ? "" : basename(session.process.cwd)}
        {...(projectedSource?.kind === "Agent"
          ? { relationshipLabel: source ? sessionRelationshipLabel(source, session) : sessionRelationshipLabel(projectedSource, session) }
          : {})}
        active={session.id === props.selectedSession?.id}
        visible={props.visibleSessionIds.has(session.id)}
        menuOpen={session.id === props.menuSessionId}
        dragAttributes={draggable.attributes}
        dragListeners={draggable.listeners}
        select={() => props.selectSession(session.id)}
        openMenu={(x, y, invoker) => props.openSessionMenu(session.id, x, y, invoker)}
        />
        <SessionRowClose
        session={session}
        dismiss={() => props.dismissSession(session.id)}
        resume={() => props.resumeSession(session.id)}
        archive={() => props.archiveSession(session.id)}
        />
        <button
        type="button"
        className={`active-agent-favorite${favorite ? " favorite" : ""}`}
        aria-label={`${favorite ? "Remove" : "Add"} ${sessionLabel(session)} ${favorite ? "from" : "to"} Favs`}
        aria-pressed={favorite}
        title={favorite ? "Remove from Favs" : "Add to Favs"}
        onClick={() => props.toggleFavoriteSession(session.id)}
        ><Icon name="star" /></button>
        {compactWorkflow ? workflowActions : null}
        {delivery ? <div className="active-agent-delivery">
          {rowChanges ? <button
          type="button"
          className="active-agent-worktree-changes"
          aria-label={`Review ${taskChangeLabel(rowChanges.changeCount)} in ${rowChanges.taskTitle}`}
          title={`Review ${taskChangeLabel(rowChanges.changeCount)} in ${rowChanges.taskTitle}`}
          onClick={(event) => { event.stopPropagation(); props.openTaskChanges(rowChanges.taskId); }}
          >{taskChangeLabel(rowChanges.changeCount)}</button> : null}
          {pullRequests.map(({ pullRequest, chip, more }) => {
            return <button
              key={`${pullRequest.repository_owner}/${pullRequest.repository_name}#${pullRequest.number}`}
              type="button"
              className="active-agent-pull-request"
              data-tone={chip.tone}
              aria-label={`Open pull request ${pullRequest.number}, ${pullRequest.state}, in browser`}
              title={`${chip.title}\nOpen in browser`}
              disabled={!props.openExternal}
              onClick={(event) => { event.stopPropagation(); props.openExternal?.(pullRequest.url); }}
            >{chip.label}{more > 0 ? <span className="active-agent-pull-request-more">+{more}</span> : null}</button>;
          })}
        </div> : null}
      </div>
    </div>
  );
  if (!source) return row;
  return (
    <div className="ask-to-helper compact active-agent-helper" role="listitem" style={depth > 1 ? { marginLeft: `${-5 + (depth - 1) * 12}px` } : undefined}>
      {props.detachRelationship ? <button
        type="button"
        className="ask-to-helper-detach"
        aria-label={`Show ${sessionLabel(session)} separately from ${sessionLabel(source)}`}
        title="Show this agent separately"
        onClick={(event) => { event.stopPropagation(); props.detachRelationship?.(session.id); }}
      >×</button> : null}
      <div className="active-agent-helper-row">
        {row}
      </div>
    </div>
  );
}

/// A repeated search request selects what was typed, so typing replaces it.
export function focusSearchField(input: HTMLInputElement | null): void {
  if (!input) return;
  input.focus();
  input.select();
}
