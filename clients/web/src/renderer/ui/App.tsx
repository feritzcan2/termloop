import { useEffect, useMemo, useRef, type ReactNode } from "react";
import { findChange, overview, projectBoard } from "../model/board-model.js";
import type { ProjectionState } from "../state/projection-store.js";
import { cleanLine } from "../model/untrusted.js";
import { isTeamRoute, routeHref, type Route, type TeamRoute } from "../state/route.js";
import type { TeamsSnapshot } from "../state/teams-snapshot.js";
import type { TerminalViewerPort } from "../terminal-watch.js";
import { AgentWorkView, type AgentWorkAccess } from "./AgentWork.js";
import { useAppearance, type AppearancePreference } from "./appearance.js";
import { BoardView } from "./Board.js";
import { ChangeDetailView, type DecisionControls } from "./ChangeDetail.js";
import { AccountPanel, UnavailableNotice, type AccountInfo } from "./AccountPanel.js";
import { useNow, useProjection, useRoute, type ProjectionSource } from "./hooks.js";
import { OverviewView } from "./Overview.js";
import { AddProjectView } from "./AddProject.js";
import { Glyph, type GlyphName } from "./icons.js";
import { PageHead, StatePanel, type Crumb } from "./parts.js";
import type { PendingGitHubReturn } from "../state/github-app.js";
import { GitHubAppView, type GitHubAppAccess } from "./GitHubApp.js";
import type { ProjectSetupPort } from "../state/project-setup.js";
import { ProjectSettingsView, type SettingsControls } from "./ProjectSettings.js";
import type { RunEnvironmentAccess } from "./RunEnvironment.js";
import { TeamView } from "./Team.js";
import type { TeamAccess } from "./TeamAgent.js";
import { WorkflowView, type WorkflowAccess } from "./Workflow.js";

/** The dashboard. `account` is present for a daemon-fed build (this
    browser's sign-in); the fixture build has none unless its scenario
    reports an identity. `terminals` watches a change's terminals; without
    it the change lists them but offers no viewer. `githubReturn` is what
    GitHub sent this browser back with, if it did. */
export function App(props: { source: ProjectionSource; account?: AccountInfo; terminals?: TerminalViewerPort | null; githubReturn?: PendingGitHubReturn }) {
  const state = useProjection(props.source);
  const route = useRoute();
  const now = useNow();
  const [appearance, cycleAppearance] = useAppearance();
  const mainRef = useRef<HTMLElement>(null);
  const routeKey = routeHref(route);
  const firstRoute = useRef(true);

  // Move focus to the content on navigation so keyboard and screen-reader
  // users land on the new view, not at the top of the page.
  useEffect(() => {
    if (firstRoute.current) { firstRoute.current = false; return; }
    mainRef.current?.focus({ preventScroll: false });
  }, [routeKey]);

  // Escape walks back up: change, workflow or settings → board → overview, agent → agents.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      if (route.view === "teamAgent" || route.view === "newTeamAgent") window.location.hash = routeHref({ view: "teamAgents" });
      else if (route.view === "addProject" || route.view === "github" || route.view === "work" || isTeamRoute(route)) window.location.hash = routeHref({ view: "overview" });
      else if (route.view === "change" || route.view === "projectSettings" || route.view === "workflow") window.location.hash = routeHref({ view: "board", projectId: route.projectId, attentionOnly: false });
      else if (route.view === "board") window.location.hash = routeHref({ view: "overview" });
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [route]);

  return <div className="shell">
    <a className="skip-link" href="#content" onClick={(event) => { event.preventDefault(); mainRef.current?.focus(); }}>Skip to content</a>
    <Sidebar state={state} route={route} appearance={appearance} cycleAppearance={cycleAppearance} account={props.account} canAdd={setupFor(props.source, state) !== null} />
    <div className="page">
      {state.phase === "unavailable" && state.snapshot ? <div className="stale-banner" role="status">
        Showing the last known state. {state.message}{state.retrying ? " Reconnecting…" : ""}
      </div> : null}
      <UnavailableNotice parts={state.snapshot?.unavailable} />
      <main id="content" ref={mainRef} tabIndex={-1}>
        <Content state={state} route={route} now={now} decide={decisionControlsFor(props.source, state)} setup={setupFor(props.source, state)} settings={settingsControlsFor(props.source, state)} runEnvironment={{ ...teamAccessFor(props.source, state), port: props.source.runEnvironment ?? null }} work={{ ...teamAccessFor(props.source, state), port: props.source.work ?? null }} team={teamAccessFor(props.source, state)} github={{ ...teamAccessFor(props.source, state), port: props.source.github ?? null }} githubReturn={props.githubReturn ?? null} workflow={{ ...teamAccessFor(props.source, state), port: props.source.workflow ?? null }} terminals={props.terminals ?? null} />
      </main>
    </div>
  </div>;
}

