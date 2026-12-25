import type { PlaybookMilestoneDto } from "@termloop/contract/current";
import { Fragment, useId, type ReactNode } from "react";
import { isAct, type ActRef } from "../model/action-details.js";
import type { ChangeView } from "../model/change-model.js";
import { sentWords } from "../model/developer-message.js";
import type { Reach } from "../model/agent-reach.js";
import type { SideAction } from "../model/flow-actions.js";
import type { FlowTool } from "../model/flow-tools.js";
import type { FlowChanges } from "../model/flow-changes.js";
import { actionKey, actionPart, countedParts, type AnswerPart, type CardAnswer, type Counted, type LineCounts } from "../model/line-changes.js";
import { stepLearning } from "../model/step-learning.js";
import type { CardView, ExitWords, LineRow } from "../model/line-view.js";
import { Face, Mark, ProgramMark } from "./FlowMark.js";
import { MarkWord } from "./FlowParts.js";
import { Glyph, StatusIcon, type StatusTone } from "./icons.js";
import { TrialLine } from "./StepLearning.js";

/** The cards of a workflow's lines, and the words a way ends in. */

export type LinesProps = Readonly<{
  rows: readonly LineRow[];
  label: string;
  /** The change to follow, or null for all of them. */
  change: ChangeView | null;
  counts: LineCounts;
  flow: FlowChanges | null;
  selected: string | null;
  startOpen: boolean;
  panelId: string;
  onSelect: (stepId: string) => void;
  /** The card behind an answer that is open, and what opens one. */
  selectedAct: (ActRef & Readonly<{ stepId: string }>) | null;
  onAct: (stepId: string, act: ActRef) => void;
  /** Opens the changes behind one number of a step. */
  onCounted: (stepId: string, key: Counted) => void;
  /** Opens the messages an action sent after one answer of a step. */
  onSent: (stepId: string, answer: SideAction["answer"]) => void;
  onStart: () => void;
  /** Writes the start of a request; null for someone who may only look. */
  onAdd: ((request: string) => void) | null;
  /** Turns off the trial of a step's agent. Null for someone who may only
      look; absent on a proposal, which has none yet. */
  onTrialOff?: ((stepId: string, act: ActRef | null) => Promise<string | null>) | null;
  /** Opens the choice of the pull request to run its trial with. */
  onChooseTrial: (stepId: string, act: ActRef | null) => void;
  now: number;
}>;

/** Pointing at a step from a card or a way that names it. `found` is the one
    just gone to. */
export type Pointing = Readonly<{ id: string | null; found: string | null; point: (id: string | null) => void; go: (id: string) => void }>;

export function Part(props: { part: AnswerPart }) {
  return <span className={props.part.tone ? `says-${props.part.tone}` : undefined}>{props.part.text}</span>;
}

