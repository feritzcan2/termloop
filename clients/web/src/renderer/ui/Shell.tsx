import { createContext, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { overview, type Overview } from "../model/board-model.js";
import { homeRoute, routeProject, runsRoute } from "../state/project-choice.js";
import type { ProjectionState } from "../state/projection-store.js";
import { routeHref, type Route } from "../state/route.js";
import { markDevelopersSeen, newDevelopers } from "../state/seen-developers.js";
import type { AccountInfo } from "./AccountPanel.js";
import { AccountMenu } from "./AccountMenu.js";
import { useMediaQuery } from "./hooks.js";
import { Glyph, type GlyphName } from "./icons.js";
import { needWords, NeedsDot, ProjectSwitch } from "./ProjectSwitch.js";

/** The rows of the menu. The route decides which one is open. */
export type Place = "overview" | "changes" | "requests" | "workflow" | "developers" | "runs" | "settings" | "agents" | "server";

/** The row a page belongs to; null for one that has none. */
export function placeOf(route: Route): Place | null {
  switch (route.view) {
    case "overview": case "workflow": case "developers": case "requests":
      return route.view;
    case "board": case "change":
      return "changes";
    case "request":
      return "requests";
    case "runs": case "run": case "newWork":
      return "runs";
    case "projectSettings":
      return "settings";
    case "teamAgents": case "teamAgent": case "teamTools": case "teamRuntimes":
      return "agents";
    case "github": case "slack": case "packages": case "teamMembers": case "health": case "docker":
      return "server";
    case "addProject":
      return null;
  }
}

/** Pages below a row's own: the row is marked, but is not the page itself. */
const BELOW: readonly Route["view"][] = ["change", "request", "run", "newWork", "teamAgent", "teamTools", "teamRuntimes"];

type Row = Readonly<{
  place: Place;
  label: string;
  href: string;
  glyph: GlyphName;
  /** Left out of the bar at the bottom of a phone. */
  inMenuOnly?: true;
  /** The words say what the number counts, to a screen reader and on hover. */
  count?: Readonly<{ value: number; words: string }> | undefined;
  needs?: number;
  /** People who came since an admin last looked; shown instead of the count. */
  added?: number;
  /** What is wrong there. */
  warning?: string;
}>;

/** What there is to see of the chosen Project, or of all of them. */
function projectRows(state: ProjectionState, model: Overview | null, projectId: string | null, settingUp: boolean, addedDevelopers: number): readonly Row[] {
  const runs: Row = { place: "runs", label: "Runs", href: routeHref(runsRoute(projectId)), glyph: "list" };
  if (projectId === null) {
    const needs = model?.needsPerson.length ?? 0;
    return [{ place: "overview", label: settingUp ? "Set up TermLoop" : "Overview", href: routeHref({ view: "overview" }), glyph: "overview", count: needs ? { value: needs, words: needWords(needs) } : undefined }, runs];
  }
  const project = model?.projects.find((value) => value.projectId === projectId);
  const developers = state.snapshot?.projects.find((value) => value.project.id === projectId)?.developers;
  return [
    { place: "changes", label: "Changes", href: routeHref(homeRoute(projectId)), glyph: "pullRequest", count: project && { value: project.changeCount, words: `${project.changeCount} open` }, needs: project?.attentionCount ?? 0 },
    { place: "requests", label: "Requests", href: routeHref({ view: "requests", projectId }), glyph: "comment" },
    { place: "workflow", label: "Workflow", href: routeHref({ view: "workflow", projectId }), glyph: "workflow" },
    { place: "developers", label: "Developers", href: routeHref({ view: "developers", projectId }), glyph: "people", count: developers?.onlyEnabled ? { value: developers.developers.length, words: `${developers.developers.length} opened a pull request` } : undefined, added: addedDevelopers },
    runs,
    { place: "settings", label: "Project settings", href: routeHref({ view: "projectSettings", projectId }), glyph: "settings", inMenuOnly: true },
  ];
}

type ServerTab = Readonly<{ label: string; href: string; current: boolean; /** What is wrong there, or null. */ warning: string | null }>;

/** The pages about the server, as tabs of one. Packages is for admins,
    and Docker is there once it is known, which it never is to a viewer. */
function serverTabs(route: Route, docker: string | null | undefined, packages: boolean): readonly ServerTab[] {
  const tab = (label: string, view: "github" | "slack" | "packages" | "teamMembers" | "health" | "docker", warning: string | null = null): ServerTab => ({ label, href: routeHref({ view }), current: route.view === view, warning });
  return [tab("GitHub", "github"), tab("Slack", "slack"), ...packages ? [tab("Packages", "packages")] : [], tab("Members", "teamMembers"), tab("Health", "health"), ...docker === undefined ? [] : [tab("Docker", "docker", docker)]];
}

/** What all Projects share. The server's row leads to what is wrong there. */
function sharedRows(tabs: readonly ServerTab[]): readonly Row[] {
  const wrong = tabs.find((tab) => tab.warning);
  return [
    { place: "agents", label: "Agents", href: routeHref({ view: "teamAgents" }), glyph: "agent" },
    { place: "server", label: "Server", href: (wrong ?? tabs[0]!).href, glyph: "server", ...(wrong ? { warning: wrong.warning! } : {}) },
  ];
}

type MenuControl = Readonly<{
  open: boolean;
  /** On a phone the button stands beside the switch, not on the page. */
  narrow: boolean;
  toggle: () => void;
  /** What is wrong with the server, said on the button while the menu is hidden. */
  warning: string | null;
  /** The Project the page is about, while the switch that says it is hidden. */
  project: Readonly<{ label: string; href: string }> | null;
  /** On a page about the server, all of those pages. */
  tabs: readonly ServerTab[] | null;
}>;
const MenuContext = createContext<MenuControl | null>(null);
const MENU_ID = "main-menu";
const MENU_KEY = "termloop-teams.panel";

/** Below this width the menu is a drawer over the page (see shell.css). */
const NARROW = "(max-width: 820px)";

function ToggleButton({ control }: { control: MenuControl }) {
  const warning = control.open ? null : control.warning;
  const label = control.open ? "Hide the menu" : `Show the menu${warning ? `: ${warning}` : ""}`;
  return <button type="button" className="icon-button menu-toggle" aria-label={label} title={label} aria-expanded={control.open} aria-controls={MENU_ID} onClick={control.toggle}>
    <Glyph name="panel" />{warning ? <span className="status-dot" /> : null}
  </button>;
}

/** The start of every page's top bar: shows or hides the menu, and names the
    Project while it is hidden. Outside the shell there is none. */
export function MenuToggle() {
  const control = useContext(MenuContext);
  if (!control || control.narrow) return null;
  return <>
    <ToggleButton control={control} />
    {control.project ? <a className="page-project" href={control.project.href} title={control.project.label}>{control.project.label}</a> : null}
  </>;
}

/** The pages about the server, on each of them in place of its name. */
export function useServerTabs(): ReactNode {
  const tabs = useContext(MenuContext)?.tabs;
  return tabs ? <nav className="tabs" aria-label="Server">
    {tabs.map((tab) => <a key={tab.href} href={tab.href} aria-current={tab.current ? "page" : undefined} title={tab.warning ?? undefined}>{tab.label}{tab.warning ? <span className="status-dot"><span className="visually-hidden">: {tab.warning}</span></span> : null}</a>)}
  </nav> : null;
}

function readOpen(): boolean {
  try {
    return window.localStorage.getItem(MENU_KEY) !== "closed";
  } catch {
    return true;
  }
}

/** The menu with the Project switch at its top, and the page beside it. */
export function Shell(props: { state: ProjectionState; route: Route; /** The chosen Project, or null for all. */ projectId: string | null; account: AccountInfo | undefined; /** What is wrong with Docker, or null for nothing; absent for a viewer and while it is not known. */ docker?: string | null | undefined; /** Its passwords for packages can be seen. */ packages?: boolean; canAddProject: boolean; children: ReactNode }) {
  const { state, route, projectId } = props;
  const model = useMemo(() => state.snapshot ? overview(state.snapshot) : null, [state.snapshot]);
  const narrow = useMediaQuery(NARROW);
  const [menuOpen, setMenuOpen] = useState(readOpen);
  // The drawer belongs to the page it was opened on, so navigating closes it.
  const routeKey = routeHref(route);
  const [drawerRoute, setDrawerRoute] = useState<string | null>(null);
  if (drawerRoute !== null && drawerRoute !== routeKey) setDrawerRoute(null);
  const open = narrow ? drawerRoute === routeKey : menuOpen;
  const menuRef = useRef<HTMLElement>(null);
  const barRef = useRef<HTMLDivElement>(null);
  useEffect(() => { if (narrow && open) menuRef.current?.querySelector<HTMLElement>("a")?.focus(); }, [narrow, open]);

  const chosenName = routeProject(route) === projectId ? model?.projects.find((project) => project.projectId === projectId)?.name : undefined;
  const place = placeOf(route);
  const tabs = useMemo(() => serverTabs(route, props.docker, props.packages === true), [route, props.docker]);
  const control = useMemo<MenuControl>(() => ({
    open,
    narrow,
    tabs: place === "server" ? tabs : null,
    warning: props.docker ?? null,
    toggle: () => {
      if (narrow) { setDrawerRoute(open ? null : routeKey); return; }
      setMenuOpen(!open);
      try {
        window.localStorage.setItem(MENU_KEY, open ? "closed" : "open");
      } catch {
        // Storage can be unavailable (private mode); the choice then lasts the visit.
      }
    },
    project: open || chosenName === undefined ? null : { label: chosenName, href: routeHref(homeRoute(projectId)) },
  }), [open, narrow, routeKey, chosenName, projectId, props.docker, place, tabs]);

  const developers = props.canAddProject ? state.snapshot?.projects.find((value) => value.project.id === projectId)?.developers : undefined;
  const looking = place === "developers";
  const addedDevelopers = useMemo(() => looking || !developers ? 0 : newDevelopers(developers).size, [looking, developers]);
  useEffect(() => { if (looking && developers) markDevelopersSeen(developers); }, [looking, developers]);
  const rows = projectRows(state, model, projectId, props.canAddProject && model?.projects.length === 0, addedDevelopers);
  const current = (row: Row) => row.place !== place ? undefined : BELOW.includes(route.view) ? "true" as const : "page" as const;
  const projectSwitch = model
    ? <ProjectSwitch model={model} chosen={projectId} route={route} canAdd={props.canAddProject} touch={narrow} />
    : <p className="project-switch switch-none">{state.phase === "unavailable" ? "Not available" : "Loading…"}</p>;
  const account = <AccountMenu state={state} account={props.account} />;
  return <MenuContext.Provider value={control}>
    <div className="shell">
      {narrow ? <div className="top-bar" ref={barRef}><ToggleButton control={control} />{projectSwitch}{account}</div> : null}
      <aside
        id={MENU_ID} ref={menuRef} className="menu" hidden={!open} aria-label="Menu"
        onKeyDown={(event) => {
          if (!narrow || event.key !== "Escape") return;
          event.preventDefault();
          setDrawerRoute(null);
          barRef.current?.querySelector<HTMLElement>(".menu-toggle")?.focus();
        }}
      >
        {narrow ? null : projectSwitch}
        <nav className="side-nav" aria-label="Pages">
          <ul className="nav-list">{rows.map((row) => <NavRow key={row.place} row={row} current={current(row)} />)}</ul>
          <h2 className="visually-hidden">For all Projects</h2>
          <ul className="nav-list nav-shared">{sharedRows(tabs).map((row) => <NavRow key={row.place} row={row} current={current(row)} />)}</ul>
        </nav>
        {narrow ? null : account}
      </aside>
      {narrow && open ? <div className="menu-scrim" onClick={control.toggle} /> : null}
      {props.children}
      {narrow ? <nav className="bottom-bar" aria-label="Main pages">
        {rows.filter((row) => !row.inMenuOnly).map((row) => <a key={row.place} href={row.href} aria-current={current(row)}><Glyph name={row.glyph} />{row.label}<NeedsDot count={row.needs ?? 0} />{row.added ? <AddedBadge count={row.added} /> : null}</a>)}
      </nav> : null}
    </div>
  </MenuContext.Provider>;
}

function NavRow({ row, current }: { row: Row; current: "page" | "true" | undefined }) {
  return <li><a className="nav-item" href={row.href} aria-current={current}>
    <Glyph name={row.glyph} />
    <span className="nav-label">{row.label}</span>
    <NeedsDot count={row.needs ?? 0} />
    {row.warning ? <span className="status-dot" title={row.warning}><span className="visually-hidden">: {row.warning}</span></span> : null}
    {row.added ? <AddedBadge count={row.added} /> : row.count ? <span className="nav-count" title={row.count.words}><span aria-hidden="true">{row.count.value}</span><span className="visually-hidden">, {row.count.words}</span></span> : null}
  </a></li>;
}

function AddedBadge({ count }: { count: number }) {
  const words = `${count} new`;
  return <span className="nav-added" title={words}><span aria-hidden="true">{count}</span><span className="visually-hidden">, {words}</span></span>;
}