/** A page that only holds a state panel (loading, error, not found). */
function PanelPage(props: { crumbs: readonly Crumb[]; children: ReactNode }) {
  return <>
    <PageHead crumbs={props.crumbs} />
    <div className="page-body">{props.children}</div>
  </>;
}

const OVERVIEW_CRUMBS: readonly Crumb[] = [{ label: "Overview" }];

/** Whether this view may offer hand-given decisions: only when the source
    can send them and the server reported this connection as full scope.
    The transport checks again before sending anything. */
export function decisionControlsFor(source: ProjectionSource, state: ProjectionState): DecisionControls | null {
  if (!source.decide || state.identity.kind !== "reported" || state.identity.identity.scope !== "full") return null;
  return { decide: source.decide, connected: state.phase === "live" };
}

/** "Add project" is offered on the same terms as decisions: the source can
    send it and the server reported this connection as full scope. */
export function setupFor(source: ProjectionSource, state: ProjectionState): ProjectSetupPort | null {
  if (!source.setup || state.identity.kind !== "reported" || state.identity.identity.scope !== "full") return null;
  return source.setup;
}

/** Project settings are changed on the same terms as decisions. */
export function settingsControlsFor(source: ProjectionSource, state: ProjectionState): SettingsControls | null {
  if (!source.settings || state.identity.kind !== "reported" || state.identity.identity.scope !== "full") return null;
  return { port: source.settings, connected: state.phase === "live" };
}

/** What the Team pages may do: anyone reads, only a connection the server
    reported as full scope edits. */
export function teamAccessFor(source: ProjectionSource, state: ProjectionState): TeamAccess {
  return {
    port: source.team ?? null,
    admin: state.identity.kind === "reported" && state.identity.identity.scope === "full",
    connected: state.phase === "live",
  };
}

function Content(props: { state: ProjectionState; route: Route; now: number; decide: DecisionControls | null; setup: ProjectSetupPort | null; settings: SettingsControls | null; runEnvironment: RunEnvironmentAccess; work: AgentWorkAccess; team: TeamAccess; github: GitHubAppAccess; githubReturn: PendingGitHubReturn | null; workflow: WorkflowAccess; terminals: TerminalViewerPort | null }) {
  const { state, route, now } = props;
  if (route.view === "addProject") {
    if (!props.setup) {
      return <PanelPage crumbs={[{ label: "Overview", href: routeHref({ view: "overview" }) }, { label: "Add project" }]}><StatePanel title="Only an admin can add Projects">
        <p>This device can view the dashboard but not change the server. Ask the server's owner for an admin pairing code.</p>
        <p><a href={routeHref({ view: "overview" })}>Back to the overview</a></p>
      </StatePanel></PanelPage>;
    }
    return <AddProjectView setup={props.setup} connected={state.phase === "live"} teamAgents={state.snapshot?.teamAgents?.agents} />;
  }
  if (route.view === "github") return <GitHubAppView access={props.github} returned={props.githubReturn} />;
  if (!state.snapshot) {
    if (state.phase === "unavailable") {
      return <PanelPage crumbs={OVERVIEW_CRUMBS}><StatePanel tone="error" title="Can't reach the TermLoop server">
        <p>{state.message}</p>
        <p className="quiet">{state.retrying ? "Trying again automatically." : "Reload the page to try again."}</p>
      </StatePanel></PanelPage>;
    }
    return <PanelPage crumbs={OVERVIEW_CRUMBS}><StatePanel busy title="Loading changes…" /></PanelPage>;
  }
  if (isTeamRoute(route)) return <TeamView route={route} snapshot={state.snapshot} identity={state.identity} access={props.team} now={now} />;
  if (route.view === "work") return <AgentWorkView snapshot={state.snapshot} access={props.work} now={now} />;
  return <RoutedView snapshot={state.snapshot} route={route} now={now} decide={props.decide} settings={props.settings} runEnvironment={props.runEnvironment} github={props.github} workflow={props.workflow} canAdd={props.setup !== null} terminals={props.terminals} />;
}

