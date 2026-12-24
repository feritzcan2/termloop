import { useMemo } from "react";
import type { PlaybookDto, WorkflowProposalDto } from "@termloop/contract/current";
import { cleanLine } from "../model/untrusted.js";
import { proposedBuildLabel, type ProposedBuild } from "../model/request-flow.js";
import { appliedAccess, attentionLabel, proposalAttention, proposalChanges, type ProposalBase } from "../model/workflow-proposal.js";
import { MarkWord } from "./FlowParts.js";
import { FactList } from "./WorkflowStep.js";

export type ProposalControls = Readonly<{
  busy: boolean;
  onApply: () => void;
  onDiscard: () => void;
  /** Asks the assistant to do it again on what is there now. */
  onRedo: () => void;
}>;

/** An open proposal under the flow: what it is, what must not be overlooked,
    and the only place it is applied from. `controls` is null for someone who
    may only look. */
export function ProposalBar(props: Readonly<{
  proposal: WorkflowProposalDto; /** The one it would change. */ playbook: PlaybookDto | null; /** What it does to Build. */ build: ProposedBuild | null; controls: ProposalControls | null;
  /** Opens everything it would change. */
  onShow: () => void; shown: boolean; panelId: string;
  /** Switches between the two drawings. */
  children?: React.ReactNode;
}>) {
  const { proposal, build, controls } = props;
  const attention = proposalAttention(proposal, props.playbook);
  const allowed = appliedAccess(proposal.content);
  return <section className="proposal" aria-labelledby="proposal-title">
    <div className="proposal-text">
      <p><strong id="proposal-title">{cleanLine(proposal.title, 200)}</strong> <span>Proposal. Nothing changes until {controls ? "you apply" : "an admin applies"} it.</span></p>
      {proposal.movedOn ? <p className="proposal-moved" role="status">The workflow changed since this was proposed, so it cannot be applied.</p> : null}
      {attention.length || build ? <ul className="proposal-attention" aria-label="Look at this before applying">
        {build ? <li><span className="status-dot" />{proposedBuildLabel(build)}</li> : null}
        {attention.map((value, index) => <li key={index} className={value.kind}><span className="status-dot" />{attentionLabel(value)}</li>)}
      </ul> : null}
      {allowed.length ? <div className="proposal-allows">
        <p id="proposal-allows">Applying also allows</p>
        <ul aria-labelledby="proposal-allows">{allowed.map((line) => <li key={line}>{line}</li>)}</ul>
      </div> : null}
    </div>
    <div className="proposal-tools">
      {props.children}
      <button type="button" className="button quiet" aria-expanded={props.shown} aria-controls={props.panelId} onClick={props.onShow}>All changes</button>
      {controls ? <>
        <button type="button" className="button" disabled={controls.busy} onClick={controls.onDiscard}>Discard</button>
        {proposal.movedOn
          ? <button type="button" className="button primary" disabled={controls.busy} onClick={controls.onRedo}>Have it redone</button>
          : <button type="button" className="button primary" disabled={controls.busy} onClick={controls.onApply}>Apply</button>}
      </> : null}
    </div>
  </section>;
}

/** Everything an open proposal would change, in full. */
export function ProposalChanges(props: { proposal: WorkflowProposalDto; base: ProposalBase }) {
  const { proposal, base } = props;
  const changes = useMemo(() => proposalChanges(proposal, base), [proposal, base]);
  return <ul className="proposal-changes" aria-label="Changes">
    {changes.map((change) => <li key={change.key}>
      <p className="proposal-change"><MarkWord mark={change.mark} /><span className="proposal-what">{change.what}</span></p>
      <strong>{change.title}</strong>
      {change.facts.length ? <FactList facts={change.facts} /> : null}
    </li>)}
  </ul>;
}
