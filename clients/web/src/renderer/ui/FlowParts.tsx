import { Fragment } from "react";
import type { FlowUnmatched } from "../model/flow-changes.js";
import type { FlowTool } from "../model/flow-tools.js";
import { UNMATCHED_NEEDS } from "../model/later-pull-request.js";
import { MARK_WORDS, type ChangeMark } from "../model/workflow-proposal.js";
import { routeHref } from "../state/route.js";
import { Mark } from "./FlowMark.js";

/** What the proposal does to something, in a sign and a word. */
export function MarkWord(props: { mark: ChangeMark }) {
  return <span className={`mark-word is-${props.mark}`}><span aria-hidden="true">{{ added: "+", changed: "~", removed: "−" }[props.mark]}</span>{MARK_WORDS[props.mark]}</span>;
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
