import { useState } from "react";
import type { ActRef } from "../model/action-details.js";
import type { StepLearning } from "../model/step-learning.js";
import { Glyph, StatusIcon } from "./icons.js";

/** Turns the trial of one of a step's agents off, or has its next run be one.
    Resolves to what went wrong, or null. */
export type SetTrial = (at: Readonly<{ projectId: string; milestoneId: string; act: ActRef | null; on: boolean }>) => Promise<string | null>;

/** One line on a card about the trial of its agent. */
export function TrialLine(props: { learning: StepLearning | null; /** Of the card. */ name: string; /** Null for someone who may only look. */ onOff: (() => Promise<string | null>) | null; /** Opens the choice of the pull request to run it with. */ onChoose: () => void; onOpen: () => void }) {
  const { learning, onOff } = props;
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  if (!learning) return null;
  const { state, missing, proposal, way } = learning;
  if (state === "open") return <>
    <p className="line-under line-trial">{onOff ? <button type="button" aria-label={`Run trial: ${props.name}`} title="Runs it with a pull request you choose. Otherwise its next run is its trial." onClick={props.onChoose}>Run trial</button> : <span title="Its next run is its trial, by itself and for real.">Run trial</span>}{onOff ? <button
      type="button" className="line-trial-off" aria-label={`Turn the trial off: ${props.name}`} title="Turn the trial off" disabled={busy}
      onClick={() => { setBusy(true); setProblem(null); void onOff().then((result) => { setBusy(false); setProblem(result); }); }}
    ><Glyph name="close" /></button> : null}</p>
    {problem ? <p className="line-under access-error" role="alert">{problem}</p> : null}
  </>;
  if (state === "running") return <p className="line-under"><button type="button" aria-label={`Trial running: ${props.name}`} onClick={props.onOpen}>Trial running…</button></p>;
  return <>
    {missing ? <p className="line-under line-missing"><StatusIcon tone="error" /><span>{missing}</span></p> : null}
    {way || proposal ? <p className="line-under"><button type="button" onClick={props.onOpen}>{way ? "How it is done" : "Suggests a change"}</button></p> : null}
  </>;
}

/** The same in full beside the lines. */
export function StepLearned(props: { learning: StepLearning | null; /** Writes the start of a request to the assistant. */ onAsk: ((request: string) => void) | null }) {
  const { learning, onAsk } = props;
  if (!learning) return null;
  const { missing, proposal, way, usual } = learning;
  if (!way && !missing && !proposal) return null;
  return <section className="step-group step-learned">
    {way ? <details className="step-told">
      <summary>How it is done</summary>
      {way.commands ? <pre>{way.commands}</pre> : null}
      {way.lists.map(({ label, items }) => <div key={label}><h5>{label}</h5><ul>{items.map((item, index) => <li key={index}>{item}</li>)}</ul></div>)}
      {way.seenAt ? <p>Not tested here, and every answer says so. Seen without any change at <span className="mono">{way.seenAt}</span>; looked at again after some days.</p> : null}
      {usual ? <p>{usual}</p> : null}
    </details> : null}
    {missing ? <p className="step-note"><StatusIcon tone="error" /><span>{missing}</span></p> : null}
    {proposal ? <p>{proposal}{onAsk ? <> <button type="button" className="link-button" onClick={() => onAsk(proposal)}>Ask for this change</button></> : null}</p> : null}
  </section>;
}
