import { useId, useRef, useState } from "react";
import type { ChangeView } from "../model/change-model.js";
import { formatAgo } from "../model/duration.js";
import type { SideAction } from "../model/flow-actions.js";
import type { FlowChanges, FlowRelease } from "../model/flow-changes.js";
import { changeAnswer, countedAnswer, type CardAnswer, type LineCounts } from "../model/line-changes.js";
import type { CardView, ExitWords, LineRow } from "../model/line-view.js";
import { lineEvent, lineRequest } from "../model/workflow-lines.js";
import { addRequest } from "../model/flow-words.js";
import { routeHref } from "../state/route.js";
import { Mark } from "./FlowMark.js";
import { MarkWord, ToolMark, toolWord } from "./FlowParts.js";
import { Glyph, StatusIcon } from "./icons.js";

export type LinesProps = Readonly<{
  rows: readonly LineRow[];
  label: string;
  /** The change to follow, or null for all of them. */
  change: ChangeView | null;
  counts: LineCounts;
  flow: FlowChanges | null;
  /** Steps with an agent at work now. */
  working: ReadonlySet<string>;
  selected: string | null;
  startOpen: boolean;
  panelId: string;
  onSelect: (stepId: string) => void;
  onStart: () => void;
  /** Writes the start of a request; null for someone who may only look. */
  onAdd: ((request: string) => void) | null;
  now: number;
}>;

/** Pointing at a step from a "no" of another one. */
type Pointing = Readonly<{ id: string | null; point: (id: string | null) => void; go: (id: string) => void }>;

/** The workflow, one row for each line: what starts it, its steps from left
    to right, and its end. */
export function WorkflowLines(props: LinesProps) {
  const [pointed, setPointed] = useState<string | null>(null);
  const root = useRef<HTMLDivElement>(null);
  const pointing: Pointing = {
    id: pointed, point: setPointed,
    go: (id) => {
      const target = [...root.current?.querySelectorAll<HTMLElement>("[data-step]") ?? []].find((value) => value.dataset.step === id);
      target?.scrollIntoView?.({ block: "nearest" });
      target?.focus();
    },
  };
  return <div className="lines" role="group" aria-label={props.label} ref={root}>
    {props.rows.map((row, at) => <Line key={row.line.key} row={row} at={at} pointing={pointing} {...props} />)}
  </div>;
}

