import { useEffect, useId, useRef, useState } from "react";
import { builderName } from "../model/request-flow.js";
import { cleanLine } from "../model/untrusted.js";
import { changeTextProblem, type RequestBuild, type RequestDecision, type RequestDefinition } from "../state/requests.js";

/** Cancels a request, once the person said so twice. */
export function CancelRequest(props: { disabled: boolean; onCancel: () => Promise<boolean> }) {
  const [asking, setAsking] = useState(false);
  if (!asking) return <button type="button" className="button" disabled={props.disabled} onClick={() => setAsking(true)}>Cancel request</button>;
  return <>
    <button type="button" className="button danger" disabled={props.disabled} onClick={() => void props.onCancel().then(() => setAsking(false))}>Yes, cancel it</button>
    <button type="button" className="button" onClick={() => setAsking(false)}>Keep it</button>
  </>;
}

type Opened = Readonly<{ kind: RequestDecision; /** The definition the person read. */ definitionId: string }>;

/** Approves the definition on screen, or asks the agent to change it. Both
    take a second step, which ends when another definition takes its place. */
export function DecideDefinition(props: { definition: RequestDefinition; /** What follows the approval. */ build: RequestBuild | undefined; channel: string; disabled: boolean; onDecide: (definitionId: string, decision: RequestDecision, text?: string) => Promise<boolean> }) {
  const { definition, build, disabled } = props;
  const [opened, setOpened] = useState<Opened | null>(null);
  const [text, setText] = useState("");
  const [problem, setProblem] = useState<string | null>(null);
  const box = useRef<HTMLTextAreaElement>(null);
  const id = useId();
  const current = opened?.definitionId === definition.id ? opened.kind : null;
  useEffect(() => { if (current === "change") box.current?.focus(); }, [current]);
  const open = (kind: RequestDecision) => { setProblem(null); setOpened({ kind, definitionId: definition.id }); };
  const close = () => setOpened(null);
  const decide = async (kind: RequestDecision) => {
    const wrong = kind === "change" ? changeTextProblem(text) : null;
    setProblem(wrong);
    if (wrong || disabled) return;
    if (await props.onDecide(definition.id, kind, kind === "change" ? text : undefined)) { setText(""); close(); }
  };
  if (current === "approve") return <div className="request-decide">
    <p>Approve this definition? It cannot be changed afterwards.{build ? ` ${builderName(build)} then writes the code from ${cleanLine(build.baseBranch, 255)}, and TermLoop opens a pull request.` : ""}</p>
    <div className="access-actions">
      <button type="button" className="button primary" disabled={disabled} onClick={() => void decide("approve")}>{build ? "Yes, approve and build" : "Yes, approve it"}</button>
      <button type="button" className="button" onClick={close}>Not yet</button>
    </div>
  </div>;
  if (current === "change") return <form
    className="request-decide access-form" onSubmit={(event) => { event.preventDefault(); void decide("change"); }}
    // Escape would leave the page.
    onKeyDown={(event) => { if (event.key === "Escape") { event.preventDefault(); close(); } }}
  >
    <label htmlFor={`${id}-text`}>What should change?</label>
    <textarea id={`${id}-text`} ref={box} className="setup-select" rows={4} value={text} disabled={disabled} aria-invalid={problem ? true : undefined} aria-describedby={`${id}-hint${problem ? ` ${id}-problem` : ""}`} onChange={(event) => setText(event.target.value)} />
    <p id={`${id}-hint`} className="field-hint">The agent answers in {props.channel}, where everyone can read it.</p>
    {problem ? <p id={`${id}-problem`} className="access-error" role="alert">{problem}</p> : null}
    <div className="access-actions">
      <button type="submit" className="button primary" disabled={disabled}>Ask the agent</button>
      <button type="button" className="button" onClick={close}>Back</button>
    </div>
  </form>;
  return <div className="request-decide">
    {opened ? <p className="access-notice" role="status">The agent wrote this definition while you were deciding. Read it first.</p> : null}
    <div className="access-actions">
      <button type="button" className="button primary" disabled={disabled} onClick={() => open("approve")}>{build ? "Approve and build" : "Approve"}</button>
      <button type="button" className="button" disabled={disabled} onClick={() => open("change")}>Ask for a change</button>
    </div>
  </div>;
}
