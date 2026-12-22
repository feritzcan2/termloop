import { useEffect, useId, useRef } from "react";
import type { PlaybookCheckDto, PlaybookDto, PlaybookMilestoneDto, PlaybookStepAnswer, TeamAgentDto } from "@termloop/contract/current";
import { checkLabel, deterministicCheckLabel } from "../model/change-model.js";
import { cleanLine, cleanText } from "../model/untrusted.js";
import {
  applyCheck, askOwnQuestion, branchApplies, changeStep, chooseExit, exitChoice, moveStep, removeStep, stepCheck, writeBaseBranch, writeQuestion,
  type ExitChoice, type WorkflowProblem,
} from "../model/workflow-draft.js";
import { noTarget, stepLabel, stepName, targetLabel, yesTarget } from "../model/workflow-exits.js";
import { routeHref } from "../state/route.js";
import { agentDecides } from "../state/step-agents.js";
import { AgentSelect, DEFAULT_AGENT } from "./StepAgents.js";

type StepProps = Readonly<{
  playbook: PlaybookDto;
  step: PlaybookMilestoneDto;
  index: number;
  agents: readonly TeamAgentDto[];
  /** Null while the Checks are not known. */
  checks: readonly PlaybookCheckDto[] | null;
  onClose: () => void;
}>;

/** One step below the flow: all of it, for someone who may only look. */
export function StepPanel(props: StepProps) {
  const { playbook, step, index, agents } = props;
  const steps = playbook.milestones;
  const named = (id: string | null | undefined, none: string) => id ? cleanLine(agents.find((agent) => agent.id === id)?.name ?? id, 80) : none;
  return <Panel {...props}>
    <div className="step-columns">
      <div>
        <h4 className="decide-label">{questionLabel(step)}</h4>
        <p className="team-instructions">{cleanText(step.completeWhen, 9_300)}</p>
      </div>
      <div>
        <dl className="path-facts">
          <div><dt>Check</dt><dd>{checkLabel(step) ?? "A question an agent answers"}</dd></div>
          {step.gate === "human" ? <div><dt>Needs</dt><dd>the approval of {cleanLine(step.approver, 80) || "a person"}</dd></div> : null}
          {agentDecides(step) ? <div><dt>Answered by</dt><dd>{named(step.teamAgentId, DEFAULT_AGENT)}</dd></div> : null}
          <div><dt>If yes</dt><dd>{targetLabel(steps, yesTarget(steps, index))}</dd></div>
          <div><dt>If no</dt><dd>{targetLabel(steps, noTarget(steps, index))}</dd></div>
          {agentDecides(step) ? <div><dt>Action on no</dt><dd>{step.fixerTeamAgentId ? `${named(step.fixerTeamAgentId, "")} pushes a fix` : NO_ACTION}</dd></div> : null}
        </dl>
        <SendBack playbook={playbook} step={step} />
      </div>
    </div>
  </Panel>;
}

const NO_ACTION = "None";

function questionLabel(step: PlaybookMilestoneDto): string {
  return agentDecides(step) ? "Question: the answer is yes when" : "Asked instead when TermLoop cannot read it";
}

function Panel(props: StepProps & Readonly<{ children: React.ReactNode }>) {
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => heading.current?.focus(), [props.step.id]);
  return <section className="step-panel" aria-label="Selected step">
    <header>
      <h3 ref={heading} tabIndex={-1}>{stepLabel(props.playbook.milestones, props.index)}</h3>
      <button type="button" className="link-button" onClick={props.onClose}>Close</button>
    </header>
    {props.children}
  </section>;
}

/** A send-back rule is not made here, but it is a way out of the step. */
function SendBack(props: { playbook: PlaybookDto; step: PlaybookMilestoneDto; onRemove?: () => void }) {
  const { rewind } = props.step;
  if (!rewind) return null;
  const target = props.playbook.milestones.findIndex((step) => step.id === rewind.toMilestoneId);
  return <p className="field-hint">
    The agent may also send a change back to {target >= 0 ? stepLabel(props.playbook.milestones, target) : "a step that was removed"} when: {cleanLine(rewind.when, 600)}
    {props.onRemove ? <> <button type="button" className="link-button" onClick={props.onRemove}>Remove this rule</button></> : null}
  </p>;
}