function Line(props: LinesProps & Readonly<{ row: LineRow; at: number; pointing: Pointing }>) {
  const { row, at, change, pointing } = props;
  const { line, event, cards } = row;
  const id = useId();
  const state = change?.lines.find((value) => value.line.key === line.key);
  const started = !change || state !== undefined && state.state !== "notStarted";
  const reached = props.counts.reached[at] ?? 0;
  const needs = props.counts.needs[at] ?? 0;
  const answerOf = (card: CardView): CardAnswer => change ? changeAnswer(change, card.step.id, props.flow?.at.get(card.step.id)?.find((value) => value.taskId === change.taskId)?.text) : countedAnswer(props.counts.steps.get(card.step.id));
  /** Whether what leads to a place was gone along. */
  const walked = (index: number) => started && state?.state !== "notFollowed" && (!change || index === 0 || answerOf(cards[index - 1]!).tone === "yes");
  const waiting = change || line.start === null ? undefined : props.counts.steps.get(line.start);
  const ahead = waiting ? waiting.waiting + waiting.checking + waiting.no : 0;
  const releases = change || line.branch === null ? [] : props.flow?.releases.get(line.branch) ?? [];
  const last = cards.at(-1);
  return <section className={`line tone-${line.tone}${started ? "" : " off"}`} aria-labelledby={id}>
    <div className="line-event">
      <span className="line-tile"><Mark mark="github" /></span>
      <div className="line-name">
        <h3 id={id}><button
          type="button" className="stretched" data-step={line.start ?? undefined} aria-controls={props.panelId} aria-describedby={`${id}-said`}
          aria-pressed={line.start === null ? props.startOpen : props.selected === line.start} onClick={() => line.start === null ? props.onStart() : props.onSelect(line.start)}
        >{line.name}<span className="line-detail"><span className="visually-hidden"> </span>{line.detail}</span></button></h3>
        {event?.mark ? <MarkWord mark={event.mark} /> : null}
        <p id={`${id}-said`} className="visually-hidden">{line.start === null ? "Starts when a pull request is opened." : `Starts when ${lineEvent(line)}.`} {event?.said}</p>
        <p className="line-now">{state ? <><StatusIcon tone={state.tone} /><span>{state.word}{state.startedAtEpochMs !== null && state.state !== "notStarted" ? <small>{formatAgo(state.startedAtEpochMs, props.now)}</small> : null}</span></>
          : <span>{reached === 0 ? "No change yet" : `${reached} ${reached === 1 ? "change" : "changes"} so far`}{ahead ? <small>{ahead} {ahead === 1 ? "waits" : "wait"} for it</small> : null}{needs ? <small className="needs">{needs} {needs === 1 ? "needs" : "need"} you</small> : null}{releases.map((release) => <small key={release.number}>{carried(release)}</small>)}</span>}</p>
      </div>
      {event ? <Beside exits={event.exits} actions={event.actions} fixer={null} stepId={event.step.id} change={change} pointing={pointing} /> : null}
    </div>
    <ol className="line-steps" aria-label={`Steps once ${lineEvent(line)}`}>
      {cards.map((card, index) => <li key={card.step.id} className="line-cell">
        <Arrow word={index ? "yes" : ""} on={walked(index)} gap={index > 0 && !cards[index - 1]!.goesOn && cards[index - 1]!.mark !== "removed"} />
        <div className="line-card-side">
          <Card {...props} card={card} answer={answerOf(card)} />
          <Beside exits={card.exits} actions={card.actions} fixer={card.fixer} stepId={card.step.id} change={change} pointing={pointing} />
        </div>
      </li>)}
      <li className={`line-cell line-end ${row.end.kind}`}>
        <Arrow word={cards.length ? "yes" : ""} on={cards.length ? walked(cards.length) : started} gap={last !== undefined && !last.goesOn} />
        {cards.length || row.end.kind === "joins" ? <div>
          <p className={`line-finish${state?.state === "done" || !change ? " reached" : ""}`}><span className="line-disc">{row.end.kind === "finish" ? <Mark mark="tick" /> : <Glyph name="branch" />}</span><span>{row.end.text}</span></p>
          {cards.length && props.onAdd ? <button type="button" className="button quiet small" onClick={() => props.onAdd!(addRequest(last!.step))}><Glyph name="add" />Add a step<span className="visually-hidden"> after {last!.title}</span></button> : null}
        </div> : null}
        {cards.length ? null : <div className="line-empty">
          <p>Nothing happens here yet.{props.onAdd ? ` Say what should be checked once ${lineEvent(line)}.` : ""}</p>
          {props.onAdd ? <button type="button" className="button" onClick={() => props.onAdd!(lineRequest(line))}><Glyph name="add" />Add a step</button> : null}
        </div>}
      </li>
    </ol>
  </section>;
}

/** What an open release pull request brings, in few words; the details name
    every change. */
function carried({ number, draft, complete, carries, unlisted }: FlowRelease): string {
  const count = carries.length + unlisted;
  return `Release PR #${number}: ${draft ? "draft, " : ""}${complete ? "" : "at least "}${count} ${count === 1 ? "change" : "changes"}, ${carries.filter((change) => change.ready).length} ready`;
}

function Arrow(props: { word: string; /** Gone along, or, for all changes, the way they go. */ on: boolean; /** A yes does not lead here. */ gap: boolean }) {
  return <span className={`line-arrow${props.on && !props.gap ? "" : " off"}${props.gap ? " gap" : ""}`}>{props.word && !props.gap ? <span>{props.word}</span> : null}</span>;
}

