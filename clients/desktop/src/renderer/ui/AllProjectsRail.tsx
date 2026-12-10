import { useEffect, useMemo, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import type { AgentStatus, Project, Session } from "../model.js";
import { basename, isLiveSession, sessionIsPlaybookEvaluator, sessionLabel } from "../model.js";
import { agentActivityPriority } from "../session-presentation.js";
import { activeAgentSections, type ActiveAgentSections } from "./ActiveAgentRail.js";
import { isAssistantSession } from "./AssistantRail.js";
import { SessionRowButton, SessionRowClose, sessionRelationshipLabel } from "./SessionRow.js";

/// Within a Project, rows follow the Agents rail's state buckets in this
/// order: who waits on the user, who was interrupted, who works, who rests,
/// then the quiet tail.
const STATE_ORDER = ["actionNeeded", "interrupted", "inProgress", "resting", "older", "stopped"] as const satisfies readonly (keyof ActiveAgentSections)[];
type AllProjectsAgentState = typeof STATE_ORDER[number];
const QUIET_STATES: ReadonlySet<AllProjectsAgentState> = new Set(["older", "stopped"]);

export type AllProjectsRow = Readonly<{
  session: Session;
  state: AllProjectsAgentState;
  /// Idle for long or no longer running: listed, but set back visually.
  quiet: boolean;
}>;

export type AllProjectsGroup = Readonly<{
  project: Project;
  rows: readonly AllProjectsRow[];
  /// Rows whose Agent waits on the user: input or review.
  attentionCount: number;
}>;

export type AllProjectsAgents = {
  /// One group per Project with a matching Agent, in the caller's Project
  /// order, the order the Project switcher shows. It stays put while states
  /// change, so a Project does not jump under the pointer.
  groups: readonly AllProjectsGroup[];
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
  const sections = activeAgentSections(
    shown,
    input.statusesById,
    input.reviewReadySessionIds,
    input.favoriteSessionIds,
    input.nowEpochMs,
    input.rememberedActivityBySessionId,
  );
  const rowsByProjectId = new Map<string, AllProjectsRow[]>();
  for (const state of STATE_ORDER) {
    for (const session of sections[state]) {
      const rows = rowsByProjectId.get(session.project_id) ?? [];
      rows.push({ session, state, quiet: QUIET_STATES.has(state) });
      rowsByProjectId.set(session.project_id, rows);
    }
  }
  return {
    groups: input.projects.flatMap((project) => {
      const rows = rowsByProjectId.get(project.id);
      return rows ? [{ project, rows, attentionCount: rows.filter((row) => row.state === "actionNeeded").length }] : [];
    }),
    agentCount: agents.length,
  };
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
  collapsedProjectIds: readonly string[];
  toggleProjectGroup(projectId: string): void;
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
  nowEpochMs?: number | undefined;
};

export function AllProjectsRail(props: AllProjectsRailProps) {
  const [query, setQuery] = useState("");
  useEffect(() => {
    if (!props.searchOpen) setQuery("");
  }, [props.searchOpen]);
  const [clockNowEpochMs, setClockNowEpochMs] = useState(Date.now);
  useEffect(() => {
    if (props.nowEpochMs !== undefined) return;
    const handle = window.setInterval(() => setClockNowEpochMs(Date.now()), 60_000);
    return () => window.clearInterval(handle);
  }, [props.nowEpochMs]);
  const nowEpochMs = props.nowEpochMs ?? clockNowEpochMs;
  const view = useMemo(() => allProjectsAgents({
    projects: props.projects,
    sessions: props.sessions,
    statusesById: props.statusesById,
    reviewReadySessionIds: props.reviewReadySessionIds,
    favoriteSessionIds: props.favoriteSessionIds,
    rememberedActivityBySessionId: props.rememberedActivityBySessionId,
    query,
    nowEpochMs,
  }), [nowEpochMs, props.favoriteSessionIds, props.projects, props.rememberedActivityBySessionId, props.reviewReadySessionIds, props.sessions, props.statusesById, query]);
  const sessionsById = useMemo(() => new Map(props.sessions.map((session) => [session.id, session])), [props.sessions]);
  const narrowed = query.trim().length > 0;
  /// Arrow keys move focus only. Selecting on every step, as the Project rail
  /// does, would switch Projects under the user while they are still reading.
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

  return (
    <nav className="active-agent-rail all-projects-rail" aria-label="Agents across all Projects" onKeyDown={moveFocus}>
      {props.searchOpen ? (
        <div className="active-agent-search">
          <input
            type="search"
            value={query}
            placeholder="Search agents and Projects"
            aria-label="Search agents across all Projects"
            autoFocus
            spellCheck={false}
            onChange={(event) => setQuery(event.currentTarget.value)}
            onKeyDown={(event) => {
              if (event.key !== "Escape") return;
              event.stopPropagation();
              props.setSearchOpen(false);
              setQuery("");
            }}
          />
        </div>
      ) : null}
      {view.agentCount === 0 ? (
        <div className="agent-empty">
          <p className="agent-empty-copy">Every Claude or Codex Session from every Project appears here, grouped by state, so you can see who is waiting on you without switching Projects.</p>
        </div>
      ) : view.groups.length === 0 ? (
        <p className="rail-empty">{narrowed ? "No matching agents" : "None running"}</p>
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
                {rows.map(({ session, quiet }) => {
                  const sourceId = session.ask_to_source_session_id ?? session.fork_source_session_id;
                  const source = sourceId ? sessionsById.get(sourceId) : undefined;
                  return (
                    <div key={session.id} className="active-agent-entry" role="listitem" data-session-project-id={session.project_id}>
                      <div className={`session-row active-agent-row all-projects-row${quiet ? " all-projects-row-quiet" : ""}`}>
                        <SessionRowButton
                          session={session}
                          agentStatus={props.statusesById.get(session.id)}
                          reviewReady={props.reviewReadySessionIds.has(session.id)}
                          displayName={sessionLabel(session)}
                          /// The group heading names the Project, so the folder
                          /// line says only what it does not: a worktree.
                          subtitle={session.process.cwd === project.folder_path ? "" : basename(session.process.cwd)}
                          {...(source?.kind === "Agent" ? { relationshipLabel: sessionRelationshipLabel(source, session) } : {})}
                          active={session.id === props.selectedSession?.id}
                          visible={props.visibleSessionIds.has(session.id)}
                          menuOpen={session.id === props.menuSessionId}
                          select={() => props.openSession(session.id)}
                          openMenu={(x, y, invoker) => {
                            if (selectedProject) props.openSessionMenu(session.id, x, y, invoker);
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
                })}
              </div>
            )}
          </section>
        );
      })}
    </nav>
  );
}
