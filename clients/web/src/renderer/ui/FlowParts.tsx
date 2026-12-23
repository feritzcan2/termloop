import { Fragment, useId } from "react";
import { stepKind } from "../model/change-model.js";
import type { FlowUnmatched } from "../model/flow-changes.js";
import type { StepView } from "../model/flow-view.js";
import { UNMATCHED_NEEDS } from "../model/later-pull-request.js";
import { countWords, releaseWords, type NoWords, type SideAction } from "../model/flow-words.js";
import { MARK_WORDS, type ChangeMark } from "../model/workflow-proposal.js";
import { stepName } from "../model/workflow-exits.js";
import { routeHref } from "../state/route.js";
import { Glyph } from "./icons.js";
import { KindMark } from "./StepKind.js";

/** What the drawing and the list for a phone are both made of. Only names
    and results stand here; the step's panel says the rest. */

type Placing = Readonly<{ style?: React.CSSProperties }>;
type Picking = Readonly<{ panelId: string; onSelect: () => void }>;

const clamped = (lines: number | undefined) => lines === undefined ? undefined : { WebkitLineClamp: lines };

/** What the proposal does to a step, in a sign and a word. */
export function MarkWord(props: { mark: ChangeMark }) {
  return <span className={`mark-word is-${props.mark}`}><span aria-hidden="true">{{ added: "+", changed: "~", removed: "−" }[props.mark]}</span>{MARK_WORDS[props.mark]}</span>;
}

/** How many changes stand at a step, each number a link to exactly those. */
function Counts(props: { view: StepView; projectId: string; word: "here" | "waiting" }) {
  const { view, projectId } = props;
  if (!view.here) return null;
  const words = countWords(view.here, view.needs, props.word);
  const href = (attentionOnly: boolean) => routeHref({ view: "board", projectId, attentionOnly, layout: "list", step: view.step.id });
  const at = <span className="visually-hidden"> at {stepName(view.step)}</span>;
  return <p className="flow-count"><a href={href(false)}>{words.here}{at}</a>{words.needs ? <a className="needs" href={href(true)}>{words.needs}{at}</a> : null}</p>;
}

function Foot(props: { view: StepView; projectId: string; word: "here" | "waiting" }) {
  const { view, projectId } = props;
  if (!view.here) return null;
  return <div className="flow-foot">
    <Counts view={view} projectId={projectId} word={props.word} />
    {view.rows.length ? <ul className="flow-rows">{view.rows.map((change) => {
      const needs = change.tone === "needs";
      return <li key={change.taskId}><a className={`flow-change ${change.tone}`} href={routeHref({ view: "change", projectId, taskId: change.taskId })} title={`${change.title}\n${change.text}`}>
        <span className="status-dot" /><span className="flow-change-id">{change.label}</span> <span className="visually-hidden">{change.title}. {needs ? "Needs you, " : ""}</span>{change.short ?? change.text}
      </a></li>;
    })}</ul> : null}
  </div>;
}

export function StepCard(props: { view: StepView; projectId: string; titleLines?: number; compact?: boolean; working: boolean } & Picking & Placing) {
  const { view } = props;
  const id = useId();
  const mark = <KindMark kind={stepKind(view.step)} working={props.working} />;
  return <article className={`flow-card${view.selected ? " selected" : ""}${view.mark ? ` is-${view.mark}` : ""}${props.compact ? " compact" : ""}`} style={props.style}>
    <div className="flow-card-head">
      {props.compact ? null : mark}
      <div>
        {view.mark ? <MarkWord mark={view.mark} /> : null}
        <h3><button type="button" className="flow-open stretched" style={clamped(props.titleLines)} title={view.title} aria-pressed={view.selected} aria-controls={props.panelId} aria-describedby={id} onClick={props.onSelect}>{view.title}</button></h3>
        <p className="flow-by" title={view.answerer}>{props.compact ? mark : null}<span>{view.answerer}</span>{props.working ? <span className="visually-hidden">, at work now</span> : null}</p>
      </div>
    </div>
    <p id={id} className="visually-hidden">{view.said}</p>
    <Foot view={view} projectId={props.projectId} word="here" />
  </article>;
}

/** The later pull request of a change. Comparing it is built in, and no step
    to change or remove: it opens the merge it belongs to. */
