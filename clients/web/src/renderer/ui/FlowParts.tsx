import { Fragment, useId } from "react";
import type { PlaybookMilestoneDto } from "@termloop/contract/current";
import { stepKind } from "../model/change-model.js";
import type { FlowChange, FlowRelease, FlowUnmatched } from "../model/flow-changes.js";
import { UNMATCHED_NEEDS } from "../model/later-pull-request.js";
import type { NoWords } from "../model/flow-words.js";
import { MARK_WORDS, type ChangeMark } from "../model/workflow-proposal.js";
import { ACTS } from "../model/workflow-actions.js";
import { stepName } from "../model/workflow-exits.js";
import { routeHref } from "../state/route.js";
import { Glyph } from "./icons.js";
import { KindMark } from "./StepKind.js";

/** What the drawing and the list for a phone are both made of. */

/** Everything the page says about one step. The words are made once, so the
    layout counts the same lines that are shown. */
export type StepView = Readonly<{
  step: PlaybookMilestoneDto;
  mark: ChangeMark | null;
  selected: boolean;
  /** For a screen reader: who answers, and where yes and no lead. */
  said: string;
  answerer: string;
  title: string;
  notes: readonly string[];
  no: NoWords | null;
  /** The part of a merge that is on its later pull request. */
  check: Readonly<{ title: string; notes: readonly string[] }> | null;
  freshNo: boolean;
  /** Whether a yes goes on along the line. */
  onward: boolean;
  rows: readonly FlowChange[];
  chips: readonly FlowChange[];
  more: number;
  releases: readonly FlowRelease[];
}>;

const RELEASE_ROWS = 5;

const clamped = (lines: number | undefined) => lines === undefined ? undefined : { WebkitLineClamp: lines };

/** What the proposal does to a step, in a sign and a word. */
export function MarkWord(props: { mark: ChangeMark }) {
  return <span className={`mark-word is-${props.mark}`}><span aria-hidden="true">{{ added: "+", changed: "~", removed: "−" }[props.mark]}</span>{MARK_WORDS[props.mark]}</span>;
}

/** One line of a card or box; what an agent does outside TermLoop is a chip
    of its own, apart from the one who answers. */
function Line(props: { text: string; lines: number | undefined; className?: string }) {
  return ACTS.test(props.text)
    ? <p title={props.text} className="flow-acts"><Glyph name="outside" /><span style={clamped(props.lines)}>{props.text}</span></p>
    : <p title={props.text} className={props.className} style={clamped(props.lines)}>{props.text}</p>;
}

type Fitted = Readonly<{ titleLines?: number; noteLines?: readonly number[]; rowLines?: readonly number[] }>;

export function StepCard(props: { view: StepView; fitted?: Fitted; compact?: boolean; working: boolean; panelId: string; onSelect: () => void; style?: React.CSSProperties }) {
  const { view, fitted } = props;
  const id = useId();
  const mark = <KindMark kind={stepKind(view.step)} working={props.working} />;
  return <article className={`flow-card${view.selected ? " selected" : ""}${view.mark ? ` is-${view.mark}` : ""}${props.compact ? " compact" : ""}`} style={props.style}>
    <div className="flow-card-head">
      {props.compact ? null : mark}
      <div>
        {view.mark ? <MarkWord mark={view.mark} /> : null}
        <h3><button type="button" className="flow-open stretched" style={clamped(fitted?.titleLines)} title={view.title} aria-pressed={view.selected} aria-controls={props.panelId} aria-describedby={id} onClick={props.onSelect}>{view.title}</button></h3>
        <p className="flow-by" title={view.answerer}>{props.compact ? mark : null}<span>{view.answerer}</span>{props.working ? <span className="visually-hidden">, at work now</span> : null}</p>
      </div>
    </div>
    {view.notes.length ? <div className="flow-notes">{view.notes.map((note, index) => <Line key={note} text={note} lines={fitted?.noteLines?.[index]} />)}</div> : null}
    <p id={id} className="visually-hidden">{view.said}</p>
  </article>;
}

/** The mark where a change comes onto a branch: the step that waits for it. */
export function MergeButton(props: { view: StepView; tone: string; panelId: string; onSelect: () => void; style?: React.CSSProperties }) {
  const { view } = props;
  const id = useId();
  return <>
    <button type="button" className={`flow-merge tone-${props.tone}${view.selected ? " selected" : ""}${view.mark ? ` is-${view.mark}` : ""}`} style={props.style} title={`${stepName(view.step)}\n${view.title}`} aria-pressed={view.selected} aria-controls={props.panelId} aria-describedby={id} onClick={props.onSelect}>
      <span className="visually-hidden">{stepName(view.step)}</span>
    </button>
    <p id={id} className="visually-hidden">{view.said}</p>
  </>;
}

/** What a merge waits for, and the changes that wait. */
export function MergeWords(props: { view: StepView; projectId: string; fitted?: Fitted; style?: React.CSSProperties }) {
  const { view, projectId, fitted } = props;
  return <div className={`flow-beside${view.mark ? ` is-${view.mark}` : ""}`} style={props.style}>
    {view.mark ? <MarkWord mark={view.mark} /> : null}
    <p className="flow-beside-title" title={view.title} style={clamped(fitted?.titleLines)}>{view.title}</p>
    {view.notes.map((note, index) => <Line key={note} text={note} className="flow-beside-note" lines={fitted?.noteLines?.[index]} />)}
    {view.releases.map((release) => <ReleaseCard key={release.number} release={release} projectId={projectId} />)}
    {view.chips.length ? <ul className="flow-chips" aria-label="Waiting">{view.chips.map((change) => <li key={change.taskId}><a href={routeHref({ view: "change", projectId, taskId: change.taskId })} title={`${change.title}\n${change.text}`}>{change.label}<span className="visually-hidden">, {change.title}, {change.text}</span></a></li>)}</ul> : null}
    {view.check ? null : <ChangeRows view={view} projectId={projectId} {...(fitted?.rowLines ? { lineCounts: fitted.rowLines } : {})} />}
  </div>;
}

