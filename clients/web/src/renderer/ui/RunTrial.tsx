import { useId, useState } from "react";
import { formatAgo, formatTimestamp } from "../model/duration.js";
import type { ActRef } from "../model/action-details.js";
import type { StepTrial, TrialChange } from "../model/step-trials.js";
import { StatusIcon } from "./icons.js";

/** Runs the trial of the agent that answers a step with one change. Resolves
    to what went wrong, or null. */
export type RunStepTrial = (at: Readonly<{ projectId: string; taskId: string; milestoneId: string }>) => Promise<string | null>;

/** The same for one action of a step, which is really carried out. */
export type RunActionTrial = (at: Readonly<{ projectId: string; taskId: string; milestoneId: string }> & ActRef) => Promise<string | null>;

/** The changes to choose from, and what starts it. */
export type TrialStart = Readonly<{ changes: readonly TrialChange[]; /** The choice is open from the start. */ asked: boolean; onRun: (taskId: string) => Promise<string | null> }>;

/** Which change to run the trial with. */
export function RunTrialForm(props: TrialStart & Readonly<{ /** The change that is followed. */ first: string | null; /** One is at work, or its helper. */ running: boolean; /** What comes of it. */ hint: (change: TrialChange) => string }>) {
  const { changes, running } = props;
  const id = useId();
  const [chosen, setChosen] = useState(props.first);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const change = changes.find((value) => value.taskId === chosen) ?? changes[0];
  if (!change) return <p className="quiet">There is no open pull request to run it with.</p>;
  return <form className="step-trial-form" onSubmit={(event) => {
    event.preventDefault();
    if (busy || running) return;
    setBusy(true);
    setProblem(null);
    void props.onRun(change.taskId).then((result) => { setBusy(false); setProblem(result); });
  }}>
    <label htmlFor={id}>Pull request</label>
    <select id={id} className="setup-select" value={change.taskId} onChange={(event) => setChosen(event.target.value)}>
      {changes.map(({ taskId, name }) => <option key={taskId} value={taskId}>{name}</option>)}
    </select>
    <button type="submit" className="button" disabled={busy || running}>{running ? "Running…" : "Run trial"}</button>
    <p className="field-hint">{props.hint(change)}</p>
    {problem ? <p className="access-error" role="alert">{problem}</p> : null}
  </form>;
}

/** What came of the trials of a step: the last one, and the others folded. */
export function StepTrials(props: { trials: readonly StepTrial[]; now: number }) {
  const [last, ...earlier] = props.trials;
  if (!last) return null;
  return <section className="step-group step-actions step-trials">
    <h4>Trial</h4>
    <ul><Trial trial={last} now={props.now} /></ul>
    {earlier.length ? <details className="step-trials-earlier">
      <summary>Earlier trials <span className="step-group-count">{earlier.length}</span></summary>
      <ul>{earlier.map((trial) => <Trial key={trial.id} trial={trial} now={props.now} />)}</ul>
    </details> : null}
  </section>;
}

function Trial({ trial, now }: { trial: StepTrial; now: number }) {
  return <li>
    <StatusIcon tone={trial.tone} />
    <div>
      <p className="step-action-what">{trial.label}<time dateTime={new Date(trial.atEpochMs).toISOString()} title={formatTimestamp(trial.atEpochMs)}>{formatAgo(trial.atEpochMs, now)}</time></p>
      {trial.said ? <p className="step-change-full">{trial.said}</p> : null}
      <p className="step-change-links">
        {trial.changeHref ? <a href={trial.changeHref}>{trial.change}</a> : <span>{trial.change}</span>}
        {trial.runHref ? <a href={trial.runHref}>{trial.running ? "Watch the agent" : "See the run"}</a> : null}
        {trial.made.map((made) => <a key={made.url} href={made.url} target="_blank" rel="noopener noreferrer nofollow">{made.label}</a>)}
      </p>
    </div>
  </li>;
}