function Card(props: LinesProps & Readonly<{ card: CardView; answer: CardAnswer; pointing: Pointing }>) {
  const { card, answer } = props;
  const id = useId();
  const { step, mark } = card;
  const selected = props.selected === step.id;
  const working = !props.change && props.working.has(step.id);
  return <article className={`line-card answer-${answer.tone}${selected ? " selected" : ""}${props.pointing.id === step.id ? " pointed" : ""}${mark ? ` is-${mark}` : ""}`} aria-labelledby={`${id}-title`}>
    <div className="line-asks">
      {mark ? <MarkWord mark={mark} /> : null}
      <div className="line-question">
        <Mark mark={card.sign} />
        <h4><button type="button" id={`${id}-title`} className="stretched" data-step={step.id} aria-pressed={selected} aria-controls={props.panelId} aria-describedby={`${id}-who ${id}-said ${id}-answer`} onClick={() => props.onSelect(step.id)}>{card.title}</button></h4>
      </div>
      <p className="line-who"><span id={`${id}-who`}>{card.who}</span>{card.tools.length ? <span className="line-tools">{card.tools.map((tool, index) => <span key={index} title={tool.detail}><ToolMark tool={tool} /><span className="visually-hidden">, uses {toolWord(tool)}</span></span>)}</span> : null}</p>
      <p id={`${id}-said`} className="visually-hidden">{card.said}</p>
    </div>
    <div className="line-answer" id={`${id}-answer`}>
      <p><strong>{answer.word}</strong>{working ? <span className="line-working">at work now</span> : null}</p>
      {answer.now ? <p>{answer.now}</p> : null}
      {answer.no ? <p className="line-no">{answer.no}</p> : null}
      {answer.text ? <p className="line-reason">{answer.text}</p> : null}
    </div>
  </article>;
}

/** What a step does beside its yes: where a no leads, and what happens after
    either answer. */
function Beside(props: { exits: readonly ExitWords[]; actions: readonly SideAction[]; fixer: CardView["fixer"]; stepId: string; change: ChangeView | null; pointing: Pointing }) {
  const { exits, actions, fixer, pointing } = props;
  const runs = props.change?.steps.find((step) => step.milestoneId === props.stepId)?.actions ?? [];
  if (!exits.length && !actions.length && !fixer) return null;
  return <div className="line-beside">
    {exits.map((exit) => <p key={exit.answer} className={`line-exit ${exit.answer}`}>
      <span className="line-exit-word">{exit.answer}:</span> {exit.text}{exit.to ? <> <button
        type="button" onMouseEnter={() => pointing.point(exit.to!.id)} onMouseLeave={() => pointing.point(null)} onFocus={() => pointing.point(exit.to!.id)} onBlur={() => pointing.point(null)} onClick={() => pointing.go(exit.to!.id)}
      >{exit.to.title}</button></> : null}{exit.fresh ? <> <MarkWord mark="changed" /></> : null}
    </p>)}
    {fixer ? <Small answer="no" sign={fixer.sign} title={fixer.title} lines={[fixer.who, "Changes the pull request"]} /> : null}
    {actions.map((action, index) => {
      const run = runs.find((value) => value.kind === action.kind && value.answer === action.answer);
      return <Small key={index} answer={action.answer} sign={action.sign} title={action.title} lines={action.lines} mark={action.mark} tools={action.tools} state={run ? <><StatusIcon tone={run.pullRequest?.tone ?? run.tone} />{run.pullRequest?.short ?? run.label}</> : null} />;
    })}
  </div>;
}

function Small(props: { answer: "yes" | "no"; sign: SideAction["sign"]; title: string; lines: readonly string[]; mark?: SideAction["mark"]; tools?: SideAction["tools"]; state?: React.ReactNode }) {
  return <div className={`line-small ${props.answer}${props.mark ? ` is-${props.mark}` : ""}`}>
    <Mark mark={props.sign} />
    <div>
      <p><strong>{props.title}</strong></p>
      <p className="line-small-lines">On {props.answer}. {props.lines.join(". ")}</p>
      {props.mark ? <MarkWord mark={props.mark} /> : null}
      {props.state ? <p className="line-small-state">{props.state}</p> : null}
    </div>
    {props.tools?.length ? <span className="line-tools">{props.tools.map((tool, index) => <span key={index} title={tool.detail}><ToolMark tool={tool} /><span className="visually-hidden">, uses {toolWord(tool)}</span></span>)}</span> : null}
  </div>;
}

/** Above the rows: which change they tell about. */
export function FollowedChange(props: { change: ChangeView; note: string | null }) {
  const { change } = props;
  const pr = change.pullRequest;
  return <div className="lines-head">
    <h3><a href={routeHref({ view: "change", projectId: change.projectId, taskId: change.taskId })}>{change.title}</a></h3>
    {pr ? pr.url ? <a className="quiet" href={pr.url} target="_blank" rel="noopener noreferrer nofollow">#{pr.number}</a> : <span className="quiet">#{pr.number}</span> : null}
    {props.note ? <p>{props.note}</p> : null}
  </div>;
}
