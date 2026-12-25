import { useState } from "react";
import type { ActRef } from "../model/action-details.js";
import type { StepLearning } from "../model/step-learning.js";
import { Glyph, StatusIcon } from "./icons.js";

/** Turns the trial of one of a step's agents off, or has its next run be one
    again. Resolves to what went wrong, or null. */
export type SetTrial = (at: Readonly<{ projectId: string; milestoneId: string; act: ActRef | null; on: boolean }>) => Promise<string | null>;

/** One line on a card about the first run of its agent. */
export function TrialLine(props: { learning: StepLearning | null; /** Of the card. */ name: string; /** Null for someone who may only look. */ onOff: (() => Promise<string | null>) | null; onOpen: () => void }) {
  const { learning, onOff } = props;
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  if (!learning) return null;
  const { state, missing, proposal, way } = learning;
  if (state === "open") return <>
    <p className="line-under line-trial"><span title="Its next run is its trial, by itself and for real.">Run trial</span>{onOff ? <button
      type="button" className="line-trial-off" aria-label={`Turn the trial off: ${props.name}`} title="Turn the trial off" disabled={busy}
      onClick={() => { setBusy(true); setProblem(null); void onOff().then((result) => { setBusy(false); setProblem(result); }); }}
    ><Glyph name="close" /></button> : null}</p>
    {problem ? <p className="line-under access-error" role="alert">{problem}</p> : null}
  </>;
  if (state === "trying") return <p className="line-under">Trying…</p>;
  return <>
    {state === "failed" && missing ? <p className="line-under line-missing"><StatusIcon tone="error" /><span>{missing}</span></p> : null}
    {way || proposal ? <p className="line-under"><button type="button" onClick={props.onOpen}>{way ? "How it is done" : "Suggests a change"}</button></p> : null}
  </>;
}

/** The same in full beside the lines. */
export function StepLearned(props: { learning: StepLearning | null; /** Null for someone who may only look. */ onSet: ((on: boolean) => Promise<string | null>) | null; /** Writes the start of a request to the assistant. */ onAsk: ((request: string) => void) | null }) {
  const { learning, onSet, onAsk } = props;
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  if (!learning) return null;
  const { state, missing, proposal, way, usual } = learning;
  const again = onSet && (state === "off" || state === "failed" || state === "done");
  if (!way && !missing && !proposal && !again) return null;
  return <section className="step-group step-learned">
    {way ? <details className="step-told">
      <summary>How it is done</summary>
      {way.commands ? <pre>{way.commands}</pre> : null}
      {way.lists.map(({ label, items }) => <div key={label}><h5>{label}</h5><ul>{items.map((item, index) => <li key={index}>{item}</li>)}</ul></div>)}
      {way.seenAt ? <p>Not tested here, and every answer says so. Seen without any change at <span className="mono">{way.seenAt}</span>; looked at again after some days.</p> : null}
      {usual ? <p>{usual}</p> : null}
    </details> : null}
    {state === "failed" && missing ? <p className="step-note"><StatusIcon tone="error" /><span>{missing}</span></p> : null}
    {proposal ? <p>{proposal}{onAsk ? <> <button type="button" className="link-button" onClick={() => onAsk(proposal)}>Ask for this change</button></> : null}</p> : null}
    {again ? <button
      type="button" className="button quiet small" disabled={busy} title={way ? "Forgets how it is done. Its next run is its trial." : "Its next run is its trial."}
      onClick={() => { setBusy(true); setProblem(null); void onSet(true).then((result) => { setBusy(false); setProblem(result); }); }}
    >{state === "off" ? "Run trial" : "Try again"}</button> : null}
    {problem ? <p className="access-error" role="alert">{problem}</p> : null}
  </section>;
}
