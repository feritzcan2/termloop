import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import type { Overview } from "../model/board-model.js";
import { switchHref } from "../state/project-choice.js";
import { routeHref, type Route } from "../state/route.js";
import { useCloseOutside } from "./hooks.js";
import { nameColor } from "./FlowMark.js";
import { Glyph } from "./icons.js";

/** Fewer than this are found by looking. */
const SEARCHED = 8;

export const ALL_PROJECTS = "All projects";

/** "3 need a person" */
export function needWords(count: number, who = "a person"): string {
  return `${count} ${count === 1 ? "needs" : "need"} ${who}`;
}

/** A dot for changes that wait for a person, and in words how many. */
export function NeedsDot(props: { count: number; where?: string }) {
  if (!props.count) return null;
  const words = `${needWords(props.count)}${props.where ?? ""}`;
  return <span className="status-dot" title={words}><span className="visually-hidden">, {words}</span></span>;
}

/** Chooses the Project everything above "Server" in the menu is about. Each
    choice is a link to the page it opens. */
export function ProjectSwitch(props: { model: Overview; chosen: string | null; route: Route; canAdd: boolean; /** Without a keyboard, searching waits for a tap. */ touch: boolean }) {
  const { model, chosen, route } = props;
  const { projects } = model;
  const [open, setOpen] = useState(false);
  const [search, setSearch] = useState("");
  const rootRef = useRef<HTMLDivElement>(null);
  const buttonRef = useRef<HTMLButtonElement>(null);
  const menuId = useId();
  useCloseOutside(rootRef, open, () => setOpen(false));
  useEffect(() => {
    if (!open) return;
    const current = rootRef.current?.querySelector<HTMLElement>('[aria-current="true"]');
    current?.scrollIntoView?.({ block: "nearest" });
    const field = props.touch ? null : rootRef.current?.querySelector<HTMLElement>("input");
    (field ?? current ?? rootRef.current?.querySelector<HTMLElement>("a"))?.focus();
  }, [open]);

  const show = () => { setSearch(""); setOpen(true); };
  const close = () => { setOpen(false); buttonRef.current?.focus(); };
  const onKeyDown = (event: KeyboardEvent) => {
    if (!open) {
      if (event.key === "ArrowDown") { event.preventDefault(); show(); }
      return;
    }
    // The dashboard's own Escape would walk up a page.
    if (event.key === "Escape") { event.preventDefault(); close(); return; }
    const stops = [...rootRef.current!.querySelectorAll<HTMLElement>("input, a")];
    const at = stops.indexOf(document.activeElement as HTMLElement);
    const inSearch = document.activeElement instanceof HTMLInputElement;
    const next = event.key === "ArrowDown" ? (at + 1) % stops.length
      : event.key === "ArrowUp" ? (at <= 0 ? stops.length : at) - 1
        : event.key === "Home" && !inSearch ? 0
          : event.key === "End" && !inSearch ? stops.length - 1 : null;
    if (next === null) return;
    event.preventDefault();
    stops[next]?.focus();
  };

  const name = projects.find((project) => project.projectId === chosen)?.name ?? ALL_PROJECTS;
  const elsewhere = chosen === null ? 0 : projects.reduce((sum, project) => sum + (project.projectId === chosen ? 0 : project.attentionCount), 0);
  const words = search.trim().toLowerCase();
  const shown = projects.filter((project) => project.name.toLowerCase().includes(words));
  const needs = model.needsPerson.length;
  return <div className="project-switch" ref={rootRef} onKeyDown={onKeyDown}>
    <button ref={buttonRef} type="button" className="switch-button" aria-expanded={open} aria-controls={open ? menuId : undefined} title={name} onClick={() => open ? close() : show()}>
      <ProjectMark name={chosen === null ? null : name} />
      <span className="visually-hidden">Project: </span><span className="nav-label">{name}</span>
      <NeedsDot count={elsewhere} where=" in other Projects" />
      <Glyph name="chevron" />
    </button>
    {open ? <div id={menuId} className="switch-menu" role="group" aria-label="Choose a Project">
      {projects.length >= SEARCHED ? <input type="search" className="setup-select" aria-label="Find a Project" placeholder="Find a Project" value={search} onChange={(event) => setSearch(event.target.value)} /> : null}
      <ul className="nav-list">
        {words ? null : <Choice href={switchHref(route, null)} name={ALL_PROJECTS} all current={chosen === null} onChoose={close}>
          {needs ? <span className="hot-count">{needWords(needs, "you")}</span> : null}
        </Choice>}
        {shown.map((project) => <Choice key={project.projectId} href={switchHref(route, project.projectId)} name={project.name} current={project.projectId === chosen} onChoose={close}>
          <NeedsDot count={project.attentionCount} />
        </Choice>)}
      </ul>
      {shown.length || !words ? null : <p className="nav-empty" role="status">No Project matches</p>}
      {props.canAdd ? <a className="nav-item switch-add" href={routeHref({ view: "addProject" })} onClick={close}><Glyph name="add" /><span className="nav-label">Add project</span></a> : null}
    </div> : null}
  </div>;
}

/** A Project's first letter, or the sign for all of them. */
function ProjectMark({ name }: { name: string | null }) {
  return <span className={`project-mark${name === null ? "" : ` ${nameColor(name)}`}`} aria-hidden="true">{name === null ? <Glyph name="overview" /> : [...name.trim()][0]?.toLocaleUpperCase("en") ?? "?"}</span>;
}

function Choice(props: { href: string; name: string; all?: boolean; current: boolean; onChoose: () => void; children?: React.ReactNode }) {
  return <li><a className="nav-item" href={props.href} aria-current={props.current ? "true" : undefined} onClick={props.onChoose}>
    <ProjectMark name={props.all ? null : props.name} />
    <span className="nav-label" title={props.name}>{props.name}</span>
    {props.children}
    <span className="switch-tick">{props.current ? <Glyph name="tick" /> : null}</span>
  </a></li>;
}