const OWN_QUESTION = "own";
const OWN_FACT = "own-fact";
const REMOVED = "removed";

/** The same step for an admin. Every change goes to the draft; the page
    saves it. */
export function StepEditor(props: StepProps & Readonly<{
  problems: readonly WorkflowProblem[];
  /** Changes that stand at this step now. */
  waiting: number;
  disabled: boolean;
  onChange: (draft: PlaybookDto) => void;
}>) {
  const { playbook: draft, step, index, agents, onChange } = props;
  const id = useId();
  const steps = draft.milestones;
  const checks = props.checks ?? [];
  const current = stepCheck(step, props.checks);
  const fact = step.deterministicCheck;
  const judges = agents.filter((agent) => agent.permission !== "write");
  const fixers = agents.filter((agent) => agent.permission === "write");
  const chosen = current.kind === "check" ? current.check.id : current.kind === "removed" ? REMOVED : fact ? OWN_FACT : OWN_QUESTION;
  const pickCheck = (value: string) => {
    const check = checks.find((candidate) => candidate.id === value);
    if (check) onChange(applyCheck(draft, step.id, check));
    else if (value === OWN_QUESTION) onChange(askOwnQuestion(draft, step.id));
  };
  const option = (check: PlaybookCheckDto) => <option key={check.id} value={check.id} disabled={check.kind === "deterministic" && step.gate === "human"}>{cleanLine(check.name, 80)}{check.kind === "deterministic" ? " (no agent)" : ""}</option>;
  return <Panel {...props}>
    {props.problems.length ? <ul className="access-error step-problems" role="alert">{props.problems.map((problem) => <li key={problem.text}>{problem.text}</li>)}</ul> : null}
    <fieldset className="step-form access-form" disabled={props.disabled}>
      <div className="step-columns">
        <div>
          <div className="step-fields">
            <div>
              <label htmlFor={`${id}-name`}>Name</label>
              <input id={`${id}-name`} value={step.title} onChange={(event) => onChange(changeStep(draft, step.id, { title: event.target.value }))} />
            </div>
            <div>
              <label htmlFor={`${id}-check`}>Check</label>
              <select id={`${id}-check`} className="setup-select" value={chosen} onChange={(event) => pickCheck(event.target.value)}>
                <option value={OWN_QUESTION}>Your own question</option>
                {fact && current.kind === "own" ? <option value={OWN_FACT}>{deterministicCheckLabel(fact)} (no agent)</option> : null}
                {current.kind === "removed" ? <option value={REMOVED}>A Check that was removed</option> : null}
                {checks.some((check) => check.builtIn) ? <optgroup label="Built in">{checks.filter((check) => check.builtIn).map(option)}</optgroup> : null}
                {checks.some((check) => !check.builtIn) ? <optgroup label="This Project's Checks">{checks.filter((check) => !check.builtIn).map(option)}</optgroup> : null}
              </select>
            </div>
          </div>
          {current.kind === "removed" ? <p className="field-hint">The Check was removed. The step keeps asking what it copied from it.</p> : null}
          {current.kind === "check" && current.edited ? <p className="field-hint">The Check was edited since. The step still asks what it copied. <button type="button" className="link-button" onClick={() => onChange(applyCheck(draft, step.id, current.check))}>Use the current version</button></p> : null}
          {step.gate === "human" ? <p className="field-hint">Needs the approval of {cleanLine(step.approver, 80) || "a person"}, which only an agent can look for.</p> : null}

          <label htmlFor={`${id}-question`}>{questionLabel(step)}</label>
          <textarea id={`${id}-question`} className="decide-reason" rows={fact ? 2 : 6} value={step.completeWhen} onChange={(event) => onChange(writeQuestion(draft, step.id, event.target.value))} />
        </div>
        <div>
          <div className="step-fields">
            {fact ? null : <div><AgentSelect id={`${id}-agent`} label="Answered by" step={stepName(step)} none={DEFAULT_AGENT} value={step.teamAgentId ?? null} offered={judges} agents={agents} disabled={props.disabled} onChange={(agent) => onChange(changeStep(draft, step.id, { teamAgentId: agent ?? undefined }))} /></div>}
            {fact ? null : <div><AgentSelect id={`${id}-action`} label="Action on no" step={stepName(step)} none={NO_ACTION} value={step.fixerTeamAgentId ?? null} offered={fixers} agents={agents} disabled={props.disabled} onChange={(agent) => onChange(changeStep(draft, step.id, { fixerTeamAgentId: agent ?? undefined }))} /></div>}
            {fact && branchApplies(fact.kind) ? <div className="step-field-wide">
              <label htmlFor={`${id}-branch`}>Branch</label>
              <input id={`${id}-branch`} className="mono" value={fact.baseBranch ?? ""} placeholder={fact.kind === "changeReachedBranch" ? "" : "any branch"} spellCheck={false} onChange={(event) => onChange(writeBaseBranch(draft, step.id, event.target.value))} />
            </div> : null}
            <ExitSelect id={`${id}-yes`} answer="yes" draft={draft} step={step} index={index} onChange={onChange} />
            <ExitSelect id={`${id}-no`} answer="no" draft={draft} step={step} index={index} onChange={onChange} />
          </div>
          {fact ? <p className="field-hint">TermLoop reads this itself, so no agent answers it.</p> : <p className="field-hint">{step.fixerTeamAgentId
            ? <>On a no, the agent pushes a fix and the question is asked again; "If no" applies when it could not fix it. It needs the server's <a href={routeHref({ view: "github" })}>GitHub App</a> and this Project's run environment (<a href={routeHref({ view: "projectSettings", projectId: draft.projectId })}>Settings</a>).</>
            : fixers.length ? "Action on no: an agent that may write code can push a fix before the no counts." : <>No agent on this server may write code. <a href={routeHref({ view: "newTeamAgent" })}>Add one</a></>}</p>}
          <SendBack playbook={draft} step={step} onRemove={() => onChange(changeStep(draft, step.id, { rewind: undefined }))} />
        </div>
      </div>

      <div className="access-actions step-actions">
        <button type="button" className="button" disabled={index === 0} onClick={() => onChange(moveStep(draft, step.id, -1))}>Move left</button>
        <button type="button" className="button" disabled={index === steps.length - 1} onClick={() => onChange(moveStep(draft, step.id, 1))}>Move right</button>
        <button type="button" className="button danger" onClick={() => onChange(removeStep(draft, step.id))}>Remove step</button>
        {props.waiting ? <p className="field-hint">{props.waiting} {props.waiting === 1 ? "change stands" : "changes stand"} at this step now. Removing it takes {props.waiting === 1 ? "it" : "them"} off this step.</p> : null}
      </div>
    </fieldset>
  </Panel>;
}