export function Card(props: LinesProps & Readonly<{ card: CardView; /** Null for all changes. */ answer: CardAnswer | null; pointing: Pointing }>) {
  const { card, answer } = props;
  const id = useId();
  const { step, mark } = card;
  const selected = props.selected === step.id;
  const counts = answer ? undefined : props.counts.steps.get(step.id);
  const parts = countedParts(counts);
  const failed = parts.find(({ key }) => key === "unchecked");
  const answers = parts.filter((part) => part !== failed);
  const busy = answer ? [] : props.flow?.at.get(step.id)?.filter((value) => value.tone === "busy") ?? [];
  const told = answer ? answer.parts.length > 0 : parts.length > 0;
  return <article className={`line-card${selected ? " selected" : ""}${props.pointing.id === step.id ? " pointed" : ""}${props.pointing.found === step.id ? " found" : ""}${mark ? ` is-${mark}` : ""}${counts?.unchecked ? " asks" : busy.length ? " live" : ""}`} aria-labelledby={`${id}-title`}>
    {mark ? <MarkWord mark={mark} /> : null}
    <h4><button type="button" id={`${id}-title`} className="stretched" data-step={step.id} aria-pressed={selected} aria-controls={props.panelId} aria-describedby={`${id}-who ${id}-said${told ? ` ${id}-answer` : ""}`} onClick={() => props.onSelect(step.id)}>{card.title}</button></h4>
    <p className="line-who" id={`${id}-who`}><Face kind={card.face} name={card.who} /><span>{card.who}<Uses tools={card.tools} beside={card.who} /></span><ProgramMark provider={card.provider} /></p>
    <Reaches reach={card.reach} />
    <Trial {...props} step={step} act={null} name={card.title} onOpen={() => props.onSelect(step.id)} />
    <p id={`${id}-said`} className="visually-hidden">{card.said}</p>
    {parts.length ? <div className="line-answer" id={`${id}-answer`}>
      {answers.length ? <ul className="line-counts">{answers.filter(({ key }) => key !== "waiting").map(({ key, count, word, tone }) => <li key={key}><button type="button" className={tone ? `says-${tone}` : undefined} onClick={() => props.onCounted(step.id, key)}><strong>{count}</strong> {word}</button></li>)}</ul> : null}
      {answers.length ? <span className="line-bar" aria-hidden="true">{answers.map(({ key, count }) => <span key={key} className={`is-${key}`} style={{ flexGrow: count }} />)}</span> : null}
      {failed ? <p className="line-error"><StatusIcon tone="error" /><span><button type="button" onClick={() => props.onCounted(step.id, "unchecked")}>{failed.count} {failed.word}</button>{counts?.cause ? `: ${counts.cause}` : null}</span></p> : null}
      {/* No answer, so it stands apart from the yes and the no. */}
      {counts?.waiting ? <p className="line-later"><Glyph name="again" /><button type="button" onClick={() => props.onCounted(step.id, "waiting")}>{counts.waiting} not yet</button><span>, asked again</span></p> : null}
      {busy.length ? <p className="line-live"><span className="live-dot" />{busy.slice(0, 2).map((value) => `${value.text} ${value.label}`).join(", ")}{busy.length > 2 ? `, ${busy.length - 2} more` : ""}</p> : null}
    </div> : null}
    {answer?.parts.length ? <div className="line-answer" id={`${id}-answer`}>
      <p><StatusIcon tone={answerTone(answer)} />{answer.parts.map((part, index) => <Fragment key={index}>{index ? ", " : ""}<Part part={part} /></Fragment>)}</p>
      {answer.reason ? <p className="line-reason">{answer.reason}</p> : null}
    </div> : null}
  </article>;
}

function answerTone({ yes, parts }: CardAnswer): StatusTone {
  if (yes) return "passed";
  const tone = parts.find((part) => part.tone)?.tone;
  return tone === "no" ? "blocked" : tone === "ask" ? "waiting" : tone === "run" ? "evaluating" : tone === "error" ? "error" : parts[0]!.text === "No" ? "notRecorded" : "pending";
}

/** The outside services an agent holds, by name. One that is already named
    `beside` it is not named again. */
function Uses(props: { tools: readonly FlowTool[]; beside: string }) {
  const tools = props.tools.filter((tool) => !props.beside.toLowerCase().includes(tool.name.toLowerCase()));
  return tools.length ? <>, uses {tools.map((tool, index) => <span key={index} className="line-tool" title={tool.detail}>{index ? ", " : ""}{tool.mark && tool.mark !== "service" ? <Mark mark={tool.mark} /> : null}{tool.mark ? tool.name : `${tool.name} more`}</span>)}</> : null;
}

/** How far its agent gets with the code, at the same place on every card. */
function Reaches({ reach }: { reach: Reach | null }) {
  return reach ? <p className="line-under line-reach" title={reach.detail}><Glyph name={reach.glyph} />{reach.text}</p> : null;
}

/** Where its agent stands with its first run. One change says nothing of it. */
function Trial(props: LinesProps & Readonly<{ step: Pick<PlaybookMilestoneDto, "id" | "trials">; act: ActRef | null; name: string; onOpen: () => void }>) {
  const { step, act, onTrialOff } = props;
  if (onTrialOff === undefined || props.change) return null;
  return <TrialLine learning={stepLearning(step, act)} name={props.name} onOff={onTrialOff && (() => onTrialOff(step.id, act))} onChoose={() => props.onChooseTrial(step.id, act)} onOpen={props.onOpen} />;
}

const FIXER: ActRef = { kind: "fixer", answer: "no" };

function actOpen({ selectedAct, stepId }: Pick<LinesProps, "selectedAct"> & Readonly<{ stepId: string }>, act: ActRef): boolean {
  return selectedAct?.stepId === stepId && isAct(selectedAct, act);
}

