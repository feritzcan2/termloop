import { useEffect, useId, useRef, useState } from "react";
import type { ChangeView } from "../model/change-model.js";
import { formatAgo } from "../model/duration.js";
import type { FlowRelease } from "../model/flow-changes.js";
import { changeAnswer, lineNote, type AnswerPart, type CardAnswer, type StepCounts } from "../model/line-changes.js";
import { lineTree } from "../model/line-tree.js";
import type { LineRow } from "../model/line-view.js";
import { lineRequest } from "../model/workflow-lines.js";
import { routeHref } from "../state/route.js";
import { MarkWord } from "./FlowParts.js";
import { Glyph } from "./icons.js";
import { Part, type LinesProps, type Pointing } from "./WorkflowCards.js";
import { WorkflowTree } from "./WorkflowTree.js";

/** How long a step stays marked after going to it. */
const FOUND_MS = 2_000;

/** The workflow, one row for each line: what starts it, then its steps as a
    tree that runs to the right. */
export function WorkflowLines(props: LinesProps) {
  const [pointed, setPointed] = useState<string | null>(null);
  const [found, setFound] = useState<string | null>(null);
  const root = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (found === null) return;
    const timer = setTimeout(() => setFound(null), FOUND_MS);
    return () => clearTimeout(timer);
  }, [found]);
  const pointing: Pointing = {
    id: pointed, point: setPointed, found,
    go: (id) => {
      const target = [...root.current?.querySelectorAll<HTMLElement>("[data-step]") ?? []].find((value) => value.dataset.step === id);
      if (!target) return;
      const still = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
      (target.closest(".line-card") ?? target).scrollIntoView?.({ block: "nearest", inline: "nearest", behavior: still ? "auto" : "smooth" });
      target.focus({ preventScroll: true });
      setFound(id);
    },
  };
  /** The details open beside the lines and take some of their width. */
  const keepInView = (event: React.MouseEvent) => {
    const card = (event.target as Element).closest(".line-card");
    if (card) requestAnimationFrame(() => card.scrollIntoView?.({ block: "nearest", inline: "nearest" }));
  };
  return <div className="lines" role="group" aria-label={props.label} ref={root} onClick={keepInView}>
    {props.rows.map((row, at) => <Line key={row.line.key} row={row} at={at} pointing={pointing} {...props} />)}
  </div>;
}

function Line(props: LinesProps & Readonly<{ row: LineRow; at: number; pointing: Pointing }>) {
  const { row, at, change, pointing } = props;
  const { line, event } = row;
  const id = useId();
  const state = change?.lines.find((value) => value.line.key === line.key);
  const started = !change || state !== undefined && state.state !== "notStarted";
  const followed = started && state?.state !== "notFollowed";
  const standing = (stepId: string) => props.flow?.at.get(stepId)?.find((value) => value.taskId === change?.taskId)?.text;
  const answerOf = (stepId: string): CardAnswer | null => change && changeAnswer(change, stepId, standing(stepId));
  const releases = change || line.branch === null ? [] : props.flow?.releases.get(line.branch) ?? [];
  return <section className={`line ${line.start === null ? "opens" : "merges"}${started ? "" : " off"}`} aria-labelledby={id}>
    <div className="line-event">
      <h3 id={id}><Glyph name={line.start === null ? "pullRequest" : "branch"} /><button
        type="button" data-step={line.start ?? undefined} aria-controls={props.panelId} aria-describedby={`${id}-said`}
        aria-pressed={line.start === null ? props.startOpen : props.selected === line.start} onClick={() => line.start === null ? props.onStart() : props.onSelect(line.start)}
      >{line.name}</button></h3>
      {event?.mark ? <MarkWord mark={event.mark} /> : null}
      <p id={`${id}-said`} className="visually-hidden">Starts when {line.event}. {event?.said}</p>
      {line.detail ? <p>{line.detail}</p> : null}
      {state && change ? <Since note={lineNote(change, state, line.start === null ? undefined : standing(line.start))} at={state.state === "notStarted" ? null : state.startedAtEpochMs} now={props.now} />
        : <Reached count={props.counts.reached[at] ?? 0} off={props.counts.off[at] ?? 0} ahead={line.start === null ? undefined : props.counts.steps.get(line.start)} />}
      {releases.map((release) => <p key={release.number}>{carried(release)}</p>)}
    </div>
    <div className="line-scroll">
      <WorkflowTree {...props} branches={lineTree(row)} answerOf={answerOf} followed={followed} empty={<p className="line-empty">{props.onAdd ? <button type="button" onClick={() => props.onAdd!(lineRequest(line))}>Add a step<span className="visually-hidden"> once {line.event}</span></button> : "No steps"}</p>} />
    </div>
  </section>;
}

/** When the line started for one change, and what no card says about it. */
function Since(props: { note: AnswerPart | null; at: number | null; now: number }) {
  const { note, at } = props;
  const ago = at === null ? null : formatAgo(at, props.now);
  return note || ago ? <p>{note ? <Part part={note} /> : null}{note && ago ? ", " : null}{ago}</p> : null;
}

/** How many changes the line started for, and how many are about to. */
function Reached(props: { count: number; /** More whose developer is off. */ off: number; ahead: StepCounts | undefined }) {
  const { count, off, ahead } = props;
  const asks = ahead ? ahead.no + ahead.needs + ahead.unchecked : 0;
  const waits = ahead ? asks + ahead.waiting + ahead.checking + ahead.fixing : 0;
  return <>
    <p>{count ? `${count} ${count === 1 ? "change" : "changes"}${off ? `, ${off} more off` : ""}` : off ? `${off} off` : "No change yet"}</p>
    {waits ? <p>{waits} {waits === 1 ? "waits" : "wait"} for it{asks ? <>, <Part part={{ text: `${asks} ${asks === 1 ? "needs" : "need"} you`, tone: "ask" }} /></> : null}</p> : null}
  </>;
}

/** What an open release pull request brings, in few words; the details name
    every change. */
function carried({ number, draft, complete, carries, unlisted }: FlowRelease): string {
  const count = carries.length + unlisted;
  return `Release PR #${number}: ${draft ? "draft, " : ""}${complete ? "" : "at least "}${count} ${count === 1 ? "change" : "changes"}, ${carries.filter((change) => change.ready).length} ready`;
}

/** Above the rows: which change they tell about. */
export function FollowedChange(props: { change: ChangeView; note: string | null }) {
  const { change } = props;
  const pr = change.pullRequest;
  return <div className="lines-head">
    <h3><a href={routeHref({ view: "change", projectId: change.projectId, taskId: change.taskId })}>{change.title}</a></h3>
    {pr ? pr.url ? <a className="quiet" href={pr.url} target="_blank" rel="noopener noreferrer nofollow">#{pr.number}</a> : <span className="quiet">#{pr.number}</span> : null}
    <a className="button quiet small" href={routeHref({ view: "workflow", projectId: change.projectId })}>Show all changes</a>
    {props.note ? <p>{props.note}</p> : null}
  </div>;
}
