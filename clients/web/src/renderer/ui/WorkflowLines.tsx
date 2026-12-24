import { Fragment, useId, useRef, useState } from "react";
import type { ChangeView } from "../model/change-model.js";
import { sentWords } from "../model/developer-message.js";
import { formatAgo } from "../model/duration.js";
import type { SideAction } from "../model/flow-actions.js";
import type { FlowTool } from "../model/flow-tools.js";
import type { FlowChanges, FlowRelease } from "../model/flow-changes.js";
import { actionKey, actionPart, changeAnswer, countedParts, lineNote, type AnswerPart, type CardAnswer, type Counted, type LineCounts, type StepCounts } from "../model/line-changes.js";
import type { CardView, ExitWords, LineRow } from "../model/line-view.js";
import { lineRequest } from "../model/workflow-lines.js";
import { routeHref } from "../state/route.js";
import { Face, Mark, ProgramMark } from "./FlowMark.js";
import { MarkWord } from "./FlowParts.js";
import { Glyph, StatusIcon, type StatusTone } from "./icons.js";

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
  /** Opens the changes behind one number of a step. */
  onCounted: (stepId: string, key: Counted) => void;
  /** Opens the messages an action sent after one answer of a step. */
  onSent: (stepId: string, answer: SideAction["answer"]) => void;
  onStart: () => void;
  /** Writes the start of a request; null for someone who may only look. */
  onAdd: ((request: string) => void) | null;
  now: number;
}>;

/** Pointing at a step from a "no" of another one. */
type Pointing = Readonly<{ id: string | null; point: (id: string | null) => void; go: (id: string) => void }>;

/** The workflow, one row for each line: what starts it, then its steps from
    left to right. */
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
  const standing = (stepId: string) => props.flow?.at.get(stepId)?.find((value) => value.taskId === change?.taskId)?.text;
  const answerOf = (stepId: string): CardAnswer | null => change && changeAnswer(change, stepId, standing(stepId));
  /** Whether what leads to a place was gone along. */
  const walked = (index: number) => started && state?.state !== "notFollowed" && (!change || index === 0 || answerOf(cards[index - 1]!.step.id)!.yes);
  const begun = event?.actions.filter((action) => action.answer === "yes") ?? [];
  /** What is done beside the step at a place, both from the same start. */
  const follows = (index: number) => index === 0 ? begun : cards[index - 1]!.actions.filter((action) => action.answer === "yes");
  const acts = (index: number, gap = false) => follows(index).map((action, at, all) => {
    // Without a step to go beside, the first takes its place.
    const alone = index === cards.length && at === 0;
    const from = index === 0 ? line.start! : cards[index - 1]!.step.id;
    return <Fragment key={at}>
      <Way fork={!alone} word={index && at === 0 && (alone || gap) ? "yes" : ""} on={index === 0 ? walked(0) : started && (!change || answerOf(from)!.yes)} goesDown={at < all.length - 1} />
      <Act {...props} stepId={from} action={action} />
    </Fragment>;
  });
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
      {event ? <Exits {...props} asked={event} answer={line.start === null ? null : answerOf(line.start)} /> : null}
    </div>
    {cards.length || begun.length ? <ol className="line-steps" aria-label={`Steps once ${line.event}`}>
      {cards.map((card, index) => {
        const answer = answerOf(card.step.id);
        const before = cards[index - 1];
        const gap = before !== undefined && !before.goesOn && before.mark !== "removed";
        return <li key={card.step.id} className="line-cell">
          <Way word={before ? "yes" : ""} on={walked(index)} gap={gap} goesDown={follows(index).length > 0} />
          <div className="line-main">
            <Card {...props} card={card} answer={answer} />
            <Exits {...props} asked={card} answer={answer} asks={card.mark !== "removed"} />
          </div>
          {acts(index, gap)}
        </li>;
      })}
      {follows(cards.length).length ? <li className="line-cell">{acts(cards.length)}</li> : null}
    </ol> : <p className="line-empty">{props.onAdd ? <button type="button" onClick={() => props.onAdd!(lineRequest(line))}>Add a step<span className="visually-hidden"> once {line.event}</span></button> : "No steps"}</p>}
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

