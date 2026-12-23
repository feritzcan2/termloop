import { Fragment } from "react";
import type { FlowUnmatched } from "../model/flow-changes.js";
import type { FlowMark, FlowTool } from "../model/flow-tools.js";
import type { StepView } from "../model/flow-view.js";
import { UNMATCHED_NEEDS } from "../model/later-pull-request.js";
import { MARK_WORDS, type ChangeMark } from "../model/workflow-proposal.js";
import { routeHref } from "../state/route.js";
import { Mark } from "./FlowMark.js";

/** What the drawing and the list for a phone are both made of. */

const clamped = (lines: number | undefined): React.CSSProperties | undefined => lines === undefined ? undefined : { WebkitLineClamp: lines };

/** What the proposal does to something, in a sign and a word. */
export function MarkWord(props: { mark: ChangeMark }) {
  return <span className={`mark-word is-${props.mark}`}><span aria-hidden="true">{{ added: "+", changed: "~", removed: "−" }[props.mark]}</span>{MARK_WORDS[props.mark]}</span>;
}

/** A name and the few words below it. `titleLines` is what the layout has
    room for; a list needs no limit. */
export function NodeText(props: { title: string; lines: readonly string[]; mark?: ChangeMark | null; titleLines?: number; lineLines?: readonly number[] }) {
  return <span className="flow-text">
    {props.mark ? <MarkWord mark={props.mark} /> : null}
    <strong style={clamped(props.titleLines)}>{props.title}</strong>
    {props.lines.map((line, index) => <Fragment key={index}><span className="visually-hidden">, </span><small style={clamped(props.titleLines === undefined ? undefined : props.lineLines?.[index] ?? 2)}>{line}</small></Fragment>)}
  </span>;
}

export type NodeShape = "start" | "wide" | "small" | "item" | "own";

/** Everything on the flow that opens its details. `outside` are the words of
    a node that has no room for them inside. */
export function Node(props: {
  shape: NodeShape; tone: string; sign: FlowMark; label: string; describedBy?: string; pressed?: boolean; panelId: string; onSelect: () => void;
  mark?: ChangeMark | null; working?: boolean; badge?: number; style?: React.CSSProperties; children?: React.ReactNode; title?: string;
}) {
  const { mark } = props;
  return <button
    type="button" className={`flow-node ${props.shape} tone-${props.tone}${props.pressed ? " selected" : ""}${mark ? ` is-${mark}` : ""}`} style={props.style} title={props.title ?? props.label}
    aria-label={props.label} aria-describedby={props.describedBy} aria-pressed={props.pressed} aria-controls={props.panelId} onClick={props.onSelect}
  >
    <Mark mark={props.sign} />
    {props.children}
    {props.badge ? <span className="flow-badge">{props.badge}</span> : null}
    {props.working ? <span className="flow-working" title="At work now" /> : null}
  </button>;
}

/** Everything a step's node says, in one name. */
export function nodeLabel(view: Pick<StepView, "title" | "lines" | "mark">, working = false): string {
  return [view.title, ...view.lines, ...view.mark ? [MARK_WORDS[view.mark]] : [], ...working ? ["at work now"] : []].join(", ");
}

/** What the drawing says in colour, numbers and circles, for a screen reader. */
export function StepSaid(props: { id: string; view: StepView }) {
  const { view } = props;
  const count = view.here ? ` ${view.here} ${view.here === 1 ? "change" : "changes"} here${view.needs ? `, ${view.needs} ${view.needs === 1 ? "needs" : "need"} you` : ""}.` : "";
  return <p id={props.id} className="visually-hidden">{view.said}{view.tools.length ? ` Uses: ${view.tools.map((tool) => tool.detail).join("; ")}.` : ""}{count}</p>;
}

export function ToolMark(props: { tool: FlowTool }) {
  return props.tool.mark ? <Mark mark={props.tool.mark} /> : <span className="flow-more">{props.tool.name}</span>;
}

/** What a mark that counts others stands for is only its number. */
export const toolWord = (tool: FlowTool) => tool.mark ? tool.name : "more tools";

/** A pull request a person has to place. */
export function Unmatched(props: { pull: FlowUnmatched; projectId: string }) {
  const { pull, projectId } = props;
  const link = (taskId: string, label: string, title?: string) => <a href={routeHref({ view: "change", projectId, taskId })} title={title}>{label}</a>;
  return <p className="flow-unmatched"><span className="status-dot" />{pull.url ? <a href={pull.url} target="_blank" rel="noopener noreferrer nofollow">#{pull.number}</a> : `#${pull.number}`} matches several changes: {pull.changes.map((change, index) => <Fragment key={change.taskId}>{index ? ", " : ""}{link(change.taskId, change.label, change.title)}</Fragment>)}. {UNMATCHED_NEEDS}{pull.ownTaskId ? <> TermLoop follows it as {link(pull.ownTaskId, "a change of its own")}.</> : null}</p>;
}