export function CheckCard(props: { view: StepView; projectId: string; titleLines?: number; working: boolean } & Picking & Placing) {
  const { view } = props;
  if (!view.check) return null;
  return <article className={`flow-card flow-check compact${view.selected ? " belongs" : ""}`} style={props.style}>
    <div className="flow-card-head"><div>
      <h3><button type="button" className="flow-open stretched" style={clamped(props.titleLines)} aria-controls={props.panelId} onClick={props.onSelect}>{view.check.title}<span className="visually-hidden">. Part of {stepName(view.step)}</span></button></h3>
      <p className="flow-by"><KindMark kind="deterministic" working={props.working} /><span>{view.check.detail}</span>{props.working ? <span className="visually-hidden">, at work now</span> : null}</p>
    </div></div>
    <Foot view={view} projectId={props.projectId} word="waiting" />
  </article>;
}

/** Where a change comes onto a branch: the mark on its line, and the name of
    the step that waits for it. The mark stands at `node`. */
export function Station(props: { view: StepView; tone: string; titleLines?: number; node?: React.CSSProperties; label?: React.CSSProperties } & Picking & Placing) {
  const { view } = props;
  const id = useId();
  // A phone has no lane beside it that would name the branch.
  const named = view.branch !== null && view.title.includes(view.branch);
  return <>
    <button type="button" className={`flow-station tone-${props.tone}${view.selected ? " selected" : ""}${view.mark ? ` is-${view.mark}` : ""}`} style={props.style} title={view.branch === null || named ? view.title : `${view.title}\n${view.branch}`} aria-pressed={view.selected} aria-controls={props.panelId} aria-describedby={id} onClick={props.onSelect}>
      <span className="flow-node" style={props.node} />
      <span className="flow-station-name" style={props.label}>{view.mark ? <MarkWord mark={view.mark} /> : null}<span className="flow-station-title" style={clamped(props.titleLines)}>{view.title}</span>{props.node || named ? null : <span className="flow-station-branch">{view.branch}</span>}</span>
    </button>
    <p id={id} className="visually-hidden">{view.said}</p>
  </>;
}

/** What waits for a merge, and what will bring it there. */
export function Waiting(props: { view: StepView; projectId: string } & Placing) {
  const { view, projectId } = props;
  return <div className="flow-wait" style={props.style}>
    {view.check ? null : <Counts view={view} projectId={projectId} word="waiting" />}
    {view.releases.map((release) => {
      const { title, detail } = releaseWords(release);
      return <div key={release.number} className="flow-release">
        <p>{release.url ? <a href={release.url} title={release.title} target="_blank" rel="noopener noreferrer nofollow">{title}</a> : title}</p>
        <p className="flow-release-detail">{detail}</p>
      </div>;
    })}
  </div>;
}

/** Something a step does beside the way. It opens its step, whose panel has
    all of it. */
export function ActionNode(props: { action: SideAction; view: StepView; titleLines?: number; detailLines?: number } & Picking & Placing) {
  const { action, view } = props;
  return <button type="button" className={`flow-action${action.mark ? ` is-${action.mark}` : ""}`} style={props.style} title={`${action.title}\n${action.detail}`} aria-controls={props.panelId} onClick={props.onSelect}>
    <span className="flow-tile" aria-hidden="true"><Glyph name={action.kind === "comment" ? "comment" : action.kind === "pullRequest" ? "pullRequest" : "send"} /></span>
    <span className="flow-action-text">
      {action.mark ? <MarkWord mark={action.mark} /> : null}
      <strong style={clamped(props.titleLines)}>{action.title}</strong><span className="visually-hidden">. </span>
      <span className="flow-action-by" style={clamped(props.detailLines)}>{action.detail}</span>
      <span className="visually-hidden">. After a {action.answer} at {stepName(view.step)}. The change {action.waits ? "waits until it is merged" : "does not wait for it"}.</span>
    </span>
  </button>;
}

/** What follows a no. Its step says the same to a screen reader. */
export function NoLabel(props: { no: NoWords; fresh: boolean; lines?: number } & Placing) {
  return <p className={`flow-no${props.fresh ? " fresh" : ""}`} style={{ ...props.style, ...clamped(props.lines) }} title={props.no.label} aria-hidden="true">{props.no.word ? <><span className="no">{props.no.word}</span> </> : null}{props.no.label}</p>;
}

export function DoneMark(props: { count: number | null; projectId: string } & Placing) {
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
