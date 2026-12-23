import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { PlaybookDto, PlaybookMilestoneDto } from "@termloop/contract/current";
import { awaitedBranch, checkLabel, stepKind, type StepKind } from "../model/change-model.js";
import { cleanLine, cleanText } from "../model/untrusted.js";
import { noTarget, stepName, targetLabel, yesTarget } from "../model/workflow-exits.js";
import { stepComment } from "../model/workflow-actions.js";
import { agentDecides, agentName, type NamedAgents } from "../model/workflow-facts.js";
import { flowLayout, flowLinePaths, FLOW_UNITS_PER_REM, ownPoints, type FlowBox, type FlowCounts, type FlowLayout, type FlowLine, type FlowStep } from "../model/workflow-flow.js";
import { MARK_WORDS, type ChangeMark, type ProposedFlow } from "../model/workflow-proposal.js";
import { routeHref } from "../state/route.js";
import { Glyph, StatusIcon } from "./icons.js";
import { KindBadge, kindHint, KindMark } from "./StepKind.js";

const rem = (units: number) => `${units / FLOW_UNITS_PER_REM}rem`;
const place = (box: FlowBox) => ({ left: rem(box.x), top: rem(box.y), width: rem(box.width), height: rem(box.height) });

/** The workflow left to right. The lines are only drawn: where each answer
    leads is also written on its step for a screen reader. */
export function WorkflowFlow(props: {
  playbook: PlaybookDto;
  /** Draws this proposal instead, marking what it changes. */
  proposed: ProposedFlow | null;
  agents: NamedAgents;
  trackedBranches: readonly string[];
  counts: FlowCounts | null;
  selected: string | null;
  onSelect: (id: string) => void;
  /** Beside the legend, below the flow. */
  children?: React.ReactNode;
}) {
  const { agents, counts, proposed } = props;
  // Where answers lead is said about the steps there will be.
  const { milestones: steps, projectId } = proposed?.playbook ?? props.playbook;
  const drawn = proposed?.drawn ?? steps;
  const canvas = useRef<HTMLDivElement>(null);
  const room = useRoom(canvas);
  const stopped = counts?.stopped ?? 0;
  const layout = useMemo(() => {
    const removed = new Set([...proposed?.marks ?? []].flatMap(([id, mark]) => mark === "removed" ? [id] : []));
    return flowLayout(drawn, room, stopped, removed);
  }, [drawn, room, stopped, proposed]);
  const chosen = drawn.findIndex((step) => step.id === props.selected);
  useScrolledTo(canvas, layout.steps[chosen]);

  const list = (attentionOnly: boolean) => routeHref({ view: "board", projectId, attentionOnly, layout: "list" });
  return <>
    <div className="flow" ref={canvas} role="group" aria-label={proposed ? "Workflow as proposed" : "Workflow"}>
      <div className="flow-canvas" style={{ width: rem(layout.width), height: rem(layout.height) }}>
        <Lines layout={layout} chosen={chosen >= 0 ? chosen : null} change={proposed ? (line) => lineChange(line, drawn, proposed) : null} />
        <StartNode box={layout.start} branches={props.trackedBranches.map((branch) => cleanLine(branch, 120))} />
        {drawn.map((step, at) => <StepNode
          key={step.id}
          step={step}
          steps={steps}
          index={steps.findIndex((value) => value.id === step.id)}
          at={layout.steps[at]!}
          mark={proposed?.marks.get(step.id) ?? null}
          agents={agents}
          counts={counts}
          countHref={list(false)}
          selected={at === chosen}
          onSelect={() => props.onSelect(step.id)}
        />)}
        <EndNode box={layout.done} tone="done" label="Done" count={counts?.done ?? null} href={list(false)} />
        {layout.stopped ? <EndNode box={layout.stopped} tone="stopped" label="Stopped" hint="needs a person" count={counts?.stopped ?? null} href={list(true)} /> : null}
      </div>
    </div>
    <div className="flow-foot">
      {props.children}
      <Legend layout={layout} kinds={KIND_ORDER.filter((kind) => drawn.some((step) => stepKind(step) === kind))} proposed={proposed !== null} />
    </div>
  </>;
}

