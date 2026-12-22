import { useEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import type { AgentStatus, Project, Session } from "../model.js";
import { basename, isLiveSession, sessionIsPlaybookEvaluator, sessionLabel } from "../model.js";
import { agentActivityAge, agentActivityPriority, agentActivityRecency, agentLastKnownActivityAtEpochMs, sessionState } from "../session-presentation.js";
import { ALL_PROJECTS_STATE_IDS, type AllProjectsGrouping, type AllProjectsStateId } from "../all-projects-view-memory.js";
import { activeAgentSections, focusSearchField, type ActiveAgentSections } from "./ActiveAgentRail.js";
import { isAssistantSession } from "./AssistantRail.js";
import { SessionRowButton, SessionRowClose, sessionRelationshipLabel } from "./SessionRow.js";

/// Within a Project, rows follow the Agents rail's state buckets in this
/// order: who waits on the user, who was interrupted, who works, who rests,
/// then the quiet tail.
const SECTION_ORDER = ["actionNeeded", "interrupted", "inProgress", "resting", "older", "stopped"] as const satisfies readonly (keyof ActiveAgentSections)[];
/// Grouped by state, the same order heads the view, with the rail's one "older"
/// bucket split by recency so today's work does not sink among last week's.
const STATE_ORDER = ALL_PROJECTS_STATE_IDS;
type AllProjectsAgentState = AllProjectsStateId;
const STATE_LABELS: Record<AllProjectsAgentState, string> = {
  actionNeeded: "Action needed",
  interrupted: "Interrupted",
  inProgress: "In progress",
  resting: "Idle / paused",
  earlierToday: "Earlier today",
  lastWeek: "Last 7 days",
  older: "Older",
  stopped: "Stopped",
};
const QUIET_STATES: ReadonlySet<AllProjectsAgentState> = new Set(["lastWeek", "older", "stopped"]);

export type AllProjectsRow = Readonly<{
  session: Session;
  state: AllProjectsAgentState;
  /// Idle for long or no longer running: listed, but set back visually.
  quiet: boolean;
  /// Zero when no activity was ever observed.
  lastActivityAtEpochMs: number;
}>;

export type AllProjectsGroup = Readonly<{
  project: Project;
  rows: readonly AllProjectsRow[];
  /// Rows whose Agent waits on the user: input or review.
  attentionCount: number;
}>;

export type AllProjectsStateGroup = Readonly<{
  state: AllProjectsAgentState;
  /// Rows of every Project, most urgent first, as the Agents rail orders them.
  rows: readonly AllProjectsRow[];
}>;

export type AllProjectsAgents = {
  /// One group per Project with a matching Agent, in the caller's Project
  /// order, the order the Project switcher shows. It stays put while states
  /// change, so a Project does not jump under the pointer.
  groups: readonly AllProjectsGroup[];
  /// The same rows under one group per non-empty state, in state order,
  /// without the pinned row.
  sections: readonly AllProjectsStateGroup[];
  /// The Agent the user has open, lifted above the state groups so opening it
  /// does not send it to a folded group the moment its review flag clears.
  pinned?: AllProjectsRow | undefined;
  /// Agents across every Project before the search applies.
  agentCount: number;
};

/// An ordinary Agent the user could be waiting on or be waited on by. The
/// Steward has its own surface, and a Playbook evaluator folds into the row it
/// checks in its own Project's rail, so neither takes a row here.
function isListedAgent(session: Session): boolean {
  return session.kind === "Agent" && !isAssistantSession(session) && !sessionIsPlaybookEvaluator(session);
}

function agentNeedsUser(
  session: Session,
  statusesById: ReadonlyMap<string, AgentStatus>,
  reviewReadySessionIds: ReadonlySet<string>,
): boolean {
  return isLiveSession(session)
    && agentActivityPriority(session, statusesById.get(session.id), reviewReadySessionIds.has(session.id)) <= 1;
}

/// Live Agents waiting on the user in every Project but the selected one. The
/// selected Project's own tabs already mark theirs, so this is exactly what
/// the user cannot see without switching Projects.
export function agentsWaitingInOtherProjects(
  sessions: readonly Session[],
  selectedProjectId: string | undefined,
  statusesById: ReadonlyMap<string, AgentStatus>,
  reviewReadySessionIds: ReadonlySet<string>,
): number {
  return sessions.filter((session) => session.project_id !== selectedProjectId
    && isListedAgent(session)
    && agentNeedsUser(session, statusesById, reviewReadySessionIds)).length;
}

/// What the Project switcher says under "All Projects": how many agents the
/// view lists and how many of them wait on the user, across every Project.
export function allProjectsAgentCounts(
  sessions: readonly Session[],
  statusesById: ReadonlyMap<string, AgentStatus>,
  reviewReadySessionIds: ReadonlySet<string>,
): { agents: number; waiting: number } {
  const listed = sessions.filter(isListedAgent);
  return {
    agents: listed.length,
    waiting: listed.filter((session) => agentNeedsUser(session, statusesById, reviewReadySessionIds)).length,
  };
}

/// A presentation-only projection across every Project, grouped by the Project
/// the daemon projected each Session in; it never re-parents a Session. Inside
/// a group it reuses the Project rail's state buckets and their ordering, so an
/// Agent ranks among its Project's Agents here exactly as it does there.
export function allProjectsAgents(input: {
  projects: readonly Project[];
  sessions: readonly Session[];
  statusesById: ReadonlyMap<string, AgentStatus>;
  reviewReadySessionIds: ReadonlySet<string>;
  favoriteSessionIds?: ReadonlySet<string> | undefined;
  rememberedActivityBySessionId?: ReadonlyMap<string, number> | undefined;
  query?: string | undefined;
  nowEpochMs?: number | undefined;
  /// Leaves this Agent's row out of `sections` and returns it as `pinned`.
  pinnedSessionId?: string | undefined;
}): AllProjectsAgents {
  const projectsById = new Map(input.projects.map((project) => [project.id, project]));
  const agents = input.sessions.filter((session) => isListedAgent(session) && projectsById.has(session.project_id));
  const normalizedQuery = input.query?.trim().toLowerCase() ?? "";
  const shown = agents.filter((session) => {
    if (!normalizedQuery) return true;
    return sessionLabel(session).toLowerCase().includes(normalizedQuery)
      || projectsById.get(session.project_id)!.name.toLowerCase().includes(normalizedQuery)
      || basename(session.process.cwd).toLowerCase().includes(normalizedQuery);
  });
  const nowEpochMs = input.nowEpochMs ?? Date.now();
  const sections = activeAgentSections(
    shown,
    input.statusesById,
    input.reviewReadySessionIds,
    input.favoriteSessionIds,
    nowEpochMs,
    input.rememberedActivityBySessionId,
  );
  const rowsByProjectId = new Map<string, AllProjectsRow[]>();
  const rowsByState = new Map<AllProjectsAgentState, AllProjectsRow[]>();
  let pinned: AllProjectsRow | undefined;
  for (const section of SECTION_ORDER) {
    for (const session of sections[section]) {
      const lastActivityAtEpochMs = Math.max(
        agentLastKnownActivityAtEpochMs(input.statusesById.get(session.id)),
        input.rememberedActivityBySessionId?.get(session.id) ?? 0,
      );
      const state = section === "older" ? agentActivityRecency(lastActivityAtEpochMs, nowEpochMs) : section;
      const stateRow = { session, state, quiet: QUIET_STATES.has(state), lastActivityAtEpochMs };
      if (session.id === input.pinnedSessionId) pinned = stateRow;
      else rowsByState.set(state, [...rowsByState.get(state) ?? [], stateRow]);
      /// Under a Project heading no recency heading explains the difference, so
      /// the whole older bucket is set back there.
      const row = { ...stateRow, quiet: section === "older" || section === "stopped" };
      const rows = rowsByProjectId.get(session.project_id) ?? [];
      rows.push(row);
      rowsByProjectId.set(session.project_id, rows);
    }
  }
  return {
    groups: input.projects.flatMap((project) => {
      const rows = rowsByProjectId.get(project.id);
      return rows ? [{ project, rows, attentionCount: rows.filter((row) => row.state === "actionNeeded").length }] : [];
    }),
    sections: STATE_ORDER.flatMap((state) => {
      const rows = rowsByState.get(state);
      return rows ? [{ state, rows }] : [];
    }),
    ...(pinned ? { pinned } : {}),
    agentCount: agents.length,
  };
}

/// Statuses that mean the Agent took the user's input and is acting on it.
const AGENT_WORK_STATES: ReadonlySet<string> = new Set(["working", "compacting", "resuming"]);

type CurrentAgentPin = Readonly<{ sessionId: string | undefined; released: boolean }>;

/// Grouped by state, the open Agent stays on top from the moment it is opened
/// until it starts working, which is what sending it input does. Then it takes
/// its place among the states, and stays there until it is opened again.
export function nextCurrentAgentPin(
  previous: CurrentAgentPin,
  selectedSession: Session | undefined,
  statusesById: ReadonlyMap<string, AgentStatus>,
): CurrentAgentPin {
  const selectedId = selectedSession?.id;
  let next = previous.sessionId === selectedId ? previous : { sessionId: selectedId, released: false };
  if (selectedSession && !next.released
    && AGENT_WORK_STATES.has(sessionState(selectedSession, statusesById.get(selectedSession.id), false).id)) {
    next = { sessionId: selectedId, released: true };
  }
  return next;
}

export type AllProjectsRailProps = {
  /// Every Project, in the order the Project menu shows them.
  projects: readonly Project[];
  /// Every Session of every Project.
  sessions: readonly Session[];
  selectedProjectId: string | undefined;
  selectedSession: Session | undefined;
  visibleSessionIds: ReadonlySet<string>;
  statusesById: ReadonlyMap<string, AgentStatus>;
  reviewReadySessionIds: ReadonlySet<string>;
  favoriteSessionIds?: ReadonlySet<string> | undefined;
  rememberedActivityBySessionId?: ReadonlyMap<string, number> | undefined;
  /// Defaults to one heading per Project. The switch that changes it sits in
  /// the sidebar's view bar, where the Project tabs are for a single Project.
  groupBy?: AllProjectsGrouping | undefined;
  collapsedProjectIds: readonly string[];
  toggleProjectGroup(projectId: string): void;
  collapsedSections?: readonly AllProjectsStateId[] | undefined;
  toggleSection?: ((stateId: AllProjectsStateId) => void) | undefined;
  menuSessionId: string | undefined;
  /// Switches to the Session's own Project when it is not the selected one,
  /// then opens the Session there. The view stays open.
  openSession(sessionId: string): void;
  /// The Session menu acts on the selected Project, so only its rows open one.
  openSessionMenu(sessionId: string, x: number, y: number, invoker: HTMLElement): void;
  dismissSession(sessionId: string): void;
  resumeSession(sessionId: string): void;
  archiveSession(sessionId: string): void;
  searchOpen: boolean;
  setSearchOpen(open: boolean): void;
  /// Changes when the user asks for search again while it is open.
  searchFocusRequest?: number;
  nowEpochMs?: number | undefined;
};

export function AllProjectsRail(props: AllProjectsRailProps) {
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
  const groupBy = props.groupBy ?? "project";
  /// Adjusted while rendering, so the row never paints a frame in the wrong place.
  const [storedPin, setStoredPin] = useState<CurrentAgentPin>({ sessionId: undefined, released: false });
  const pin = nextCurrentAgentPin(storedPin, props.selectedSession, props.statusesById);
  if (pin !== storedPin) setStoredPin(pin);
  const pinnedSessionId = groupBy === "state" && !pin.released ? pin.sessionId : undefined;
  const view = useMemo(() => allProjectsAgents({
    projects: props.projects,
    sessions: props.sessions,
    statusesById: props.statusesById,
    reviewReadySessionIds: props.reviewReadySessionIds,
    favoriteSessionIds: props.favoriteSessionIds,
    rememberedActivityBySessionId: props.rememberedActivityBySessionId,
    query,
    nowEpochMs,
    pinnedSessionId,
  }), [nowEpochMs, pinnedSessionId, props.favoriteSessionIds, props.projects, props.rememberedActivityBySessionId, props.reviewReadySessionIds, props.sessions, props.statusesById, query]);
  const sessionsById = useMemo(() => new Map(props.sessions.map((session) => [session.id, session])), [props.sessions]);
  const narrowed = query.trim().length > 0;
  const projectsById = useMemo(() => new Map(props.projects.map((project) => [project.id, project])), [props.projects]);
  /// Arrow keys move focus only. Selecting on every step, as the Project rail
  /// does, would switch Projects under the user while they are still reading.
  /// From the search field, Enter opens the top match and ArrowDown moves
  /// focus onto it, so the arrows and Enter take it from there.
  const searchKeyDown = (event: ReactKeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Escape") {
      event.stopPropagation();
      props.setSearchOpen(false);
      setQuery("");
      return;
    }
    if ((event.key !== "Enter" && event.key !== "ArrowDown") || event.nativeEvent.isComposing) return;
    const first = event.currentTarget.closest(".all-projects-rail")?.querySelector<HTMLElement>("[data-session-id]");
    const sessionId = first?.dataset.sessionId;
    if (!first || !sessionId) return;
    event.preventDefault();
    if (event.key === "Enter") props.openSession(sessionId);
    else first.focus();
  };
  const moveFocus = (event: ReactKeyboardEvent<HTMLElement>) => {
    if ((event.target as HTMLElement).closest(".active-agent-search")) return;
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    const rows = [...event.currentTarget.querySelectorAll<HTMLElement>("[data-session-id]")];
    if (rows.length === 0) return;
    event.preventDefault();
    const current = rows.findIndex((row) => row === document.activeElement);
    const direction = event.key === "ArrowDown" ? 1 : -1;
    const next = current < 0
      ? (direction > 0 ? 0 : rows.length - 1)
      : (current + direction + rows.length) % rows.length;
    rows[next]?.focus();
  };

  /// Grouped by Project the heading names it, so a row leaves it out; grouped
  /// by state the Project leads the title where the Agents rail prints a
  /// ticket key, so a narrow row never drops where it would take the user.
  const renderRow = ({ session, state, quiet, lastActivityAtEpochMs }: AllProjectsRow, project: Project, namesProject: boolean) => {
    const sourceId = session.ask_to_source_session_id ?? session.fork_source_session_id;
    const source = sourceId ? sessionsById.get(sourceId) : undefined;
    return (
      <div key={session.id} className="active-agent-entry" role="listitem" data-session-project-id={session.project_id}>
        <div className={`session-row active-agent-row all-projects-row${quiet ? " all-projects-row-quiet" : ""}`}>
          <SessionRowButton
            session={session}
            agentStatus={props.statusesById.get(session.id)}
            reviewReady={props.reviewReadySessionIds.has(session.id)}
            {...(namesProject ? { titleKey: project.name } : {})}
            displayName={sessionLabel(session)}
            /// The folder line says only what the Project does not: a worktree.
            subtitle={session.process.cwd === project.folder_path ? "" : basename(session.process.cwd)}
            {...(source?.kind === "Agent" ? { relationshipLabel: sessionRelationshipLabel(source, session) } : {})}
            /// A working Agent is active now, whenever its status last changed.
            activityAge={state === "inProgress" ? undefined : agentActivityAge(lastActivityAtEpochMs, nowEpochMs)}
            active={session.id === props.selectedSession?.id}
            visible={props.visibleSessionIds.has(session.id)}
            menuOpen={session.id === props.menuSessionId}
            select={() => props.openSession(session.id)}
            openMenu={(x, y, invoker) => {
              if (project.id === props.selectedProjectId) props.openSessionMenu(session.id, x, y, invoker);
            }}
          />
          <SessionRowClose
            session={session}
            dismiss={() => props.dismissSession(session.id)}
            resume={() => props.resumeSession(session.id)}
            archive={() => props.archiveSession(session.id)}
          />
        </div>
      </div>
    );
  };

  return (
    <nav className="active-agent-rail all-projects-rail" aria-label="Agents across all Projects" onKeyDown={moveFocus}>
      {props.searchOpen ? (
        <div className="active-agent-search">
          <input
            type="search"
            value={query}
            placeholder="Search agents and Projects"
            aria-label="Search agents across all Projects"
            title="Enter opens the first match · ↓ steps through the matches"
            ref={searchInputRef}
            autoFocus
            spellCheck={false}
            onChange={(event) => setQuery(event.currentTarget.value)}
            onKeyDown={searchKeyDown}
          />
        </div>
      ) : null}
      {view.agentCount === 0 ? (
        <div className="agent-empty">
          <p className="agent-empty-copy">Every Claude or Codex Session from every Project appears here, grouped by Project or by state, so you can see who is waiting on you without switching Projects.</p>
        </div>
      ) : view.groups.length === 0 ? (
        <p className="rail-empty">{narrowed ? "No matching agents" : "None running"}</p>
      ) : groupBy === "state" ? (
        <>
          {view.pinned ? (
            <section
              className="active-agent-section all-projects-group all-projects-state-group all-projects-current"
              aria-label="Open now"
              data-all-projects-state="current"
            >
              <div className="all-projects-group-head">
                <span className="all-projects-group-name">Open now</span>
              </div>
              <div className="active-agent-list" role="list">
                {renderRow(view.pinned, projectsById.get(view.pinned.session.project_id)!, true)}
              </div>
            </section>
          ) : null}
          {view.sections.map(({ state, rows }) => {
            const label = STATE_LABELS[state];
            /// A search is a request to see matches, so it opens folded groups.
            const collapsed = (props.collapsedSections ?? []).includes(state) && !narrowed;
            return (
              <section
                key={state}
                className="active-agent-section all-projects-group all-projects-state-group"
                aria-label={label}
                data-all-projects-state={state}
              >
                <button
                  type="button"
                  className="all-projects-group-head"
                  aria-expanded={!collapsed}
                  onClick={() => props.toggleSection?.(state)}
                >
                  <i aria-hidden="true" />
                  <span className="all-projects-group-name">{label}</span>
                  <span className="all-projects-group-count">{rows.length}</span>
                </button>
                {collapsed ? null : (
                  <div className="active-agent-list" role="list">
                    {rows.map((row) => renderRow(row, projectsById.get(row.session.project_id)!, true))}
                  </div>
                )}
              </section>
            );
          })}
        </>
      ) : view.groups.map(({ project, rows, attentionCount }) => {
        /// A search is a request to see matches, so it opens folded groups.
        const collapsed = props.collapsedProjectIds.includes(project.id) && !narrowed;
        const selectedProject = project.id === props.selectedProjectId;
        return (
          <section
            key={project.id}
            className="active-agent-section all-projects-group"
            aria-label={project.name}
            data-all-projects-group={project.id}
            data-selected-project={selectedProject ? "true" : undefined}
          >
            <button
              type="button"
              className="all-projects-group-head"
              aria-expanded={!collapsed}
              title={project.folder_path}
              onClick={() => props.toggleProjectGroup(project.id)}
            >
              <i aria-hidden="true" />
              <span className="all-projects-group-name">{project.name}</span>
              {attentionCount > 0 ? <span className="workspace-view-attention" role="img" aria-label={`${attentionCount} need you`} /> : null}
              <span className="all-projects-group-count">{rows.length}</span>
            </button>
            {collapsed ? null : (
              <div className="active-agent-list" role="list">
                {rows.map((row) => renderRow(row, project, false))}
              </div>
            )}
          </section>
        );
      })}
    </nav>
  );
}