function ExitSelect(props: { id: string; answer: PlaybookStepAnswer; draft: PlaybookDto; step: PlaybookMilestoneDto; index: number; onChange: (draft: PlaybookDto) => void }) {
  const { answer, draft, step, index } = props;
  const steps = draft.milestones;
  const value = exitChoice(step, answer);
  const others = steps.map((other, at) => ({ other, at })).filter(({ at }) => at !== index);
  // An exit that cannot stay as it is remains visible until it is changed.
  const misfit = value.startsWith("step:") && !others.some(({ other }) => value === `step:${other.id}`);
  const next = steps[index + 1] ? stepLabel(steps, index + 1) : "Done";
  return <div>
    <label htmlFor={props.id}>{answer === "yes" ? "If yes, go to" : "If no, go to"}</label>
    <select id={props.id} className="setup-select" value={value} aria-invalid={misfit || undefined} onChange={(event) => props.onChange(chooseExit(draft, step.id, answer, event.target.value as ExitChoice))}>
      {answer === "yes" ? <option value="next">Next step ({next})</option> : <option value="stay">Wait and ask again</option>}
      {misfit ? <option value={value}>{value === `step:${step.id}` ? "This same step" : "A step that was removed"}</option> : null}
      {others.map(({ other, at }) => <option key={other.id} value={`step:${other.id}`}>{stepLabel(steps, at)}</option>)}
      {answer === "yes" ? <option value="done">Done</option> : <option value="stop">Stopped, needs a person</option>}
    </select>
  </div>;
}