function RoutedView(props: { snapshot: TeamsSnapshot; route: Exclude<Route, { view: "addProject" } | { view: "github" } | { view: "work" } | TeamRoute>; now: number; decide: DecisionControls | null; settings: SettingsControls | null; runEnvironment: RunEnvironmentAccess; github: GitHubAppAccess; workflow: WorkflowAccess; canAdd: boolean; terminals: TerminalViewerPort | null }) {
  const { snapshot, route, now } = props;
  const model = useMemo(() => overview(snapshot), [snapshot]);
  if (route.view === "overview") return <OverviewView overview={model} now={now} canAdd={props.canAdd} />;
  const project = snapshot.projects.find((value) => value.project.id === route.projectId);
  if (!project) {
    return <PanelPage crumbs={[{ label: "Overview", href: routeHref({ view: "overview" }) }, { label: "Project not found" }]}><StatePanel title="Project not found">
      <p>This server has no Project with that link. It may have been removed.</p>
      <p><a href={routeHref({ view: "overview" })}>Back to the overview</a></p>
    </StatePanel></PanelPage>;
  }
  if (route.view === "board") return <BoardView board={projectBoard(project)} attentionOnly={route.attentionOnly} layout={route.layout ?? "board"} now={now} />;
  if (route.view === "projectSettings") return <ProjectSettingsView project={project} edit={props.settings} teamAgents={snapshot.teamAgents?.agents} runEnvironment={props.runEnvironment} github={props.github} now={now} />;
  if (route.view === "workflow") return <WorkflowView key={route.projectId} project={project} agents={snapshot.teamAgents?.agents ?? []} access={props.workflow} />;
  const change = findChange(snapshot, route.projectId, route.taskId);
  if (!change) {
    const boardHref = routeHref({ view: "board", projectId: route.projectId, attentionOnly: false });
    return <PanelPage crumbs={[{ label: cleanLine(project.project.name, 120) || "Unnamed Project", href: boardHref }, { label: "Change not found" }]}><StatePanel title="Change not found">
      <p>This Project has no change with that link. It may have been deleted.</p>
      <p><a href={boardHref}>Back to the board</a></p>
    </StatePanel></PanelPage>;
  }
  return <ChangeDetailView change={change} now={now} decide={props.decide} terminals={props.terminals} />;
}

const APPEARANCE_LABELS: Record<AppearancePreference, string> = { system: "System", light: "Light", dark: "Dark" };
const APPEARANCE_GLYPHS: Record<AppearancePreference, "auto" | "sun" | "moon"> = { system: "auto", light: "sun", dark: "moon" };