/** What its fixer does after a no, and where that leads when it fails. */
export function FixerCard(props: LinesProps & Readonly<{ stepId: string; exit: ExitWords; pointing: Pointing }>) {
  const { exit } = props;
  const fixer = exit.fixer!;
  return <article className={`line-card line-act${actOpen(props, FIXER) ? " selected" : ""}`}>
    <h4><button type="button" className="stretched line-act-name" aria-pressed={actOpen(props, FIXER)} aria-controls={props.panelId} onClick={() => props.onAct(props.stepId, FIXER)}>{fixer.job}</button></h4>
    <p className="line-who"><Face kind="named" name={fixer.name} /><span>{fixer.name}</span><ProgramMark provider={fixer.provider} /></p>
    <Reaches reach={fixer.reach} />
    <p className="line-exit"><Leads exit={exit} pointing={props.pointing} /></p>
  </article>;
}

/** Where a way ends, in words. */
export function Leads({ exit, pointing }: { exit: ExitWords; pointing: Pointing }) {
  const { to } = exit;
  return <>
    {exit.text.charAt(0).toUpperCase() + exit.text.slice(1)}
    {to ? <> <StepLink to={to.id} pointing={pointing}>{to.title}</StepLink></> : null}
    {exit.fresh ? <> <MarkWord mark="changed" /></> : null}
  </>;
}

/** Goes to a step wherever it is drawn. */
function StepLink(props: { to: string; pointing: Pointing; children: ReactNode }) {
  const { to, pointing } = props;
  return <button
    type="button" onMouseEnter={() => pointing.point(to)} onMouseLeave={() => pointing.point(null)} onFocus={() => pointing.point(to)} onBlur={() => pointing.point(null)}
    onClick={(event) => { event.stopPropagation(); pointing.go(to); }}
  >{props.children}</button>;
}

/** Who does it, the same as on a step. */
function ActMark({ action }: { action: SideAction }) {
  return action.kind === "comment" ? <span className="face plain"><Glyph name="comment" /></span> : <Face kind={action.who === "Default agent" ? "agent" : "named"} name={action.who} />;
}

/** What is done after an answer: a card like a step's, without a yes or no of
    its own. */
export function Act(props: LinesProps & Readonly<{ stepId: string; action: SideAction; pointing: Pointing }>) {
  const { stepId, action, change } = props;
  const step = props.rows.flatMap((row) => row.cards).find((card) => card.step.id === stepId)?.step;
  const run = change?.steps.find((value) => value.milestoneId === stepId)?.actions.find((value) => value.kind === action.kind && value.answer === action.answer);
  const came: readonly AnswerPart[] = !change ? props.counts.actions.get(actionKey(stepId, action)) ?? []
    : run ? [{ ...actionPart(run.tone), text: run.pullRequest?.short ?? (run.sentTo && sentWords(run.sentTo)) ?? `${run.label}${run.pullRequests.length ? `, opened ${run.pullRequests.map(({ number }) => `#${number}`).join(", ")}` : ""}` }] : [];
  const who = action.who || "TermLoop";
  const open = actOpen(props, action);
  return <article className={`line-card line-act${open ? " selected" : ""}${action.mark ? ` is-${action.mark}` : ""}`}>
    {action.mark ? <MarkWord mark={action.mark} /> : null}
    <h4><button type="button" className="stretched line-act-name" aria-pressed={open} aria-controls={props.panelId} onClick={() => props.onAct(stepId, { kind: action.kind, answer: action.answer })}>{action.title}</button></h4>
    <p className="line-who"><ActMark action={action} /><span>{who}{action.effect ? `, ${action.effect}` : ""}<Uses tools={action.tools} beside={who} /></span><ProgramMark provider={action.provider} /></p>
    <Reaches reach={action.reach} />
    {step ? <Trial {...props} step={step} act={{ kind: action.kind, answer: action.answer }} name={action.title} onOpen={() => props.onAct(stepId, { kind: action.kind, answer: action.answer })} /> : null}
    {action.continues ? <p className="line-under"><Glyph name="returns" /><StepLink to={action.continues.id} pointing={props.pointing}>{action.continues.text}</StepLink></p> : null}
    {action.recipient ? <p className="line-under" title={action.recipientTitle ?? undefined}>{action.recipient}</p> : null}
    {came.length ? <p className="line-act-state">{came.map((part, index) => <Fragment key={index}>{index ? ", " : ""}{part.sent ? <button type="button" onClick={() => props.onSent(stepId, action.answer)}>{part.text}</button> : <Part part={part} />}</Fragment>)}</p> : null}
  </article>;
}
