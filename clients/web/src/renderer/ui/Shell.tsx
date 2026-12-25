import { createContext, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { activeWork, runningCounts } from "../model/active-work.js";
import { missingFor, needWords, NO_MARKS, type AttentionMarks, type AttentionNotes, type Need } from "../model/attention.js";
import { overview, type Overview } from "../model/board-model.js";
import { homeRoute, routeProject, runsRoute } from "../state/project-choice.js";
import type { ProjectionState } from "../state/projection-store.js";
import { routeHref, type Route } from "../state/route.js";
import { markDevelopersSeen, newDevelopers } from "../state/seen-developers.js";
import type { AccountInfo } from "./AccountPanel.js";
import { AccountMenu } from "./AccountMenu.js";
import { useMediaQuery } from "./hooks.js";
import { Glyph, type GlyphName } from "./icons.js";
import { MenuStatus, useCalm } from "./MenuStatus.js";
import { NeedsDot, ProjectSwitch } from "./ProjectSwitch.js";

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
  /** What a person has to do there. */
  needs?: string | null | undefined;
  /** People who came since an admin last looked; shown instead of the count. */
  added?: number;
}>;

/** What there is to see of the chosen Project, or of all of them. */
function projectRows(state: ProjectionState, model: Overview | null, projectId: string | null, settingUp: boolean, addedDevelopers: number, marks: AttentionMarks): readonly Row[] {
  const runs: Row = { place: "runs", label: "Runs", href: routeHref(runsRoute(projectId)), glyph: "list" };
  if (projectId === null) {
    const needs = model?.needsPerson.length ?? 0;
    return [{ place: "overview", label: settingUp ? "Set up TermLoop" : "Overview", href: routeHref({ view: "overview" }), glyph: "overview", count: needs ? { value: needs, words: needWords(needs) } : undefined }, runs];
  }
  const project = model?.projects.find((value) => value.projectId === projectId);
  const developers = state.snapshot?.projects.find((value) => value.project.id === projectId)?.developers;
  const needs = marks.projects.get(projectId);
  return [
    { place: "changes", label: "Changes", href: routeHref(homeRoute(projectId)), glyph: "pullRequest", count: project && { value: project.changeCount, words: `${project.changeCount} open` }, needs: project?.attentionCount ? needWords(project.attentionCount) : null },
    { place: "requests", label: "Requests", href: routeHref({ view: "requests", projectId }), glyph: "comment", needs: needs?.requests?.words },
    { place: "workflow", label: "Workflow", href: routeHref({ view: "workflow", projectId }), glyph: "workflow" },
    { place: "developers", label: "Developers", href: routeHref({ view: "developers", projectId }), glyph: "people", count: developers?.onlyEnabled ? { value: developers.developers.length, words: `${developers.developers.length} opened a pull request` } : undefined, added: addedDevelopers, needs: needs?.developers },
    runs,
    { place: "settings", label: "Project settings", href: routeHref({ view: "projectSettings", projectId }), glyph: "settings", inMenuOnly: true, needs: needs?.settings },
  ];
}

type ServerTab = Readonly<{ label: string; href: string; current: boolean; /** What is wrong there, or null. */ warning: string | null }>;

/** The pages about the server, as tabs of one. Packages is for admins,
    and Docker is there once it is known, which it never is to a viewer. */
function serverTabs(route: Route, docker: string | null | undefined, packages: boolean, marks: AttentionMarks): readonly ServerTab[] {
  const tab = (label: string, view: "github" | "slack" | "packages" | "teamMembers" | "health" | "docker", warning: string | null = null): ServerTab => ({ label, href: routeHref({ view }), current: route.view === view, warning });
  return [tab("GitHub", "github", marks.github), tab("Slack", "slack", marks.slack), ...packages ? [tab("Packages", "packages", marks.packages)] : [], tab("Members", "teamMembers"), tab("Health", "health"), ...docker === undefined ? [] : [tab("Docker", "docker", docker)]];
}

/** What all Projects share. The server's row leads to what is wrong there. */
function sharedRows(tabs: readonly ServerTab[], marks: AttentionMarks): readonly Row[] {
  const wrong = tabs.filter((tab) => tab.warning);
  return [
    { place: "agents", label: "Agents", href: routeHref({ view: "teamAgents" }), glyph: "agent", needs: marks.agents },
    { place: "server", label: "Server", href: (wrong[0] ?? tabs[0]!).href, glyph: "server", needs: wrong.map(({ warning }) => warning).join(", ") },
  ];
}

type MenuControl = Readonly<{
  open: boolean;
  /** On a phone the button stands beside the switch, not on the page. */
  narrow: boolean;
  toggle: () => void;
  /** What waits for a person on the pages only the menu leads to, said on the
      button while it is hidden. */
  warning: string | null;
  /** What goes on, likewise. */
  active: string | null;
  /** The Project the page is about, while the switch that says it is hidden. */
  project: Readonly<{ label: string; href: string }> | null;
  /** On a page about the server, all of those pages. */
  tabs: readonly ServerTab[] | null;
  /** What is wrong with an agent program. */
  agents: string | null;
}>;
const MenuContext = createContext<MenuControl | null>(null);
const MENU_ID = "main-menu";
const MENU_KEY = "termloop-teams.panel";

/** Below this width the menu is a drawer over the page (see shell.css). */
const NARROW = "(max-width: 820px)";

