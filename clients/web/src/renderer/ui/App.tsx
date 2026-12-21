import { useEffect, useMemo, useRef } from "react";
import { findChange, overview, projectBoard } from "../model/board-model.js";
import type { ProjectionState } from "../state/projection-store.js";
import { routeHref, type Route } from "../state/route.js";
import type { TeamsSnapshot } from "../state/teams-snapshot.js";
import { useAppearance, type AppearancePreference } from "./appearance.js";
import { BoardView } from "./Board.js";
import { ChangeDetailView } from "./ChangeDetail.js";
import { useNow, useProjection, useRoute, type ProjectionSource } from "./hooks.js";
import { OverviewView } from "./Overview.js";
import { StatePanel } from "./parts.js";

export function App(props: { source: ProjectionSource }) {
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

  // Escape walks back up: change → board → overview.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      if (route.view === "change") window.location.hash = routeHref({ view: "board", projectId: route.projectId, attentionOnly: false });
      else if (route.view === "board") window.location.hash = routeHref({ view: "overview" });
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [route]);

  return <div className="shell">
    <a className="skip-link" href="#content" onClick={(event) => { event.preventDefault(); mainRef.current?.focus(); }}>Skip to content</a>
    <TopBar state={state} route={route} appearance={appearance} cycleAppearance={cycleAppearance} />
    {state.phase === "unavailable" && state.snapshot ? <div className="stale-banner" role="status">
      Showing the last known state. {state.message}{state.retrying ? " Reconnecting…" : ""}
    </div> : null}
    <main id="content" ref={mainRef} tabIndex={-1}>
      <Content state={state} route={route} now={now} />
    </main>
  </div>;
}

function Content(props: { state: ProjectionState; route: Route; now: number }) {
  const { state, route, now } = props;
  if (!state.snapshot) {
    if (state.phase === "unavailable") {
      return <StatePanel tone="error" title="Can't reach the TermLoop server">
        <p>{state.message}</p>
        <p className="quiet">{state.retrying ? "Trying again automatically." : "Reload the page to try again."}</p>
      </StatePanel>;
    }
    return <StatePanel busy title="Loading changes…" />;
  }
  return <RoutedView snapshot={state.snapshot} route={route} now={now} />;
}

function RoutedView(props: { snapshot: TeamsSnapshot; route: Route; now: number }) {
  const { snapshot, route, now } = props;
  const model = useMemo(() => overview(snapshot), [snapshot]);
  if (route.view === "overview") return <OverviewView overview={model} now={now} />;
  const project = snapshot.projects.find((value) => value.project.id === route.projectId);
  if (!project) {
    return <StatePanel title="Project not found">
      <p>This server has no Project with that link. It may have been removed.</p>
      <p><a href={routeHref({ view: "overview" })}>Back to the overview</a></p>
    </StatePanel>;
  }
  if (route.view === "board") return <BoardView board={projectBoard(project)} attentionOnly={route.attentionOnly} now={now} />;
  const change = findChange(snapshot, route.projectId, route.taskId);
  if (!change) {
    return <StatePanel title="Change not found">
      <p>This Project has no change with that link. It may have been deleted.</p>
      <p><a href={routeHref({ view: "board", projectId: route.projectId, attentionOnly: false })}>Back to the board</a></p>
    </StatePanel>;
  }
  return <ChangeDetailView change={change} now={now} />;
}

const APPEARANCE_LABELS: Record<AppearancePreference, string> = { system: "System", light: "Light", dark: "Dark" };

function TopBar(props: { state: ProjectionState; route: Route; appearance: AppearancePreference; cycleAppearance: () => void }) {
  const { state, route } = props;
  const projects = useMemo(() => state.snapshot ? overview(state.snapshot).projects : [], [state.snapshot]);
  const currentProjectId = route.view === "overview" ? null : route.projectId;
  return <header className="topbar">
    <a className="brand" href={routeHref({ view: "overview" })}>
      <span className="brand-mark" aria-hidden="true" />
      <span className="brand-name">TermLoop <strong>Teams</strong></span>
    </a>
    <nav className="project-nav" aria-label="Projects">
      <ul>
        <li><a href={routeHref({ view: "overview" })} aria-current={route.view === "overview" ? "page" : undefined}>Overview</a></li>
        {projects.map((project) => <li key={project.projectId}>
          <a href={routeHref({ view: "board", projectId: project.projectId, attentionOnly: false })} aria-current={currentProjectId === project.projectId ? "page" : undefined}>
            {project.name}
            {project.attentionCount ? <span className="nav-hot" title={`${project.attentionCount} need a person`}>{project.attentionCount}<span className="visually-hidden"> need a person</span></span> : null}
          </a>
        </li>)}
      </ul>
    </nav>
    <div className="topbar-tools">
      <ConnectionPill state={state} />
      <button type="button" className="appearance-toggle" onClick={props.cycleAppearance} title="Change appearance">
        Theme: {APPEARANCE_LABELS[props.appearance]}
      </button>
    </div>
  </header>;
}

function ConnectionPill(props: { state: ProjectionState }) {
  const { phase, snapshot } = props.state;
  const label = phase === "live" ? "Live" : phase === "connecting" ? "Connecting" : snapshot ? "Stale" : "Offline";
  return <span className={`connection connection-${phase}`} role="status" aria-live="polite">
    <span className="connection-dot" aria-hidden="true" />{label}
  </span>;
}
