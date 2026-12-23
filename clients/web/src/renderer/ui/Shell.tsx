import { createContext, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { overview, type Overview } from "../model/board-model.js";
import { cleanLine } from "../model/untrusted.js";
import type { ProjectionState } from "../state/projection-store.js";
import { routeHref, type Route } from "../state/route.js";
import type { AccountInfo } from "./AccountPanel.js";
import { AccountMenu } from "./AccountMenu.js";
import type { RunFilter } from "../state/runs.js";
import { FollowChanges } from "./FollowChanges.js";
import { useMediaQuery } from "./hooks.js";
import { Glyph, type GlyphName } from "./icons.js";

/** The five places of the dashboard. The route decides which one is open. */
export type Area = "changes" | "workflow" | "agents" | "runs" | "settings";

export function areaOf(route: Route): Area {
  switch (route.view) {
    case "workflow":
      return "workflow";
    case "teamAgents": case "teamAgent": case "teamTools":
      return "agents";
    case "runs": case "run": case "newWork":
      return "runs";
    case "projectSettings": case "addProject": case "github": case "teamMembers": case "teamRuntimes":
      return "settings";
    default:
      return "changes";
  }
}

const AREAS: readonly Readonly<{ id: Area; label: string; glyph: GlyphName }>[] = [
  { id: "changes", label: "Changes", glyph: "pullRequest" },
  { id: "workflow", label: "Workflow", glyph: "workflow" },
  { id: "agents", label: "Agents", glyph: "agent" },
  { id: "runs", label: "Runs", glyph: "list" },
  { id: "settings", label: "Settings", glyph: "settings" },
];

/** What the signed-in person may be offered in the navigation. */
export type ShellOffers = Readonly<{ addProject: boolean; addAgent: boolean; giveWork: boolean }>;

type PanelControl = Readonly<{ open: boolean; narrow: boolean; toggle: () => void }>;
const PanelContext = createContext<PanelControl | null>(null);
const PANEL_ID = "area-panel";
const PANEL_KEY = "termloop-teams.panel";

/** Below this width the panel is a drawer over the page (see shell.css). */
const NARROW = "(max-width: 820px)";

/** Shows or hides the panel. It sits at the start of every page's top bar;
    outside the shell there is no panel, so no button. */
export function PanelToggle() {
  const panel = useContext(PanelContext);
  if (!panel) return null;
  const label = panel.open ? "Hide the side panel" : "Show the side panel";
  return <button type="button" className="icon-button" aria-label={label} title={label} aria-expanded={panel.open} aria-controls={PANEL_ID} onClick={panel.toggle}>
    <Glyph name="panel" />
  </button>;
}

/** Whether the panel stands beside the page now. A drawer does not. */
export function usePanelBeside(): boolean {
  const panel = useContext(PanelContext);
  return panel !== null && panel.open && !panel.narrow;
}

function readPanel(): boolean {
  try {
    return window.localStorage.getItem(PANEL_KEY) !== "closed";
  } catch {
    return true;
  }
}

/** The rail of areas, the open area's panel, and the page beside them. */
export function Shell(props: { state: ProjectionState; route: Route; account: AccountInfo | undefined; offers: ShellOffers; children: ReactNode }) {
  const { state, route } = props;
  const model = useMemo(() => state.snapshot ? overview(state.snapshot) : null, [state.snapshot]);
  const narrow = useMediaQuery(NARROW);
  const [panelOpen, setPanelOpen] = useState(readPanel);
  // The drawer belongs to the page it was opened on, so navigating closes it.
  const routeKey = routeHref(route);
  const [drawerRoute, setDrawerRoute] = useState<string | null>(null);
  if (drawerRoute !== null && drawerRoute !== routeKey) setDrawerRoute(null);
  const open = narrow ? drawerRoute === routeKey : panelOpen;
  const panelRef = useRef<HTMLElement>(null);
  useEffect(() => { if (narrow && open) panelRef.current?.querySelector<HTMLElement>("a, button")?.focus(); }, [narrow, open]);

  const control = useMemo<PanelControl>(() => ({
    open, narrow,
    toggle: () => {
      if (narrow) { setDrawerRoute(open ? null : routeKey); return; }
      setPanelOpen(!open);
      try {
        window.localStorage.setItem(PANEL_KEY, open ? "closed" : "open");
      } catch {
        // Storage can be unavailable (private mode); the choice then lasts the visit.
      }
    },
  }), [open, narrow, routeKey]);

  // Workflow opens at the Project last looked at.
  const projectId = "projectId" in route ? route.projectId : null;
  const [lastProject, setLastProject] = useState(projectId);
  if (projectId && projectId !== lastProject) setLastProject(projectId);
  const projects = model?.projects ?? [];
  const workflowProject = projects.find((project) => project.projectId === lastProject) ?? projects[0];
  const area = areaOf(route);
  const hrefs: Record<Area, string | null> = {
    changes: routeHref({ view: "overview" }),
    workflow: workflowProject ? routeHref({ view: "workflow", projectId: workflowProject.projectId }) : null,
    agents: routeHref({ view: "teamAgents" }),
    runs: routeHref({ view: "runs", filter: {} }),
    settings: routeHref({ view: "github" }),
  };

  return <PanelContext.Provider value={control}>
    <div className="shell">
      <div className="rail">
        <a className="rail-mark" href={hrefs.changes!} title="TermLoop Teams"><span aria-hidden="true">T</span><span className="visually-hidden">TermLoop Teams, overview</span></a>
        <nav aria-label="Areas">
          <ul className="rail-areas">
            {AREAS.map(({ id, label, glyph }) => <li key={id}>
              {hrefs[id] === null
                ? <span className="rail-item" aria-disabled="true" title="Add a Project first"><Glyph name={glyph} />{label}</span>
                : <a className="rail-item" href={hrefs[id]} aria-current={area === id ? "true" : undefined}>
                  <Glyph name={glyph} />{label}
                  {id === "changes" && model?.needsPerson.length ? <span className="status-dot" title={`${model.needsPerson.length} need a person`}><span className="visually-hidden">, {model.needsPerson.length} need a person</span></span> : null}
                </a>}
            </li>)}
          </ul>
        </nav>
        <AccountMenu state={state} account={props.account} />
      </div>
      <aside
        id={PANEL_ID} ref={panelRef} className="panel" hidden={!open} aria-labelledby={`${PANEL_ID}-title`}
        onKeyDown={(event) => { if (narrow && event.key === "Escape") { event.preventDefault(); setDrawerRoute(null); } }}
      >
        <AreaPanel area={area} state={state} route={route} model={model} offers={props.offers} narrow={narrow} workflowProject={workflowProject?.projectId} />
      </aside>
      {narrow && open ? <div className="panel-scrim" onClick={control.toggle} /> : null}
      {props.children}
    </div>
  </PanelContext.Provider>;
}

type PanelProps = Readonly<{ area: Area; state: ProjectionState; route: Route; model: Overview | null; offers: ShellOffers; narrow: boolean; workflowProject: string | undefined }>;

/** What the plus sign at the top of the panel adds, for those who may. */
function panelOffer({ area, route, offers, workflowProject }: PanelProps): Readonly<{ href: string; label: string; current: boolean }> | null {
  switch (area) {
    case "workflow":
      return null;
    case "agents":
      return offers.addAgent && workflowProject ? { href: routeHref({ view: "workflow", projectId: workflowProject, ask: "new-agent" }), label: "New agent", current: false } : null;
    case "runs":
      return offers.giveWork ? { href: routeHref({ view: "newWork" }), label: "Give an agent work", current: route.view === "newWork" } : null;
    default:
      return offers.addProject ? { href: routeHref({ view: "addProject" }), label: "Add project", current: route.view === "addProject" } : null;
  }
}

/** The open area's rows. */
function AreaPanel(props: PanelProps) {
  const { area, state, route, model } = props;
  const title = AREAS.find((value) => value.id === area)!.label;
  const add = panelOffer(props);
  return <>
    <header className="panel-head">
      <h2 id={`${PANEL_ID}-title`}>{title}</h2>
      {add ? <a className="icon-button" href={add.href} aria-label={add.label} title={add.label} aria-current={add.current ? "page" : undefined}><Glyph name="add" /></a> : null}
    </header>
    <nav className="side-nav" aria-label={title}>
      {area === "changes" ? <ChangesRows state={state} route={route} model={model} />
        : area === "workflow" ? <WorkflowRows state={state} route={route} model={model} follow={!props.narrow} />
          : area === "agents" ? <AgentsRows state={state} route={route} />
            : area === "runs" ? <RunsRows state={state} route={route} model={model} />
              : <SettingsRows state={state} route={route} model={model} />}
    </nav>
  </>;
}

type RowsProps = Readonly<{ state: ProjectionState; route: Route; model: Overview | null }>;

function currentProject(route: Route): string | null {
  return "projectId" in route ? route.projectId : null;
}

function ChangesRows({ state, route, model }: RowsProps) {
  const needs = model?.needsPerson.length ?? 0;
  return <>
    <ul className="nav-list">
      <NavRow href={routeHref({ view: "overview" })} glyph="overview" label="Overview" current={route.view === "overview"} count={needs || undefined} countOf="need a person" />
    </ul>
    <h3 className="nav-section">Projects</h3>
    <ProjectRows state={state} model={model}>{(project) => <NavRow
      key={project.projectId} href={routeHref({ view: "board", projectId: project.projectId, attentionOnly: false })} glyph="project" label={project.name}
      current={currentProject(route) === project.projectId && route.view !== "developers"} count={project.changeCount} countOf="open" needs={project.attentionCount}
    >
      {currentProject(route) === project.projectId ? <ul className="nav-list nav-sub">
        <NavRow href={routeHref({ view: "workflow", projectId: project.projectId })} label="Workflow" current={false} />
        <NavRow href={routeHref({ view: "developers", projectId: project.projectId })} label="Developers" current={route.view === "developers"} />
      </ul> : null}
    </NavRow>}</ProjectRows>
  </>;
}

/** The Projects, and under the open one its changes to follow. In a drawer
    they are left out: the page has them above the lines. */
function WorkflowRows({ state, route, model, follow }: RowsProps & Readonly<{ follow: boolean }>) {
  const open = follow && route.view === "workflow" ? state.snapshot?.projects.find((project) => project.project.id === route.projectId) : undefined;
  const steps = new Map(state.snapshot?.projects.map((project) => [project.project.id, project.playbook?.milestones.length ?? 0]));
  return <>
    <h3 className="nav-section">Projects</h3>
    <ProjectRows state={state} model={model}>{(project) => <NavRow
      key={project.projectId} href={routeHref({ view: "workflow", projectId: project.projectId })} glyph="workflow" label={project.name}
      current={currentProject(route) === project.projectId} count={steps.get(project.projectId)} countOf="steps"
    >
      {open?.playbook?.milestones.length && open.project.id === project.projectId ? <FollowChanges key={project.projectId} project={open} taskId={route.view === "workflow" ? route.taskId : undefined} /> : null}
    </NavRow>}</ProjectRows>
  </>;
}

function AgentsRows({ state, route }: Omit<RowsProps, "model">) {
  const agents = state.snapshot?.teamAgents?.agents ?? [];
  return <>
    <ul className="nav-list">
      <NavRow href={routeHref({ view: "teamAgents" })} glyph="people" label="All agents" current={route.view === "teamAgents"} count={state.snapshot?.teamAgents ? agents.length : undefined} />
      {agents.map((agent) => <NavRow key={agent.id} href={routeHref({ view: "teamAgent", agentId: agent.id })} glyph="agent" label={cleanLine(agent.name, 80) || "Unnamed agent"} current={route.view === "teamAgent" && route.agentId === agent.id} />)}
    </ul>
    <h3 className="nav-section">Server</h3>
    <ul className="nav-list">
      <NavRow href={routeHref({ view: "teamTools" })} glyph="outside" label="Outside tools" current={route.view === "teamTools"} />
    </ul>
  </>;
}

function RunsRows({ state, route, model }: RowsProps) {
  const filter = route.view === "runs" ? route.filter : null;
  const only = (key: keyof RunFilter, value: string) => filter !== null && filter[key] === value && Object.keys(filter).length === 1;
  return <>
    <ul className="nav-list">
      <NavRow href={routeHref({ view: "runs", filter: {} })} glyph="list" label="All runs" current={filter !== null && !Object.keys(filter).length} />
      <NavRow href={routeHref({ view: "runs", filter: { result: "running" } })} glyph="clock" label="Running now" current={only("result", "running")} />
    </ul>
    <h3 className="nav-section">Projects</h3>
    <ProjectRows state={state} model={model}>{(project) => <NavRow
      key={project.projectId} href={routeHref({ view: "runs", filter: { projectId: project.projectId } })} glyph="project" label={project.name} current={only("projectId", project.projectId)}
    />}</ProjectRows>
  </>;
}

function SettingsRows({ state, route, model }: RowsProps) {
  return <>
    <h3 className="nav-section">Server</h3>
    <ul className="nav-list">
      <NavRow href={routeHref({ view: "github" })} glyph="pullRequest" label="GitHub" current={route.view === "github"} />
      <NavRow href={routeHref({ view: "teamMembers" })} glyph="person" label="Members" current={route.view === "teamMembers"} />
      <NavRow href={routeHref({ view: "teamRuntimes" })} glyph="runtime" label="Runtimes" current={route.view === "teamRuntimes"} />
    </ul>
    <h3 className="nav-section">Projects</h3>
    <ProjectRows state={state} model={model}>{(project) => <NavRow
      key={project.projectId} href={routeHref({ view: "projectSettings", projectId: project.projectId })} glyph="project" label={project.name} current={currentProject(route) === project.projectId}
    />}</ProjectRows>
  </>;
}

function ProjectRows(props: { state: ProjectionState; model: Overview | null; children: (project: Overview["projects"][number]) => ReactNode }) {
  const projects = props.model?.projects ?? [];
  if (!projects.length) return <p className="nav-empty">{props.state.snapshot ? "No Projects yet" : props.state.phase === "unavailable" ? "Not available" : "Loading…"}</p>;
  return <ul className="nav-list">{projects.map(props.children)}</ul>;
}

/** One row of the panel. `countOf` says, to a screen reader and on hover,
    what the plain number counts; `needs` adds a dot for waiting people. */
function NavRow(props: { href: string; glyph?: GlyphName; label: string; current: boolean; count?: number | undefined; countOf?: string; needs?: number; children?: ReactNode }) {
  const said = props.count === undefined ? "" : `${props.count}${props.countOf ? ` ${props.countOf}` : ""}`;
  return <li>
    <a className="nav-item" href={props.href} aria-current={props.current ? "page" : undefined}>
      {props.glyph ? <Glyph name={props.glyph} /> : null}<span className="nav-label">{props.label}</span>
      {props.needs ? <span className="status-dot" title={`${props.needs} need a person`}><span className="visually-hidden"> {props.needs} need a person,</span></span> : null}
      {props.count === undefined ? null : <span className="nav-count" title={said}>{props.count}{props.countOf ? <span className="visually-hidden"> {props.countOf}</span> : null}</span>}
    </a>
    {props.children}
  </li>;
}
