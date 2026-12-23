import { useMemo, useState } from "react";
import { changesToFollow, needsYou } from "../model/line-changes.js";
import { OFF_WORDS } from "../model/off-change.js";
import { routeHref } from "../state/route.js";
import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";
import { LineStates } from "./LineStates.js";

const SHOWN = 30;
/** Fewer than this are found by looking. */
const SEARCHED = 6;

/** The changes of a Project, one of which can be followed on every line of
    its workflow. The choice is the page's address. */
export function FollowChanges(props: { project: TeamsProjectSnapshot; taskId: string | undefined; onChoose?: () => void }) {
  const { project, taskId } = props;
  const [search, setSearch] = useState("");
  const [shown, setShown] = useState(SHOWN);
  const kind = project.playbook?.changePath ?? null;
  const all = useMemo(() => changesToFollow(project, { kind }, ""), [project, kind]);
  const found = useMemo(() => search.trim() ? changesToFollow(project, { kind }, search) : all, [project, kind, search, all]);
  // The one that is followed is never behind "show more".
  const chosen = found.findIndex(({ change }) => change.taskId === taskId);
  const listed = [...found.slice(0, shown), ...chosen >= shown ? [found[chosen]!] : []];
  const href = (id?: string) => routeHref({ view: "workflow", projectId: project.project.id, ...(id === undefined ? {} : { taskId: id }) });
  return <div className="follow">
    {all.length > SEARCHED ? <input
      type="search" className="follow-search" aria-label="Find a change" placeholder="Find a change" value={search}
      onChange={(event) => { setSearch(event.target.value); setShown(SHOWN); }}
      onKeyDown={(event) => { if (event.key === "Escape" && search) { event.preventDefault(); event.stopPropagation(); setSearch(""); } }}
    /> : null}
    <ul className="follow-list" aria-label="Changes to follow">
      <li><a className="follow-item all" href={href()} aria-current={taskId === undefined ? "true" : undefined} onClick={props.onChoose}><span className="follow-title">All changes</span><span className="nav-count">{all.length}<span className="visually-hidden"> open</span></span></a></li>
      {listed.map(({ change, label }) => <li key={change.taskId}>
        <a className="follow-item" href={href(change.taskId)} aria-current={change.taskId === taskId ? "true" : undefined} onClick={props.onChoose} title={change.title}>
          <span className="follow-title">{label === change.title ? change.title : <><span className="follow-label">{label}</span> {change.title}</>}</span>
          {needsYou(change) ? <span className={change.lines.some((line) => line.needs) ? undefined : "status-dot"}><span className="visually-hidden">Needs a person. </span></span> : null}
          {change.off ? <span className="line-states">{OFF_WORDS}</span> : <LineStates lines={change.lines} />}
        </a>
      </li>)}
    </ul>
    {all.length === 0 ? <p className="nav-empty">No open changes yet</p> : found.length === 0 ? <p className="nav-empty" role="status">No change matches</p> : null}
    {found.length > shown ? <button type="button" className="button quiet small follow-more" onClick={() => setShown((count) => count + SHOWN)}>Show more, {found.length - shown} left</button> : null}
  </div>;
}

/** The same above the lines, where no panel stands beside them. */
export function ChangePicker(props: { project: TeamsProjectSnapshot; taskId: string | undefined; /** One is, and its name stands below. */ following: boolean }) {
  const [open, setOpen] = useState(false);
  return <details className="change-picker" open={open} onToggle={(event) => setOpen(event.currentTarget.open)} onKeyDown={(event) => { if (event.key === "Escape" && open && !event.defaultPrevented) { event.preventDefault(); setOpen(false); } }}>
    <summary>{props.following ? "Choose another change" : <><span className="quiet">Following</span> <strong>All changes</strong></>}</summary>
    <FollowChanges project={props.project} taskId={props.taskId} onChoose={() => setOpen(false)} />
  </details>;
}
