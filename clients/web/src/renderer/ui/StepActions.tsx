import { useId } from "react";
import type { PlaybookDto, PlaybookMilestoneDto, PlaybookStepAnswer, TeamAgentDto } from "@termloop/contract/current";
import { stepComment, writeComment } from "../model/workflow-actions.js";
import { changeStep } from "../model/workflow-draft.js";
import { stepName } from "../model/workflow-exits.js";
import { cleanText } from "../model/untrusted.js";
import { routeHref } from "../state/route.js";
import { agentDecides } from "../state/step-agents.js";
import { AgentSelect } from "./StepAgents.js";

const NEW_COMMENT = "{{step}}: {{answer}}.";

/** What a step does once it is answered, for an admin. */
export function ActionsEditor(props: { draft: PlaybookDto; step: PlaybookMilestoneDto; agents: readonly TeamAgentDto[]; disabled: boolean; onChange: (draft: PlaybookDto) => void }) {
  const { draft, step, agents, onChange } = props;
  const id = useId();
  const fixers = agents.filter((agent) => agent.permission === "write");
  const settings = <a href={routeHref({ view: "projectSettings", projectId: draft.projectId })}>Settings</a>;
  const app = <a href={routeHref({ view: "github" })}>GitHub App</a>;
  const comments = stepComment(step, "yes") !== null || stepComment(step, "no") !== null;
  return <div className="step-does" role="group" aria-labelledby={`${id}-title`}>
    <h4 id={`${id}-title`} className="decide-label">Actions</h4>
    {agentDecides(step) ? <div>
      <AgentSelect id={`${id}-fix`} label="On no, push a fix" step={stepName(step)} none="No agent" value={step.fixerTeamAgentId ?? null} offered={fixers} agents={agents} disabled={props.disabled} onChange={(agent) => onChange(changeStep(draft, step.id, { fixerTeamAgentId: agent ?? undefined }))} />
      {step.fixerTeamAgentId
        ? <p className="field-hint">The question is asked again after the fix; "If no" applies when it could not fix it. It needs the server's {app} and this Project's run environment ({settings}).</p>
        : fixers.length ? null : <p className="field-hint">No agent on this server may write code. <a href={routeHref({ view: "newTeamAgent" })}>Add one</a></p>}
    </div> : null}
    <CommentAction {...props} answer="no" hint={step.fixerTeamAgentId ? "Posted only when the no stays: no fix was pushed, or no attempt is left." : null} />
    <CommentAction {...props} answer="yes" hint={null} />
    {comments ? <p className="field-hint">
      Posted once for each answer about a commit, exactly as written, so an @name notifies that person. {"{{step}}"} and {"{{answer}}"} are filled in. It needs the server's {app} and results written to pull requests ({settings}).
    </p> : null}
  </div>;
}

function CommentAction(props: { draft: PlaybookDto; step: PlaybookMilestoneDto; answer: PlaybookStepAnswer; hint: string | null; onChange: (draft: PlaybookDto) => void }) {
  const { draft, step, answer, onChange } = props;
  const text = stepComment(step, answer);
  const write = (value: string | null) => onChange(writeComment(draft, step.id, answer, value));
  return <div>
    <label className="step-toggle"><input type="checkbox" checked={text !== null} onChange={(event) => write(event.target.checked ? NEW_COMMENT : null)} />On {answer}, post a comment on the pull request</label>
    {text === null ? null : <>
      <textarea className="decide-reason" rows={2} aria-label={`Comment on ${answer}`} value={text} onChange={(event) => write(event.target.value)} />
      {props.hint ? <p className="field-hint">{props.hint}</p> : null}
    </>}
  </div>;
}

/** The same for someone who may only look. */
export function ActionFacts(props: { step: PlaybookMilestoneDto; fixer: string | null }) {
  const [yes, no] = [stepComment(props.step, "yes"), stepComment(props.step, "no")];
  return <>
    <div><dt>Action on no</dt><dd>{props.fixer ? `${props.fixer} pushes a fix` : no === null ? "None" : null}{no === null ? null : <Quoted lead={props.fixer ? ". If it is not fixed, posts a comment:" : "Posts a comment:"} text={no} />}</dd></div>
    {yes === null ? null : <div><dt>Action on yes</dt><dd><Quoted lead="Posts a comment:" text={yes} /></dd></div>}
  </>;
}

function Quoted(props: { lead: string; text: string }) {
  return <>{props.lead}<span className="step-quoted">{cleanText(props.text, 2_100)}</span></>;
}
