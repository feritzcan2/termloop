import { useState } from "react";
import type { ActionDetails, ActRef } from "../model/action-details.js";
import type { ActionGroup } from "../model/action-groups.js";
import type { StepGroup } from "../model/step-groups.js";
import type { StepLearning } from "../model/step-learning.js";
import type { StepTrial, TriableChange } from "../model/step-trials.js";
import { StepActions } from "./StepActions.js";
import { StepChanges } from "./StepChanges.js";
import type { ActAgain } from "./TryAgain.js";
import { StepLearned } from "./StepLearning.js";
import { StepTrials, TryStepForm } from "./TryStep.js";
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
  /** What came of trying it, the newest first. */
  trials: readonly StepTrial[];
  /** Absent for someone who may only look, and for a fixer. */
  tryIt: Readonly<{ changes: readonly TriableChange[]; onTry: (taskId: string) => Promise<string | null> }> | null;
  /** What the first run of its agent taught. */
  learning: StepLearning | null;
  /** Has its next run be its trial again. Absent for someone who may only look. */
  onSetTrial: ((on: boolean) => Promise<string | null>) | null;
  /** Writes the start of a request to the assistant. */
  onRequest: ((request: string) => void) | null;
  now: number;
  /** Absent for someone who may only look. */
  onAsk: (() => void) | null;
}>) {
  const { details } = props;
  const [trying, setTrying] = useState(false);
  return <div className="step-panel">
    <p className="step-byline">{details.byline}</p>
    <p>Runs after a {props.answer} at <button type="button" className="link-button" onClick={props.onStep}>{props.step}</button></p>
    <StepLearned learning={props.learning} onSet={props.onSetTrial} onAsk={props.onRequest} />
    <StepTrials trials={props.trials} now={props.now} />
    <StepActions groups={props.actions} projectId={props.projectId} onActAgain={props.onActAgain} />
    <StepChanges groups={props.groups} projectId={props.projectId} />
    {props.actions.length || props.groups.length || props.trials.length ? null : <p className="quiet">Nothing here yet.</p>}
    <section className="step-how">
      {details.facts.length ? <FactList facts={details.facts} /> : null}
      {details.told ? <details className="step-told">
        <summary>{details.told.label}</summary>
        <p>{details.told.text ?? "Only an admin can read this"}</p>
      </details> : null}
    </section>
    {props.onAsk || props.tryIt ? <div className="step-asks">
      {props.tryIt ? <button type="button" className="button" aria-expanded={trying} onClick={() => setTrying(!trying)}>Try this action</button> : null}
      {props.onAsk ? <button type="button" className="button" onClick={props.onAsk}>Ask to change this</button> : null}
    </div> : null}
    {props.tryIt && trying ? <TryStepForm {...props.tryIt} hint={`${details.really} The change does not move.`} first={null} running={props.trials.some((trial) => trial.running)} /> : null}
  </div>;
}
