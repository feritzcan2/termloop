import { useId, useState } from "react";
import { formatAgo, formatTimestamp } from "../model/duration.js";
import type { ActRef } from "../model/action-details.js";
import type { StepTrial, TriableChange } from "../model/step-trials.js";
import { StatusIcon } from "./icons.js";

/** Has a step's agent look at one change, with nothing following from it.
    Resolves to what went wrong, or null. */
export type TryStep = (at: Readonly<{ projectId: string; taskId: string; milestoneId: string }>) => Promise<string | null>;

/** Carries out one action of a step for one change, for real. */
export type TryAction = (at: Readonly<{ projectId: string; taskId: string; milestoneId: string }> & ActRef) => Promise<string | null>;

/** Which change to try the step or the action with. */
export function TryStepForm(props: { changes: readonly TriableChange[]; /** The change that is followed. */ first: string | null; /** It is being tried. */ running: boolean; /** What really happens. */ hint: string; onTry: (taskId: string) => Promise<string | null> }) {
  const { changes, running } = props;
  const id = useId();
  const [chosen, setChosen] = useState(props.first);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const taskId = changes.some((change) => change.taskId === chosen) ? chosen! : changes[0]?.taskId;
  if (taskId === undefined) return <p className="quiet">There is no open pull request to try it with.</p>;
  return <form className="step-try" onSubmit={(event) => {
    event.preventDefault();
    if (busy || running) return;
    setBusy(true);
    setProblem(null);
    void props.onTry(taskId).then((result) => { setBusy(false); setProblem(result); });
  }}>
    <label htmlFor={id}>Pull request</label>
    <select id={id} className="setup-select" value={taskId} onChange={(event) => setChosen(event.target.value)}>
      {changes.map((change) => <option key={change.taskId} value={change.taskId}>{change.name}</option>)}
    </select>
    <button type="submit" className="button" disabled={busy || running}>{running ? "Trying…" : "Try"}</button>
    <p className="field-hint">{props.hint}</p>
    {problem ? <p className="access-error" role="alert">{problem}</p> : null}
  </form>;
}

/** What came of the tries of a step: the last one, and the others folded. */
export function StepTrials(props: { trials: readonly StepTrial[]; now: number }) {
  const [last, ...earlier] = props.trials;
  if (!last) return null;
  return <section className="step-group step-actions step-trials">
    <h4>Test</h4>
    <ul><Trial trial={last} now={props.now} /></ul>
    {earlier.length ? <details className="step-trials-earlier">
      <summary>Earlier tests <span className="step-group-count">{earlier.length}</span></summary>
      <ul>{earlier.map((trial) => <Trial key={trial.id} trial={trial} now={props.now} />)}</ul>
    </details> : null}
  </section>;
}

function Trial({ trial, now }: { trial: StepTrial; now: number }) {
  return <li>
    <StatusIcon tone={trial.tone} />
    <div>
      <p className="step-action-what">{trial.first ? `Trial: ${trial.label}` : trial.label}<time dateTime={new Date(trial.atEpochMs).toISOString()} title={formatTimestamp(trial.atEpochMs)}>{formatAgo(trial.atEpochMs, now)}</time></p>
      {trial.said ? <p className="step-change-full">{trial.said}</p> : null}
      <p className="step-change-links">
        {trial.changeHref ? <a href={trial.changeHref}>{trial.change}</a> : <span>{trial.change}</span>}
        {trial.runHref ? <a href={trial.runHref}>{trial.running ? "Watch the agent" : "See the run"}</a> : null}
        {trial.made.map((made) => <a key={made.url} href={made.url} target="_blank" rel="noopener noreferrer nofollow">{made.label}</a>)}
      </p>
    </div>
  </li>;
}