function Sidebar(props: { state: ProjectionState; route: Route; appearance: AppearancePreference; cycleAppearance: () => void; account: AccountInfo | undefined; canAdd: boolean }) {
  const { state, route } = props;
  const model = useMemo(() => state.snapshot ? overview(state.snapshot) : null, [state.snapshot]);
  const projects = model?.projects ?? [];
  const currentProjectId = "projectId" in route ? route.projectId : null;
  return <aside className="sidebar">
    <a className="brand" href={routeHref({ view: "overview" })}>
      <span className="brand-mark" aria-hidden="true">T</span>
      <span className="brand-name">TermLoop Teams</span>
    </a>
    <nav className="side-nav" aria-label="Projects, team and server">
      <ul className="nav-list">
        <li><a className="nav-item" href={routeHref({ view: "overview" })} aria-current={route.view === "overview" ? "page" : undefined}>
          <Glyph name="overview" /><span className="nav-label">Overview</span>
          {model?.needsPerson.length ? <span className="nav-count hot" title={`${model.needsPerson.length} need a person`}>{model.needsPerson.length}<span className="visually-hidden"> need a person</span></span> : null}
        </a></li>
        <NavItem href={routeHref({ view: "work" })} glyph="branch" label="Agent work" current={route.view === "work"} />
      </ul>
      <h2 className="nav-section">Projects</h2>
      {props.canAdd ? <ul className="nav-list nav-add">
        <li><a className="nav-item" href={routeHref({ view: "addProject" })} aria-current={route.view === "addProject" ? "page" : undefined}>
          <Glyph name="add" /><span className="nav-label">Add project</span>
        </a></li>
      </ul> : null}
      {projects.length === 0
        ? <p className="nav-empty">{state.snapshot ? "No Projects yet" : "Loading…"}</p>
        : <ul className="nav-list">
          {projects.map((project) => <li key={project.projectId}>
            <a className="nav-item" href={routeHref({ view: "board", projectId: project.projectId, attentionOnly: false })} aria-current={currentProjectId === project.projectId && route.view !== "workflow" ? "page" : undefined}>
              <Glyph name="project" /><span className="nav-label">{project.name}</span>
              {project.attentionCount
                ? <span className="nav-count hot" title={`${project.attentionCount} need a person`}>{project.attentionCount}<span className="visually-hidden"> need a person</span></span>
                : <span className="nav-count">{project.changeCount}<span className="visually-hidden"> open</span></span>}
            </a>
            {currentProjectId === project.projectId ? <ul className="nav-list nav-sub">
              <NavItem href={routeHref({ view: "workflow", projectId: project.projectId })} glyph="workflow" label="Workflow" current={route.view === "workflow"} />
            </ul> : null}
          </li>)}
        </ul>}
      <h2 className="nav-section">Team</h2>
      <ul className="nav-list">
        <NavItem href={routeHref({ view: "teamAgents" })} glyph="agent" label="Agents" current={route.view === "teamAgents" || route.view === "teamAgent" || route.view === "newTeamAgent"} />
        <NavItem href={routeHref({ view: "teamMembers" })} glyph="people" label="Members" current={route.view === "teamMembers"} />
        <NavItem href={routeHref({ view: "teamRuntimes" })} glyph="runtime" label="Runtimes" current={route.view === "teamRuntimes"} />
      </ul>
      <h2 className="nav-section">Server</h2>
      <ul className="nav-list">
        <NavItem href={routeHref({ view: "github" })} glyph="pullRequest" label="GitHub" current={route.view === "github"} />
      </ul>
    </nav>
    <div className="sidebar-foot">
      {props.account || props.state.identity.kind === "reported"
        ? <AccountPanel account={props.account ?? { role: null }} identity={props.state.identity} />
        : null}
      <ConnectionPill state={state} />
      <button type="button" className="appearance-toggle" onClick={props.cycleAppearance} title="Change appearance">
        <Glyph name={APPEARANCE_GLYPHS[props.appearance]} />Theme: {APPEARANCE_LABELS[props.appearance]}
      </button>
    </div>
  </aside>;
}

function NavItem(props: { href: string; glyph: GlyphName; label: string; current: boolean }) {
  return <li><a className="nav-item" href={props.href} aria-current={props.current ? "page" : undefined}>
    <Glyph name={props.glyph} /><span className="nav-label">{props.label}</span>
  </a></li>;
}

function ConnectionPill(props: { state: ProjectionState }) {
  const { phase, snapshot } = props.state;
  const label = phase === "live" ? "Live" : phase === "connecting" ? "Connecting" : snapshot ? "Stale" : "Offline";
  return <span className={`connection connection-${phase}`} role="status" aria-live="polite">
    <span className="connection-dot" aria-hidden="true" />{label}
  </span>;
}