/** Whether a later pull request is the same change. Built in: it opens the
    step it belongs to, and is no step to change or remove. */
export function CheckCard(props: { view: StepView; fitted?: Fitted; style?: React.CSSProperties }) {
  const { view: { check, step }, fitted } = props;
  if (!check) return null;
  return <div className="flow-check" role="note" aria-label={`Built in, part of ${stepName(step)}`} style={props.style}>
    <p className="flow-check-title" title={check.title} style={clamped(fitted?.titleLines)}>{check.title}</p>
    <p className="flow-by"><span>Built in, not a step</span></p>
    <div className="flow-notes">{check.notes.map((note, index) => <Line key={note} text={note} lines={fitted?.noteLines?.[index]} />)}</div>
  </div>;
}

function ReleaseCard(props: { release: FlowRelease; projectId: string }) {
  const { release, projectId } = props;
  const shown = release.carries.slice(0, RELEASE_ROWS);
  const hidden = release.carries.length - shown.length + release.unlisted;
  return <section className="flow-release" aria-label={`Release pull request ${release.number}`}>
    <h4>{release.url ? <a href={release.url} title={release.title} target="_blank" rel="noopener noreferrer nofollow">Release PR #{release.number}</a> : `Release PR #${release.number}`}{release.draft ? <span className="draft-tag">Draft</span> : null}</h4>
    <ul>
      {shown.map((change) => <li key={change.taskId}><a href={routeHref({ view: "change", projectId, taskId: change.taskId })} title={change.title}>{change.label}<span className="visually-hidden">, {change.title}</span></a><span className={change.ready ? "ready" : undefined}>{change.ready ? "ready" : "not tested yet"}</span></li>)}
      {hidden ? <li className="quiet">{hidden} more</li> : null}
      {release.complete ? null : <li className="quiet" title="Some changes could not be checked yet, so it may carry more.">Some not checked yet</li>}
    </ul>
  </section>;
}

export function releaseLines(release: FlowRelease): number {
  return Math.min(release.carries.length, RELEASE_ROWS) + (release.carries.length > RELEASE_ROWS || release.unlisted ? 1 : 0) + (release.complete ? 0 : 1);
}

export function ChangeRows(props: { view: StepView; projectId: string; lineCounts?: readonly number[]; style?: React.CSSProperties }) {
  const { view, projectId } = props;
  if (!view.rows.length && !view.more) return null;
  return <ul className="flow-rows" style={props.style} aria-label={`Changes at ${stepName(view.step)}`}>
    {view.rows.map((change, index) => <li key={change.taskId}><a className={`flow-change ${change.tone}`} href={routeHref({ view: "change", projectId, taskId: change.taskId })} title={`${change.title}\n${change.text}`}>
      <span className="status-dot" /><span className="flow-change-text" style={clamped(props.lineCounts?.[index])}><span className="flow-change-id">{change.label}</span> <span className="visually-hidden">{change.title}. </span>{change.text}</span>
    </a></li>)}
    {view.more ? <li><a className="flow-more" href={routeHref({ view: "board", projectId, attentionOnly: false, layout: "list", step: view.step.id })}>{view.more} more</a></li> : null}
  </ul>;
}

export function NoBox(props: { no: NoWords; fresh: boolean; lineCounts?: readonly number[]; style?: React.CSSProperties }) {
  return <div className={`flow-no${props.no.stops ? " stops" : ""}${props.fresh ? " fresh" : ""}`} style={props.style} aria-hidden="true">
    {props.no.lines.map((line, index) => <Line key={line} text={line} lines={props.lineCounts?.[index]} />)}
  </div>;
}

export function DoneMark(props: { count: number | null; projectId: string; style?: React.CSSProperties }) {
  return <div className="flow-done" style={props.style}>
    <span className="flow-done-mark" aria-hidden="true"><Glyph name="tick" /></span>
    <strong>Done</strong>
    {props.count ? <a href={routeHref({ view: "board", projectId: props.projectId, attentionOnly: false, layout: "list" })}>{props.count}<span className="visually-hidden"> {props.count === 1 ? "change" : "changes"}</span></a> : null}
  </div>;
}

/** A pull request a person has to place. */
export function Unmatched(props: { pull: FlowUnmatched; projectId: string }) {
  const { pull, projectId } = props;
  const link = (taskId: string, label: string, title?: string) => <a href={routeHref({ view: "change", projectId, taskId })} title={title}>{label}</a>;
  return <p className="flow-unmatched"><span className="status-dot" />{pull.url ? <a href={pull.url} target="_blank" rel="noopener noreferrer nofollow">#{pull.number}</a> : `#${pull.number}`} matches several changes: {pull.changes.map((change, index) => <Fragment key={change.taskId}>{index ? ", " : ""}{link(change.taskId, change.label, change.title)}</Fragment>)}. {UNMATCHED_NEEDS}{pull.ownTaskId ? <> TermLoop follows it as {link(pull.ownTaskId, "a change of its own")}.</> : null}</p>;
}
