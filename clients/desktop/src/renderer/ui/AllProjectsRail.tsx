import { useEffect, useMemo, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import type { AgentStatus, Project, Session } from "../model.js";
import { basename, isLiveSession, sessionIsPlaybookEvaluator, sessionLabel } from "../model.js";
import { agentActivityPriority } from "../session-presentation.js";
import { ALL_PROJECTS_SECTION_IDS, type AllProjectsSectionId } from "../all-projects-view-memory.js";
import { activeAgentSections, type ActiveAgentSections } from "./ActiveAgentRail.js";
import { isAssistantSession } from "./AssistantRail.js";
import { SessionRowButton, SessionRowClose, sessionRelationshipLabel } from "./SessionRow.js";

const SECTION_LABELS: Record<AllProjectsSectionId, string> = {
  actionNeeded: "Action needed",
  interrupted: "Interrupted",
  inProgress: "In progress",
  resting: "Idle / paused",
  older: "10m+ ago",
  stopped: "Stopped",
};

export type AllProjectsProjectSummary = {
  project: Project;
  /// Every Agent row the Project contributes, whatever its state.
  agentCount: number;
  /// The live Agents among them that wait on the user: input or review.
  attentionCount: number;
};

export type AllProjectsAgents = {
  sections: ActiveAgentSections;
  /// Projects that hold at least one Agent, or that the filter still names, in
  /// the caller's Project order. Counts ignore the filter and the search, so a
  /// chip keeps saying what narrowing to it would show.
  projects: readonly AllProjectsProjectSummary[];
  /// The filter with Projects that no longer exist removed. Empty means all.
  filterProjectIds: ReadonlySet<string>;
  /// Agents across every Project before the filter and the search apply.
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

/// A presentation-only projection across every Project. It reuses the selected
/// Project rail's state buckets and ordering, so an Agent sits under the same
/// heading here as in its own Project, and it never re-parents a Session: each
/// row names the Project the daemon projected it in.
export function allProjectsAgents(input: {
  projects: readonly Project[];
  sessions: readonly Session[];
  statusesById: ReadonlyMap<string, AgentStatus>;
  reviewReadySessionIds: ReadonlySet<string>;
  favoriteSessionIds?: ReadonlySet<string> | undefined;
  rememberedActivityBySessionId?: ReadonlyMap<string, number> | undefined;
  filterProjectIds?: readonly string[] | undefined;
  query?: string | undefined;
  nowEpochMs?: number | undefined;
}): AllProjectsAgents {
  const projectsById = new Map(input.projects.map((project) => [project.id, project]));
  const agents = input.sessions.filter((session) => isListedAgent(session) && projectsById.has(session.project_id));
  const filterProjectIds = new Set((input.filterProjectIds ?? []).filter((projectId) => projectsById.has(projectId)));
  const agentCounts = new Map<string, number>();
  const attentionCounts = new Map<string, number>();
  for (const session of agents) {
    agentCounts.set(session.project_id, (agentCounts.get(session.project_id) ?? 0) + 1);
    if (agentNeedsUser(session, input.statusesById, input.reviewReadySessionIds)) {
      attentionCounts.set(session.project_id, (attentionCounts.get(session.project_id) ?? 0) + 1);
    }
  }
  const projects = input.projects
    .filter((project) => agentCounts.has(project.id) || filterProjectIds.has(project.id))
    .map((project) => ({
      project,
      agentCount: agentCounts.get(project.id) ?? 0,
      attentionCount: attentionCounts.get(project.id) ?? 0,
    }));
  const normalizedQuery = input.query?.trim().toLowerCase() ?? "";
  const shown = agents.filter((session) => {
    if (filterProjectIds.size > 0 && !filterProjectIds.has(session.project_id)) return false;
    if (!normalizedQuery) return true;
    return sessionLabel(session).toLowerCase().includes(normalizedQuery)
      || projectsById.get(session.project_id)!.name.toLowerCase().includes(normalizedQuery)
      || basename(session.process.cwd).toLowerCase().includes(normalizedQuery);
  });
  return {
    sections: activeAgentSections(
      shown,
      input.statusesById,
      input.reviewReadySessionIds,
      input.favoriteSessionIds,
      input.nowEpochMs,
      input.rememberedActivityBySessionId,
    ),
    projects,
    filterProjectIds,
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
  filterProjectIds: readonly string[];
  toggleProjectFilter(projectId: string): void;
  clearProjectFilter(): void;
  collapsedSections: readonly AllProjectsSectionId[];
  toggleSection(sectionId: AllProjectsSectionId): void;
  menuSessionId: string | undefined;
  /// Switches to the Session's own Project when it is not the selected one,
  /// then opens the Session there.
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
    filterProjectIds: props.filterProjectIds,
    query,
    nowEpochMs,
  }), [nowEpochMs, props.favoriteSessionIds, props.filterProjectIds, props.projects, props.rememberedActivityBySessionId, props.reviewReadySessionIds, props.sessions, props.statusesById, query]);
  const projectsById = useMemo(() => new Map(props.projects.map((project) => [project.id, project])), [props.projects]);
  const sessionsById = useMemo(() => new Map(props.sessions.map((session) => [session.id, session])), [props.sessions]);
  const shownCount = ALL_PROJECTS_SECTION_IDS.reduce((count, sectionId) => count + view.sections[sectionId].length, 0);
  const narrowed = view.filterProjectIds.size > 0 || query.trim().length > 0;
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
      {view.projects.length > 1 || view.filterProjectIds.size > 0 ? (
        <div className="all-projects-filter" role="group" aria-label="Filter by Project">
          <button
            type="button"
            className="all-projects-chip"
            aria-pressed={view.filterProjectIds.size === 0}
            title="Show agents from every Project"
            onClick={props.clearProjectFilter}
          ><span className="all-projects-chip-name">All</span><span className="all-projects-chip-count">{view.agentCount}</span></button>
          {view.projects.map(({ project, agentCount, attentionCount }) => (
            <button
              key={project.id}
              type="button"
              className="all-projects-chip"
              aria-pressed={view.filterProjectIds.has(project.id)}
              aria-label={`${project.name}, ${agentCount} ${agentCount === 1 ? "agent" : "agents"}${attentionCount > 0 ? `, ${attentionCount} need you` : ""}`}
              title={`${project.name}${attentionCount > 0 ? ` · ${attentionCount} need you` : ""}`}
              data-project-filter-id={project.id}
              onClick={() => props.toggleProjectFilter(project.id)}
            >
              {attentionCount > 0 ? <span className="workspace-view-attention" aria-hidden="true" /> : null}
              <span className="all-projects-chip-name">{project.name}</span>
              <span className="all-projects-chip-count">{agentCount}</span>
            </button>
          ))}
        </div>
      ) : null}
      {view.agentCount === 0 ? (
        <div className="agent-empty">
          <p className="agent-empty-copy">Every Claude or Codex Session from every Project appears here, grouped by state, so you can see who is waiting on you without switching Projects.</p>
        </div>
      ) : shownCount === 0 ? (
        <p className="rail-empty">{narrowed ? "No matching agents" : "None running"}</p>
      ) : ALL_PROJECTS_SECTION_IDS.map((sectionId) => {
        const sessions = view.sections[sectionId];
        if (sessions.length === 0) return null;
        const label = SECTION_LABELS[sectionId];
        /// A search is a request to see matches, so it opens folded sections.
        const collapsed = props.collapsedSections.includes(sectionId) && query.trim().length === 0;
        return (
          <section key={sectionId} className="active-agent-section all-projects-section" aria-label={label} data-active-agent-section={label}>
            <button
              type="button"
              className="rail-subhead all-projects-section-head"
              aria-expanded={!collapsed}
              onClick={() => props.toggleSection(sectionId)}
            ><span><i aria-hidden="true" />{label}</span><span>{sessions.length}</span></button>
            {collapsed ? null : (
              <div className="active-agent-list" role="list">
                {sessions.map((session) => {
                  const project = projectsById.get(session.project_id)!;
                  const sourceId = session.ask_to_source_session_id ?? session.fork_source_session_id;
                  const source = sourceId ? sessionsById.get(sourceId) : undefined;
                  const inSelectedProject = session.project_id === props.selectedProjectId;
                  return (
                    <div key={session.id} className="active-agent-entry" role="listitem" data-session-project-id={session.project_id}>
                      <div className="session-row active-agent-row all-projects-row">
                        <SessionRowButton
                          session={session}
                          agentStatus={props.statusesById.get(session.id)}
                          reviewReady={props.reviewReadySessionIds.has(session.id)}
                          /// The Project leads the title as the row's identity token,
                          /// where the Agents rail prints a ticket key: it is the one
                          /// fact this view adds, so it must not be the first token a
                          /// narrow state line drops. The folder is left to say only
                          /// what the Project does not: a worktree.
                          titleKey={project.name}
                          displayName={sessionLabel(session)}
                          subtitle={session.process.cwd === project.folder_path ? "" : basename(session.process.cwd)}
                          {...(source?.kind === "Agent" ? { relationshipLabel: sessionRelationshipLabel(source, session) } : {})}
                          active={session.id === props.selectedSession?.id}
                          visible={props.visibleSessionIds.has(session.id)}
                          menuOpen={session.id === props.menuSessionId}
                          select={() => props.openSession(session.id)}
                          openMenu={(x, y, invoker) => {
                            if (inSelectedProject) props.openSessionMenu(session.id, x, y, invoker);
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
