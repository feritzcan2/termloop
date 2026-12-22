import { Fragment, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { PlaybookDto, PlaybookMilestoneDto, TeamAgentDto } from "@termloop/contract/current";
import { checkLabel } from "../model/change-model.js";
import { cleanLine } from "../model/untrusted.js";
import { stepLabel, stepName, targetLabel } from "../model/workflow-exits.js";
import type { WorkflowProblem } from "../model/workflow-draft.js";
import { flowLayout, flowLinePaths, FLOW_UNITS_PER_REM, ownPoints, type FlowBox, type FlowCounts, type FlowLayout, type FlowLine, type FlowStep } from "../model/workflow-flow.js";
import { routeHref } from "../state/route.js";
import { agentDecides } from "../state/step-agents.js";
import { GateIcon, Glyph, StatusIcon } from "./icons.js";

const rem = (units: number) => `${units / FLOW_UNITS_PER_REM}rem`;
const place = (box: FlowBox) => ({ left: rem(box.x), top: rem(box.y), width: rem(box.width), height: rem(box.height) });

/** The workflow left to right. The lines are only drawn: where each answer
    leads is also written on its step for a screen reader. */
export function WorkflowFlow(props: {
  playbook: PlaybookDto;
  agents: readonly TeamAgentDto[];
  trackedBranches: readonly string[];
  counts: FlowCounts | null;
  problems: readonly WorkflowProblem[];
  selected: string | null;
  onSelect: (id: string) => void;
  /** Puts a new step at this place; absent for someone who may only look. */
  onInsert?: ((at: number) => void) | undefined;
}) {
  const { playbook, agents, counts, onInsert } = props;
  const steps = playbook.milestones;
  const canvas = useRef<HTMLDivElement>(null);
  const room = useRoom(canvas);
  const layout = useMemo(() => flowLayout(steps, room, counts?.stopped ?? 0), [steps, room, counts?.stopped]);
  const chosen = steps.findIndex((step) => step.id === props.selected);
  useScrolledTo(canvas, layout.steps[chosen]);

  const list = (attentionOnly: boolean) => routeHref({ view: "board", projectId: playbook.projectId, attentionOnly, layout: "list" });
  const insert = (at: number) => onInsert ? <button
    type="button" className="flow-insert" style={{ left: rem(layout.gaps[at]!.x), top: rem(layout.gaps[at]!.y) }}
    aria-label={at < steps.length ? `Insert a step before ${stepLabel(steps, at)}` : "Insert a step before Done"} title="Insert a step here"
    onClick={() => onInsert(at)}
  ><Glyph name="add" /></button> : null;
  return <>
    <div className="flow" ref={canvas} role="group" aria-label="Workflow">
      <div className="flow-canvas" style={{ width: rem(layout.width), height: rem(layout.height) }}>
        <Lines layout={layout} chosen={chosen >= 0 ? chosen : null} />
        <StartNode box={layout.start} branches={props.trackedBranches.map((branch) => cleanLine(branch, 120))} />
        {insert(0)}
        {steps.map((step, index) => <Fragment key={step.id}>
          <StepNode
            step={step}
            steps={steps}
            index={index}
            at={layout.steps[index]!}
            agents={agents}
            count={counts?.steps.get(step.id) ?? null}
            countHref={list(false)}
            problems={props.problems.filter((problem) => problem.stepId === step.id)}
            selected={index === chosen}
            onSelect={() => props.onSelect(step.id)}
          />
          {insert(index + 1)}
        </Fragment>)}
        <EndNode box={layout.done} tone="done" label="Done" count={counts?.done ?? null} href={list(false)} />
        {layout.stopped ? <EndNode box={layout.stopped} tone="stopped" label="Stopped" hint="needs a person" count={counts?.stopped ?? null} href={list(true)} /> : null}
      </div>
    </div>
    <Legend layout={layout} />
  </>;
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

function Lines(props: { layout: FlowLayout; chosen: number | null }) {
  const { layout, chosen } = props;
  const className = (line: FlowLine) => `${line.kind}${chosen === null ? "" : line.step === chosen ? " own" : " other"}`;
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

function agentName(id: string, agents: readonly TeamAgentDto[]): string {
  return cleanLine(agents.find((agent) => agent.id === id)?.name ?? id, 80);
}

function answeredBy(step: PlaybookMilestoneDto, agents: readonly TeamAgentDto[]): string {
  const check = checkLabel(step);
  if (check) return `${check}: TermLoop reads it, no agent.`;
  const agent = step.teamAgentId ? agentName(step.teamAgentId, agents) : "the Project's default agent";
  return `${step.gate === "human" ? `Needs the approval of ${cleanLine(step.approver, 80) || "a person"}. ` : ""}Answered by ${agent}.`;
}

/** The same in the few words a node has room for. */
function answeredByShort(step: PlaybookMilestoneDto, agents: readonly TeamAgentDto[]): string {
  const check = step.deterministicCheck;
  if (check) {
    const branch = check.baseBranch ? cleanLine(check.baseBranch, 120) : null;
    switch (check.kind) {
      case "pullRequestOpen": return "PR is open";
      case "pullRequestChecksPassing": return "PR checks pass";
      case "pullRequestMerged": return branch ? `merged to ${branch}` : "PR is merged";
      case "changeReachedBranch": case "branchCommitted": return branch ? `reached ${branch}` : "reached the branch";
      default: return "checked by TermLoop";
    }
  }
  if (step.gate === "human") return `approval: ${cleanLine(step.approver, 80) || "a person"}`;
  return step.teamAgentId ? agentName(step.teamAgentId, agents) : "Default agent";
}

function StepNode(props: {
  step: PlaybookMilestoneDto;
  steps: readonly PlaybookMilestoneDto[];
  index: number;
  at: FlowStep;
  agents: readonly TeamAgentDto[];
  count: number | null;
  countHref: string;
  problems: readonly WorkflowProblem[];
  selected: boolean;
  onSelect: () => void;
}) {
  const { step, steps, index, at, agents } = props;
  const id = useId();
  const waits = at.no.kind === "stay";
  const fixer = at.action && step.fixerTeamAgentId ? agentName(step.fixerTeamAgentId, agents) : null;
  const answered = answeredBy(step, agents);
  return <>
    <article className={`flow-node${props.selected ? " selected" : ""}${props.problems.length ? " wrong" : ""}`} style={place(at)}>
      <header>
        <span className="path-index" aria-hidden="true">{index + 1}</span>
        {props.problems.length ? <span className="flow-wrong" title={props.problems.map((problem) => problem.text).join("\n")}><Glyph name="attention" /></span> : null}
        {props.count === null ? null : <Count count={props.count} what="waiting" href={props.countHref} />}
        {waits && !fixer ? <span className="flow-again" title="If no: wait, ask again"><Glyph name="again" /></span> : null}
      </header>
      <h3><button type="button" className="flow-open stretched" aria-pressed={props.selected} aria-describedby={id} title={stepName(step)} onClick={props.onSelect}>
        <span className="visually-hidden">{index + 1} · </span>{stepName(step)}
      </button></h3>
      <p className="flow-by" title={answered} aria-hidden="true">
        <GateIcon gate={agentDecides(step) ? step.gate === "human" ? "human" : "automatic" : "deterministic"} /><span>{answeredByShort(step, agents)}</span>
      </p>
      <p id={id} className="visually-hidden">
        {props.problems.map((problem) => `Problem: ${problem.text} `)}{answered} If yes: {targetLabel(steps, at.yes)}. If no: {fixer ? `${fixer} pushes a fix and the question is asked again. If it is not fixed: ` : ""}{targetLabel(steps, at.no)}.
      </p>
    </article>
    {at.action && fixer ? <aside className="flow-action" style={place(at.action)} aria-label={`Action on no of step ${index + 1}`} title={`${fixer} pushes a fix, then the question is asked again`}>
      <strong>{fixer}</strong><span>pushes a fix</span>
    </aside> : null}
  </>;
}

/** Shown when there is something to look at; zero is only read out. */
function Count(props: { count: number; what: string; href: string }) {
  const text = `${props.count} ${props.what}`;
  return props.count ? <a className="flow-count" href={props.href}>{text}</a> : <span className="visually-hidden">{text}</span>;
}

function EndNode(props: { box: FlowBox; tone: "done" | "stopped"; label: string; hint?: string; count: number | null; href: string }) {
  return <div className={`flow-end ${props.tone}`} style={place(props.box)} title={props.hint ? `${props.label}: ${props.hint}` : undefined}>
    <strong><StatusIcon tone={props.tone} />{props.label}{props.hint ? <span className="visually-hidden">, {props.hint}</span> : null}</strong>
    {props.count === null ? null : <Count count={props.count} what={props.count === 1 ? "change" : "changes"} href={props.href} />}
  </div>;
}

/** Explains only what this flow has. */
function Legend(props: { layout: FlowLayout }) {
  const { steps, lines } = props.layout;
  const has = (kind: FlowLine["kind"]) => lines.some((line) => line.kind === kind);
  const sample = (kind: FlowLine["kind"]) => {
    const paths = flowLinePaths([{ x: 0, y: 5 }, { x: 26, y: 5 }]);
    return <svg className={`flow-line ${kind}`} viewBox="0 0 26 10" aria-hidden="true"><path className="flow-stroke" d={paths.line} /><path className="flow-head" d={paths.arrow} /></svg>;
  };
  return <ul className="flow-legend" aria-label="Legend">
    <li>{sample("next")}yes, on to the next step</li>
    {has("yes") ? <li>{sample("yes")}yes, to another place</li> : null}
    {has("no") ? <li>{sample("no")}no</li> : null}
    {steps.some((step) => step.no.kind === "stay" && !step.action) ? <li><span className="flow-again"><Glyph name="again" /></span>no: waits and asks again</li> : null}
  </ul>;
}