function ToggleButton({ control }: { control: MenuControl }) {
  const warning = control.open ? null : control.warning;
  const active = control.open ? null : control.active;
  const label = control.open ? "Hide the menu" : `Show the menu${warning || active ? `: ${[warning, active].filter(Boolean).join(". ")}` : ""}`;
  return <button type="button" className="icon-button menu-toggle" aria-label={label} title={label} aria-expanded={control.open} aria-controls={MENU_ID} onClick={control.toggle}>
    <Glyph name="panel" />{warning ? <span className="status-dot" /> : active ? <span className="status-dot at-work" /> : null}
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

/** On the way to the Runtimes page. */
export function RuntimesMark(): ReactNode {
  return <NeedsDot words={useContext(MenuContext)?.agents} />;
}

/** The pages about the server, on each of them in place of its name. */
export function useServerTabs(): ReactNode {
  const tabs = useContext(MenuContext)?.tabs;
  return tabs ? <nav className="tabs" aria-label="Server">
    {tabs.map((tab) => <a key={tab.href} href={tab.href} aria-current={tab.current ? "page" : undefined} title={tab.warning ?? undefined}>{tab.label}<NeedsDot words={tab.warning} /></a>)}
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
export function Shell(props: { state: ProjectionState; route: Route; /** The chosen Project, or null for all. */ projectId: string | null; account: AccountInfo | undefined; /** What is wrong with Docker, or null for nothing; absent for a viewer and while it is not known. */ docker?: string | null | undefined; /** Its passwords for packages can be seen. */ packages?: boolean; /** What else waits for a person. */ marks?: AttentionMarks; /** What the marks are made of, and what goes on. */ notes?: AttentionNotes; now?: number; canAddProject: boolean; children: ReactNode }) {
  const { state, route, projectId, marks = NO_MARKS, notes, now = 0 } = props;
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
  const tabs = useMemo(() => serverTabs(route, props.docker, props.packages === true, marks), [route, props.docker, props.packages, marks]);
  const developers = props.canAddProject ? state.snapshot?.projects.find((value) => value.project.id === projectId)?.developers : undefined;
  const looking = place === "developers";
  const addedDevelopers = useMemo(() => looking || !developers ? 0 : newDevelopers(developers).size, [looking, developers]);
  useEffect(() => { if (looking && developers) markDevelopersSeen(developers); }, [looking, developers]);
  const rows = projectRows(state, model, projectId, props.canAddProject && model?.projects.length === 0, addedDevelopers, marks);
  const shared = sharedRows(tabs, marks);
  const hidden = [...rows, ...shared].filter((row) => row.needs && (!narrow || row.inMenuOnly || shared.includes(row))).map((row) => `${row.label}: ${row.needs}`).join(". ");
  const running = useMemo(() => notes ? runningCounts(notes) : new Map<string, number>(), [notes]);
  const work = useCalm(useMemo(() => notes && projectId !== null ? activeWork(projectId, notes) : [], [notes, projectId]));
  const everywhere = [...running.values()].reduce((sum, count) => sum + count, 0);
  const active = projectId !== null ? work : everywhere ? [{ key: "all", words: `${everywhere} ${everywhere === 1 ? "agent" : "agents"} working`, title: "", href: routeHref(runsRoute(null)), waits: false, since: null }] : [];
  const activeWords = active.map(({ words }) => words).join(". ") || null;
  const missing = useMemo(() => notes ? missingFor(projectId, marks, notes) : [], [projectId, marks, notes]);
  const control = useMemo<MenuControl>(() => ({
    open,
    narrow,
    tabs: place === "server" ? tabs : null,
    agents: marks.agents,
    warning: hidden || null,
    active: activeWords,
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
  }), [open, narrow, routeKey, chosenName, projectId, hidden, activeWords, place, tabs, marks]);

  const current = (row: Row) => row.place !== place ? undefined : BELOW.includes(route.view) ? "true" as const : "page" as const;
  const rest = useMemo(() => new Map([...marks.projects].flatMap(([id, { requests, settings, developers }]): [string, Need][] => requests || settings || developers ? [[id, { count: (requests?.count ?? 0) + (settings ? 1 : 0) + (developers ? 1 : 0), words: [requests?.words, settings, developers].filter(Boolean).join(", ") }]] : [])), [marks]);
  const projectSwitch = model
    ? <ProjectSwitch model={model} chosen={projectId} route={route} canAdd={props.canAddProject} rest={rest} running={running} touch={narrow} />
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
          <MenuStatus active={active} runsHref={routeHref(runsRoute(projectId))} missing={missing} now={now} />
          <h2 className="visually-hidden">For all Projects</h2>
          <ul className="nav-list nav-shared">{shared.map((row) => <NavRow key={row.place} row={row} current={current(row)} />)}</ul>
        </nav>
        {narrow ? null : account}
      </aside>
      {narrow && open ? <div className="menu-scrim" onClick={control.toggle} /> : null}
      {props.children}
      {narrow ? <nav className="bottom-bar" aria-label="Main pages">
        {rows.filter((row) => !row.inMenuOnly).map((row) => <a key={row.place} href={row.href} aria-current={current(row)}><Glyph name={row.glyph} />{row.label}<NeedsDot words={row.needs} />{row.added ? <AddedBadge count={row.added} /> : null}</a>)}
      </nav> : null}
    </div>
  </MenuContext.Provider>;
}

function NavRow({ row, current }: { row: Row; current: "page" | "true" | undefined }) {
  return <li><a className="nav-item" href={row.href} aria-current={current}>
    <Glyph name={row.glyph} />
    <span className="nav-label">{row.label}</span>
    <NeedsDot words={row.needs} />
    {row.added ? <AddedBadge count={row.added} /> : row.count ? <span className="nav-count" title={row.count.words}><span aria-hidden="true">{row.count.value}</span><span className="visually-hidden">, {row.count.words}</span></span> : null}
  </a></li>;
}

function AddedBadge({ count }: { count: number }) {
  const words = `${count} new`;
  return <span className="nav-added" title={words}><span aria-hidden="true">{count}</span><span className="visually-hidden">, {words}</span></span>;
}
