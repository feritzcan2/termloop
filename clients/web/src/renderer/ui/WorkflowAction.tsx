import type { ActionDetails, ActRef } from "../model/action-details.js";
import type { ActionGroup } from "../model/action-groups.js";
import type { StepGroup } from "../model/step-groups.js";
import { StepActions } from "./StepActions.js";
import { StepChanges } from "./StepChanges.js";
import type { ActAgain } from "./TryAgain.js";
import { FactList } from "./WorkflowStep.js";

/** What one card behind a step's answer does, and how that stands. */
export function ActionPanel(props: Readonly<{
  details: ActionDetails;
  answer: ActRef["answer"];
  /** The step it follows. */
  step: string;
  onStep: () => void;
  /** Its runs, by how they stand. */
  actions: readonly ActionGroup[];
  /** The changes its fixer works on. */
  groups: readonly StepGroup[];
  projectId: string;
  onActAgain: ActAgain | null;
  /** Absent for someone who may only look. */
  onAsk: (() => void) | null;
}>) {
  const { details } = props;
  return <div className="step-panel">
    <p className="step-byline">{details.byline}</p>
    <p>Runs after a {props.answer} at <button type="button" className="link-button" onClick={props.onStep}>{props.step}</button></p>
    <StepActions groups={props.actions} projectId={props.projectId} onActAgain={props.onActAgain} />
    <StepChanges groups={props.groups} projectId={props.projectId} />
    {props.actions.length || props.groups.length ? null : <p className="quiet">Nothing here yet.</p>}
    <section className="step-how">
      {details.facts.length ? <FactList facts={details.facts} /> : null}
      {details.told ? <details className="step-told">
        <summary>{details.told.label}</summary>
        <p>{details.told.text ?? "Only an admin can read this"}</p>
      </details> : null}
    </section>
    {props.onAsk ? <div className="step-asks"><button type="button" className="button" onClick={props.onAsk}>Ask to change this</button></div> : null}
  </div>;
}