function Part(props: { part: AnswerPart }) {
  return <span className={props.part.tone ? `says-${props.part.tone}` : undefined}>{props.part.text}</span>;
}

/** What an open release pull request brings, in few words; the details name
    every change. */
function carried({ number, draft, complete, carries, unlisted }: FlowRelease): string {
  const count = carries.length + unlisted;
  return `Release PR #${number}: ${draft ? "draft, " : ""}${complete ? "" : "at least "}${count} ${count === 1 ? "change" : "changes"}, ${carries.filter((change) => change.ready).length} ready`;
}

function Arrow(props: { word: string; /** Gone along, or, for all changes, the way they go. */ on: boolean; /** A yes does not lead here. */ gap?: boolean; /** Under a card, for the way that leaves the line. */ down?: boolean }) {
  return <span className={`line-arrow${props.on && !props.gap ? "" : " off"}${props.gap ? " gap" : ""}${props.down ? " down" : ""}`}>{props.word && !props.gap ? <span>{props.word}</span> : null}</span>;
}

/** The arrow to a card, and the line on down to what starts beside it. */
function Way(props: { word: string; on: boolean; gap?: boolean; /** It turns off a line that comes from above. */ fork?: boolean; goesDown: boolean }) {
  return <div className={`line-way${props.fork ? " fork" : ""}${props.goesDown ? " goes-down" : ""}${props.on ? "" : " off"}`}><Arrow word={props.word} on={props.on} gap={props.gap ?? false} /></div>;
}

function Card(props: LinesProps & Readonly<{ card: CardView; /** Null for all changes. */ answer: CardAnswer | null; pointing: Pointing }>) {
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
  return <article className={`line-card${selected ? " selected" : ""}${props.pointing.id === step.id ? " pointed" : ""}${mark ? ` is-${mark}` : ""}${counts?.unchecked ? " asks" : busy.length ? " live" : ""}`} aria-labelledby={`${id}-title`}>
    {mark ? <MarkWord mark={mark} /> : null}
    <h4><button type="button" id={`${id}-title`} className="stretched" data-step={step.id} aria-pressed={selected} aria-controls={props.panelId} aria-describedby={`${id}-who ${id}-said${told ? ` ${id}-answer` : ""}`} onClick={() => props.onSelect(step.id)}>{card.title}</button></h4>
    <p className="line-who" id={`${id}-who`}><Face kind={card.face} name={card.who} /><span>{card.who}<Uses tools={card.tools} beside={card.who} /></span><ProgramMark provider={card.provider} /></p>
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
  return tools.length ? <>, uses {tools.map((tool, index) => <span key={index} className="line-tool" title={tool.detail}>{index ? ", " : ""}{tool.mark && tool.mark !== "service" && tool.mark !== "commands" ? <Mark mark={tool.mark} /> : null}{tool.mark === "commands" ? "commands" : tool.mark ? tool.name : `${tool.name} more`}</span>)}</> : null;
}

/** The way of a no, and of a yes that does not go on along the line: down from
    the step, with the same arrows and cards. */
