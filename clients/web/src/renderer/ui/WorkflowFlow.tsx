import type { PlaybookDto, PlaybookMilestoneDto, PlaybookStepAnswer, TeamAgentDto } from "@termloop/contract/current";
import { checkLabel } from "../model/change-model.js";
import { cleanLine } from "../model/untrusted.js";
import { stepLabel, stepName, targetLabel } from "../model/workflow-exits.js";
import type { WorkflowProblem } from "../model/workflow-draft.js";
import { workflowFlow, type FlowCounts, type FlowLane, type FlowStep } from "../model/workflow-flow.js";
import { routeHref } from "../state/route.js";
import { agentDecides } from "../state/step-agents.js";
import { Glyph, StatusIcon } from "./icons.js";

/** The workflow top to bottom. Every exit is also written on its step, so
    the lines beside the steps never carry a meaning alone. */
export function WorkflowFlow(props: {
  playbook: PlaybookDto;
  agents: readonly TeamAgentDto[];
  trackedBranches: readonly string[];
  counts: FlowCounts | null;
  problems: readonly WorkflowProblem[];
  selected: string | null;
  onSelect: (id: string) => void;
}) {
  const { playbook, agents, counts } = props;
  const steps = playbook.milestones;
  const flow = workflowFlow(playbook);
  const list = (attentionOnly: boolean) => routeHref({ view: "board", projectId: playbook.projectId, attentionOnly, layout: "list" });
  const branches = props.trackedBranches.map((branch) => cleanLine(branch, 120)).join(", ");
  return <div className="flow" aria-label="Workflow">
    <p className="flow-start"><Glyph name="pullRequest" />{branches ? `Starts when a PR opens against ${branches}` : "This Project follows no pull requests yet, so nothing starts here"}</p>
    {steps.length ? <span className="flow-arrow" aria-hidden="true" /> : null}
    <div className="flow-grid">
      {steps.map((step, index) => <div key={step.id} className="flow-step" style={nodeRow(index)}>
        <StepCard
          step={step}
          steps={steps}
          index={index}
          flow={flow.steps[index]!}
          agents={agents}
          count={counts?.steps.get(step.id) ?? null}
          countHref={list(false)}
          problems={props.problems.filter((problem) => problem.stepId === step.id)}
          selected={props.selected === step.id}
          onSelect={() => props.onSelect(step.id)}
        />
        {agentDecides(step) && step.fixerTeamAgentId ? <ActionBox agent={agentName(step.fixerTeamAgentId, agents)} otherwise={targetLabel(steps, flow.steps[index]!.no)} /> : null}
      </div>)}
      {flow.steps.map((step, index) => step.arrowDown
        ? <span key={index} className="flow-next" style={{ gridRow: index * 3 + 3 }} aria-hidden="true"><span className="flow-tag yes">yes</span></span>
        : null)}
      <EndNode node={steps.length} tone="done" label="Done" count={counts?.done ?? null} href={list(false)} />
      <EndNode node={steps.length + 1} tone="stopped" label="Stopped · needs a person" count={counts?.stopped ?? null} href={list(true)} />
      {flow.lanes.map((lane) => <Lane key={`${lane.from}:${lane.answer}`} lane={lane} />)}
    </div>
  </div>;
}

/** A node has a first row of fixed height, which the lines meet, one for the
    rest of its card, and the gap below it. */
function nodeRow(node: number) {
  return { gridRow: `${node * 3 + 1} / span 2` };
}

function Lane(props: { lane: FlowLane }) {
  const { from, to, answer, lane } = props.lane;
  const top = Math.min(from, to);
  const bottom = Math.max(from, to);
  return <span
    className={`flow-lane ${answer} ${to > from ? "down" : "up"}`}
    style={{ gridRow: `${top * 3 + 1} / ${bottom * 3 + 2}`, gridColumn: `2 / ${lane + 3}` }}
    aria-hidden="true"
  ><span className={`flow-tag ${answer}`}>{answer}</span></span>;
}

function agentName(id: string, agents: readonly TeamAgentDto[]): string {
  return cleanLine(agents.find((agent) => agent.id === id)?.name ?? id, 80);
}

function answeredBy(step: PlaybookMilestoneDto, agents: readonly TeamAgentDto[]): string {
  if (!agentDecides(step)) return "TermLoop reads it, no agent";
  const agent = step.teamAgentId ? agentName(step.teamAgentId, agents) : "the Project's default agent";
  return `${step.gate === "human" ? `Needs the approval of ${cleanLine(step.approver, 80) || "a person"} · ` : ""}Answered by ${agent}`;
}

function StepCard(props: {
  step: PlaybookMilestoneDto;
  steps: readonly PlaybookMilestoneDto[];
  index: number;
  flow: FlowStep;
  agents: readonly TeamAgentDto[];
  count: number | null;
  countHref: string;
  problems: readonly WorkflowProblem[];
  selected: boolean;
  onSelect: () => void;
}) {
  const { step, steps, index, flow } = props;
  return <article className={`flow-card${props.selected ? " selected" : ""}${props.problems.length ? " wrong" : ""}`} aria-label={stepLabel(steps, index)}>
    <header>
      <h3><button type="button" className="flow-open" aria-pressed={props.selected} onClick={props.onSelect}><span className="path-index">{index + 1}</span> {stepName(step)}</button></h3>
      {props.count === null ? null : <Count count={props.count} what="waiting" href={props.countHref} />}
    </header>
    <p className="field-hint">{checkLabel(step) ? <><strong>{checkLabel(step)}</strong> · </> : null}{answeredBy(step, props.agents)}</p>
    <ul className="flow-exits">
      <Exit answer="yes" to={targetLabel(steps, flow.yes)} />
      <Exit answer="no" to={targetLabel(steps, flow.no)} waits={flow.no.kind === "stay"} />
    </ul>
    {props.problems.map((problem) => <p key={problem.text} className="flow-problem"><Glyph name="attention" /> {problem.text}</p>)}
  </article>;
}

function Exit(props: { answer: PlaybookStepAnswer; to: string; waits?: boolean }) {
  return <li><span className={`flow-tag ${props.answer}`}>{props.answer}</span>{props.waits ? ": " : " → "}{props.to}</li>;
}

function Count(props: { count: number; what: string; href: string }) {
  const text = `${props.count} ${props.what}`;
  return props.count ? <a className="flow-count" href={props.href}>{text}</a> : <span className="flow-count none">{text}</span>;
}

function ActionBox(props: { agent: string; otherwise: string }) {
  return <aside className="flow-action" aria-label="Action on no">
    <p><span className="flow-tag no">no</span> <strong>Action: {props.agent} pushes a fix</strong></p>
    <p>fixed → ask again</p>
    <p>not fixed → {props.otherwise}</p>
  </aside>;
}

function EndNode(props: { node: number; tone: "done" | "stopped"; label: string; count: number | null; href: string }) {
  return <div className={`flow-end ${props.tone}`} style={nodeRow(props.node)}>
    <StatusIcon tone={props.tone} /><strong>{props.label}</strong>
    {props.count === null ? null : <Count count={props.count} what={props.count === 1 ? "change" : "changes"} href={props.href} />}
  </div>;
}
