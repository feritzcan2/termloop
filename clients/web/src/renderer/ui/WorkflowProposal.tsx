import { useMemo } from "react";
import type { WorkflowProposalDto } from "@termloop/contract/current";
import { cleanLine } from "../model/untrusted.js";
import { attentionLabel, proposalChanges, type ProposalBase } from "../model/workflow-proposal.js";
import { MarkWord } from "./WorkflowFlow.js";
import { FactList } from "./WorkflowStep.js";

export type ProposalControls = Readonly<{
  busy: boolean;
  onApply: () => void;
  onDiscard: () => void;
  /** Asks the assistant to do it again on what is there now. */
  onRedo: () => void;
}>;

/** Everything an open proposal would change, and the only place it is
    applied from. `controls` is null for someone who may only look. */
export function ProposalPanel(props: { proposal: WorkflowProposalDto; base: ProposalBase; controls: ProposalControls | null }) {
  const { proposal, base, controls } = props;
  const changes = useMemo(() => proposalChanges(proposal, base), [proposal, base]);
  return <section className="proposal" aria-labelledby="proposal-title">
    <header>
      <div>
        <p className="proposal-kicker">Proposal, not applied</p>
        <h3 id="proposal-title">{cleanLine(proposal.title, 200)}</h3>
      </div>
      {controls ? <span className="step-tools">
        <button type="button" className="button quiet" disabled={controls.busy} onClick={controls.onDiscard}>Discard</button>
        {proposal.movedOn
          ? <button type="button" className="button primary" disabled={controls.busy} onClick={controls.onRedo}>Have it redone</button>
          : <button type="button" className="button primary" disabled={controls.busy} onClick={controls.onApply}>Apply</button>}
      </span> : null}
    </header>
    {proposal.movedOn ? <p className="proposal-moved" role="status">The workflow changed since this was proposed, so it cannot be applied.</p> : null}
    {proposal.attention.length ? <ul className="proposal-attention" aria-label="Look at this before applying">
      {proposal.attention.map((attention, index) => <li key={index} className={attention.kind}><span className="status-dot" />{attentionLabel(attention)}</li>)}
    </ul> : null}
    <ul className="proposal-changes" aria-label="Changes">
      {changes.map((change) => <li key={change.key}>
        <p className="proposal-change"><MarkWord mark={change.mark} /><strong>{change.title}</strong><span className="proposal-what">{change.what}</span></p>
        {change.facts.length ? <FactList facts={change.facts} /> : null}
      </li>)}
    </ul>
  </section>;
}