function Exits(props: LinesProps & Readonly<{ asked: Pick<CardView, "step" | "exits" | "actions">; /** Null for all changes. */ answer: CardAnswer | null; /** Its no is drawn even where it leads to nothing. */ asks?: boolean; pointing: Pointing }>) {
  const { asked: { step, exits, actions }, answer } = props;
  const taken = (which: ExitWords["answer"]) => !answer || answer[which];
  const fixing = exits.filter((exit) => exit.fixer);
  const done = actions.filter((action) => action.answer === "no");
  const plain = exits.filter((exit) => !exit.fixer);
  const nothing = props.asks && !done.length && !exits.some((exit) => exit.answer === "no");
  if (!exits.length && !done.length && !nothing) return null;
  return <div className="line-exits">
    {fixing.map((exit) => <Fragment key="fixer">
      <Arrow down word={exit.answer} on={taken(exit.answer)} />
      <article className="line-card line-act">
        <h4><button type="button" className="stretched line-act-name" onClick={() => props.onSelect(step.id)}>{exit.fixer!.job}</button></h4>
        <p className="line-who"><Face kind="named" name={exit.fixer!.name} /><span>{exit.fixer!.name}</span><ProgramMark provider={exit.fixer!.provider} /></p>
        <p className="line-exit"><Leads exit={exit} pointing={props.pointing} /></p>
      </article>
    </Fragment>)}
    {done.map((action, index) => <Fragment key={index}>
      <Arrow down word={index || fixing.length ? "" : "no"} on={taken("no")} />
      <Act {...props} stepId={step.id} action={action} />
    </Fragment>)}
    {plain.map((exit) => <Fragment key={exit.answer}>
      <Arrow down word={exit.answer === "no" && done.length ? "" : exit.answer} on={taken(exit.answer)} />
      <p className="line-exit"><Leads exit={exit} pointing={props.pointing} /></p>
    </Fragment>)}
    {nothing ? <>
      <Arrow down word="no" on={taken("no")} />
      <p className="line-nothing" title="Nothing is set up to follow a no"><Glyph name="none" /><span className="visually-hidden">Nothing is done</span></p>
    </> : null}
  </div>;
}

/** Where a way ends, in words. */
function Leads({ exit, pointing }: { exit: ExitWords; pointing: Pointing }) {
  const { to } = exit;
  return <>
    {exit.text.charAt(0).toUpperCase() + exit.text.slice(1)}
    {to ? <> <button
      type="button" onMouseEnter={() => pointing.point(to.id)} onMouseLeave={() => pointing.point(null)} onFocus={() => pointing.point(to.id)} onBlur={() => pointing.point(null)} onClick={() => pointing.go(to.id)}
    >{to.title}</button></> : null}
    {exit.fresh ? <> <MarkWord mark="changed" /></> : null}
  </>;
}

/** The service it goes to, else who does it. */
function ActMark({ action }: { action: SideAction }) {
  if (action.recipient) return <Face kind="person" name="" />;
  const service = action.tools.find((tool) => tool.mark && tool.mark !== "service");
  if (service?.mark) return <span className="face plain"><Mark mark={service.mark} /></span>;
  return action.kind === "comment" ? <span className="face plain"><Glyph name="comment" /></span> : <Face kind={action.who === "Default agent" ? "agent" : "named"} name={action.who} />;
}

/** What is done after an answer: a card like a step's, without a yes or no of
    its own. */
function Act(props: LinesProps & Readonly<{ stepId: string; action: SideAction }>) {
  const { stepId, action, change } = props;
  const run = change?.steps.find((value) => value.milestoneId === stepId)?.actions.find((value) => value.kind === action.kind && value.answer === action.answer);
  const came: readonly AnswerPart[] = !change ? props.counts.actions.get(actionKey(stepId, action)) ?? []
    : run ? [{ ...actionPart(run.tone), text: run.pullRequest?.short ?? (run.sentTo && sentWords(run.sentTo)) ?? `${run.label}${run.pullRequests.length ? `, opened ${run.pullRequests.map(({ number }) => `#${number}`).join(", ")}` : ""}` }] : [];
  const who = action.who || "TermLoop";
  return <article className={`line-card line-act${action.mark ? ` is-${action.mark}` : ""}`}>
    {action.mark ? <MarkWord mark={action.mark} /> : null}
    <h4><button type="button" className="stretched line-act-name" onClick={() => props.onSelect(stepId)}>{action.title}</button></h4>
    <p className="line-who"><ActMark action={action} /><span>{action.recipient ?? who}{action.effect ? `, ${action.effect}` : ""}<Uses tools={action.tools} beside={`${action.title} ${who}`} /></span><ProgramMark provider={action.provider} /></p>
    {came.length ? <p className="line-act-state">{came.map((part, index) => <Fragment key={index}>{index ? ", " : ""}{part.sent ? <button type="button" onClick={() => props.onSent(stepId, action.answer)}>{part.text}</button> : <Part part={part} />}</Fragment>)}</p> : null}
  </article>;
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