/** Whether the proposal adds or takes away a line, or leaves it as it is. */
function lineChange(line: FlowLine, drawn: readonly PlaybookMilestoneDto[], proposed: ProposedFlow): "fresh" | "gone" | "kept" {
  const mark = (at: number) => proposed.marks.get(drawn[at]?.id ?? "");
  const to = (line.step ?? -1) + 1;
  if ((line.step !== null && mark(line.step) === "removed") || (line.kind === "next" && mark(to) === "removed")) return "gone";
  if (line.step === null) return mark(0) === "added" ? "fresh" : "kept";
  return proposed.newExits.has(`${drawn[line.step]!.id}:${line.kind === "no" || line.kind === "again" ? "no" : "yes"}`) ? "fresh" : "kept";
}

function pixelsPerUnit(): number {
  return (parseFloat(getComputedStyle(document.documentElement).fontSize) || FLOW_UNITS_PER_REM) / FLOW_UNITS_PER_REM;
}

/** How wide the flow may be, in the layout's units. */
function useRoom(canvas: React.RefObject<HTMLDivElement | null>): number | null {
  const [room, setRoom] = useState<number | null>(null);
  useLayoutEffect(() => {
    const element = canvas.current;
    if (!element) return;
    const measure = () => setRoom(element.clientWidth ? Math.floor(element.clientWidth / pixelsPerUnit()) : null);
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, [canvas]);
  return room;
}

/** Keeps the selected step in view, by moving only the flow sideways. */
function useScrolledTo(canvas: React.RefObject<HTMLDivElement | null>, box: FlowBox | undefined) {
  const [x, width] = [box?.x, box?.width];
  useEffect(() => {
    const element = canvas.current;
    if (!element || x === undefined || width === undefined) return;
    const unit = pixelsPerUnit();
    const margin = 72;
    const left = (x - margin) * unit;
    const right = (x + width + margin) * unit - element.clientWidth;
    if (element.scrollLeft > left) element.scrollLeft = left;
    else if (element.scrollLeft < right) element.scrollLeft = right;
  }, [canvas, x, width]);
}

function Lines(props: { layout: FlowLayout; chosen: number | null; change: ((line: FlowLine) => string) | null }) {
  const { layout, chosen } = props;
  // A proposal marks its lines; the selected step's stand out otherwise.
  const className = (line: FlowLine) => `${line.kind} ${props.change?.(line) ?? (chosen === null ? "" : line.step === chosen ? "own" : "other")}`;
  // The selected step's own lines lie over the ones they cross.
  const lines = [...layout.lines].sort((left, right) => Number(left.step === chosen) - Number(right.step === chosen));
  return <div className="flow-lines" aria-hidden="true">
    <svg viewBox={`0 0 ${layout.width} ${layout.height}`} style={{ width: rem(layout.width), height: rem(layout.height) }}>
      {lines.map((line) => {
        // Lines that share a lane are drawn once there, or their dashes blur.
        const joins = line.joins && line.step !== chosen;
        const paths = flowLinePaths(joins ? ownPoints(line) : line.points);
        return <g key={`${line.step}:${line.kind}:${line.label?.text}`} className={`flow-line ${className(line)}`}><path className="flow-stroke" d={paths.line} />{joins ? null : <path className="flow-head" d={paths.arrow} />}</g>;
      })}
    </svg>
    {lines.map((line) => line.label
      ? <span key={`${line.step}:${line.kind}:${line.label.text}`} className={`flow-label ${className(line)}`} style={{ left: rem(line.label.x), top: rem(line.label.y) }}>{line.label.text}</span>
      : null)}
  </div>;
}

const BRANCHES_SHOWN = 2;

function StartNode(props: { box: FlowBox; branches: readonly string[] }) {
  const { branches } = props;
  const all = branches.length ? `Starts when a PR opens against ${branches.join(", ")}` : "This Project follows no pull requests yet, so nothing starts here";
  const shown = branches.length > BRANCHES_SHOWN ? [branches[0]!, `+${branches.length - 1} more`] : branches;
  return <div className="flow-end start" style={place(props.box)} title={all}>
    <span className="visually-hidden">{all}</span>
    <strong aria-hidden="true"><Glyph name="pullRequest" />PR opened</strong>
    {shown.length
      ? shown.map((branch) => <span key={branch} className="flow-branch" aria-hidden="true">{branch}</span>)
      : <span className="flow-branch" aria-hidden="true">no branch yet</span>}
  </div>;
}

function answeredBy(step: PlaybookMilestoneDto, agents: NamedAgents): string {
  const check = checkLabel(step);
  if (check) return `${check}: TermLoop reads it, no agent.`;
  const agent = step.teamAgentId ? agentName(step.teamAgentId, agents) : "the Project's default agent";
  return `${step.gate === "human" ? `Needs the approval of ${cleanLine(step.approver, 80) || "a person"}. ` : ""}Answered by ${agent}.`;
}

/** Whose answer it is, in the line a node has for it. */
function answererName(step: PlaybookMilestoneDto, agents: NamedAgents): string {
  if (step.gate === "human") return cleanLine(step.approver, 80) || "A person";
  return step.teamAgentId ? agentName(step.teamAgentId, agents) : "Default agent";
}

function StepNode(props: {
  step: PlaybookMilestoneDto;
  /** The steps there are, or will be. A removed one is not among them, and
      its index is -1. */
  steps: readonly PlaybookMilestoneDto[];
  index: number;
  at: FlowStep;
  mark: ChangeMark | null;
  agents: NamedAgents;
  counts: FlowCounts | null;
  countHref: string;
  selected: boolean;
  onSelect: () => void;
}) {
  const { step, steps, index, at, agents, counts, mark } = props;
  const removed = index < 0;
  const id = useId();
  const kind = stepKind(step);
  const branch = awaitedBranch(step);
  const count = counts?.steps.get(step.id) ?? null;
  const working = step.deterministicCheck === null && Boolean(counts?.answering.has(step.id));
  const fixer = agentDecides(step) && step.fixerTeamAgentId ? agentName(step.fixerTeamAgentId, agents) : null;
  const comments = { yes: stepComment(step, "yes"), no: stepComment(step, "no") };
  const answered = answeredBy(step, agents);
  const onNo = `${fixer ? `${fixer} pushes a commit and the question is asked again. If it is still no: ` : ""}${comments.no === null ? "" : "posts a comment on the pull request, then "}`;
  return <>
    <article className={`flow-node kind-${kind}${props.selected ? " selected" : ""}${mark ? ` is-${mark}` : ""}`} style={place(at)}>
      <header>
        <KindBadge kind={kind} working={working} />
        {mark ? <MarkWord mark={mark} /> : count === null ? null : <Count count={count} href={props.countHref} short />}
      </header>
      <h3><button type="button" className="flow-open stretched" aria-pressed={props.selected} aria-describedby={id} title={branch === null ? stepName(step) : `${stepName(step)}\nWaits for the change to reach ${branch}`} onClick={props.onSelect}>
        {removed ? null : <span className="path-index">{index + 1} · </span>}{stepName(step)}{branch === null ? null : <span className="visually-hidden">. Branch step, waits for the change to reach {branch}</span>}
      </button></h3>
      {branch === null ? null : <p className="flow-branch flow-awaited" aria-hidden="true">{branch}</p>}
      {step.deterministicCheck ? null : <p className="flow-by" title={answered} aria-hidden="true">{answererName(step, agents)}</p>}
      <p id={id} className="visually-hidden">
        {answered}{removed ? null : <> If yes: {comments.yes === null ? "" : "posts a comment on the pull request, then "}{targetLabel(steps, yesTarget(steps, index))}. If no: {onNo}{targetLabel(steps, noTarget(steps, index))}.</>}
      </p>
      {at.no.kind === "stay" && !at.action && !removed ? <span className="flow-again" title="If no: wait, ask again"><Glyph name="again" /></span> : null}
    </article>
    {at.yesAction ? <aside className="flow-action" style={place(at.yesAction)} aria-label={`Action on yes of step ${index + 1}`}><CommentRow text={comments.yes ?? ""} /></aside> : null}
    {at.action ? <aside className={`flow-action${fixer ? " by-agent" : ""}`} style={place(at.action)} aria-label={`Action on no of step ${index + 1}`}>
      {fixer ? <p className="flow-fix" title={`${fixer} pushes a commit, then the question is asked again`}><KindMark kind="automatic" working={counts?.fixing.has(step.id) ?? false} /><span><strong>{fixer}</strong><span>{counts?.fixing.has(step.id) ? "is working now" : cleanLine(step.fixerJob?.name, 80) || "Fix the problem"}</span></span></p> : null}
      {comments.no === null ? null : <CommentRow text={comments.no} unlessFixed={fixer !== null} />}
    </aside> : null}
  </>;
}

/** A comment TermLoop posts: no agent is in it, so it does not look like one. */
function CommentRow(props: { text: string; unlessFixed?: boolean }) {
  return <p className="flow-comment" title={`${props.unlessFixed ? "If it is still no, posts" : "Posts"} on the pull request:\n${cleanText(props.text, 2_100)}`}><Glyph name="comment" /><span>{props.unlessFixed ? "else comments" : "Posts a comment"}</span></p>;
}

/** What the proposal does to a step, in a sign and a word. */
export function MarkWord(props: { mark: ChangeMark }) {
  return <span className={`mark-word is-${props.mark}`}><span aria-hidden="true">{{ added: "+", changed: "~", removed: "−" }[props.mark]}</span>{MARK_WORDS[props.mark]}</span>;
}

/** Shown when there is something to look at; zero is only read out. */
function Count(props: { count: number; href: string; short?: boolean }) {
  const { count } = props;
  const what = count === 1 ? " change" : " changes";
  return count ? <a className="flow-count" href={props.href} title={props.short ? `${count}${what} here` : undefined}>{count}{props.short ? <span className="visually-hidden">{what}</span> : what}</a> : <span className="visually-hidden">0 changes</span>;
}

function EndNode(props: { box: FlowBox; tone: "done" | "stopped"; label: string; hint?: string; count: number | null; href: string }) {
  return <div className={`flow-end ${props.tone}`} style={place(props.box)} title={props.hint ? `${props.label}: ${props.hint}` : undefined}>
    <strong><StatusIcon tone={props.tone} />{props.label}{props.hint ? <span className="visually-hidden">, {props.hint}</span> : null}</strong>
    {props.count === null ? null : <Count count={props.count} href={props.href} />}
  </div>;
}

const KIND_ORDER: readonly StepKind[] = ["automatic", "branch", "deterministic", "human"];

/** Explains only what this flow has, when somebody asks. */
function Legend(props: { layout: FlowLayout; kinds: readonly StepKind[]; proposed: boolean }) {
  const { steps, lines } = props.layout;
  const has = (kind: FlowLine["kind"]) => lines.some((line) => line.kind === kind);
  const sample = (kind: string) => {
    const paths = flowLinePaths([{ x: 0, y: 5 }, { x: 26, y: 5 }]);
    return <svg className={`flow-line ${kind}`} viewBox="0 0 26 10" aria-hidden="true"><path className="flow-stroke" d={paths.line} /><path className="flow-head" d={paths.arrow} /></svg>;
  };
  return <details className="flow-legend">
    <summary>Legend</summary>
    <ul>
      {props.kinds.map((kind) => <li key={kind}><KindMark kind={kind} />{kindHint(kind)}</li>)}
      <li>{sample("next")}yes, on to the next step</li>
      {has("yes") ? <li>{sample("yes")}yes, to another place</li> : null}
      {has("no") ? <li>{sample("no")}no</li> : null}
      {steps.some((step) => step.no.kind === "stay" && !step.action) ? <li><span className="flow-again"><Glyph name="again" /></span>no: waits and asks again</li> : null}
      {props.proposed ? <><li>{sample("next fresh")}new in the proposal</li><li>{sample("next gone")}removed by it</li></> : null}
    </ul>
  </details>;
}
