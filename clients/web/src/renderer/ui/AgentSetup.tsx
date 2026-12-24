import { useEffect, useId, useRef, useState, useSyncExternalStore, type ReactNode, type RefObject } from "react";
import { cleanLine, httpsUrl } from "../model/untrusted.js";
import { AgentSetupFlow, type AgentSetupPort, type AgentSetupState, type ProgramSetup } from "../state/agent-setup.js";
import type { SetupAgent } from "../state/server-readiness.js";
import { CheckRow } from "./readiness.js";

/** What an admin may do on the Runtimes page. */
export type AgentSetupControls = Readonly<{
  port: AgentSetupPort;
  connected: boolean;
  /** The list is being read again, so what a program needs may be old. */
  checking: boolean;
  /** Something ended: read the list again. */
  onEnded: () => void;
}>;

/** One program on the Runtimes page, with what an admin can do about it. */
export function ProgramRow(props: { agent: SetupAgent; setup: ProgramSetup; controls: AgentSetupControls; /** Another row to put it in. */ row?: (parts: Readonly<{ button: ReactNode; progress: ReactNode; working: boolean; failed: boolean }>) => ReactNode }) {
  const { agent, setup, controls } = props;
  const { connected } = controls;
  const ended = useRef(controls.onEnded);
  ended.current = controls.onEnded;
  const [flow] = useState(() => new AgentSetupFlow(controls.port, setup.program, () => ended.current()));
  const state = useSyncExternalStore(flow.subscribe, flow.getState, flow.getState);
  useEffect(() => {
    if (!connected) return;
    flow.open();
    return () => flow.close();
  }, [flow, connected]);
  useEffect(() => flow.adopt(setup.operation), [flow, setup.operation]);

  const box = useRef<HTMLDivElement>(null);
  const field = useRef<HTMLInputElement>(null);
  const pressed = useRef(false);
  const stage = state.kind === "running" && state.operation.acceptsCode ? "code" : state.kind;
  useEffect(() => {
    // What had the focus may be gone. One that is elsewhere stays there.
    const focused = document.activeElement;
    if (!pressed.current || (focused && focused !== document.body && !box.current?.contains(focused))) return;
    if (stage === "code") field.current?.focus();
    else if (!focused || focused === document.body) box.current?.focus();
  }, [stage]);

  const { action } = setup;
  const working = state.kind === "starting" || state.kind === "running";
  const again = state.kind === "ended" && state.outcome !== "succeeded" && state.outcome !== "cancelled" && state.action === action;
  const verb = action === "install" ? "Install" : "Sign in";
  const button = action && !working && !setup.blocked ? <button
    type="button" className={`button ${props.row ? "primary" : "setup-small"}`} disabled={!connected || controls.checking}
    aria-label={again ? `Try again: ${verb.toLowerCase()} ${agent.label}` : `${verb} ${agent.label}`}
    onClick={() => { pressed.current = true; void flow.start(action); }}
  >{again ? "Try again" : verb}</button> : null;
  const progress = <div ref={box} className="agent-setup" tabIndex={-1} role="group" aria-label={`Setting up ${agent.label}`}>
    <SetupProgress
      label={agent.label} state={state} blocked={working ? null : setup.blocked} connected={connected} field={field}
      onSubmit={(code) => { pressed.current = true; return flow.submit(code); }}
      onCancel={() => { pressed.current = true; void flow.cancel(); }}
    />
  </div>;
  return props.row ? props.row({ button, progress, working, failed: again }) : <CheckRow check={agent.check} fix={action ? null : undefined} action={button}>{progress}</CheckRow>;
}

/** What is going on now, in one line. */
function progressWords(label: string, state: AgentSetupState): string {
  if (state.kind === "idle") return "";
  if (state.kind === "ended") return state.outcome === "succeeded" || state.outcome === "cancelled" ? state.message : "";
  if (state.kind === "running" && state.sending === "cancel") return "Cancelling…";
  const action = state.kind === "starting" ? state.action : state.operation.action;
  if (action === "install") return `Installing ${label} on the server. This can take a few minutes.`;
  if (state.kind === "starting" || state.operation.phase === "starting") return `Getting the sign-in page of ${label}…`;
  if (state.operation.userCode) return "Waiting for you to approve the sign-in.";
  return state.sending === "code" || !state.operation.acceptsCode ? "Checking the code…" : "Waiting for the code.";
}

export function SetupProgress(props: { label: string; state: AgentSetupState; blocked: string | null; connected: boolean; field: RefObject<HTMLInputElement | null>; /** Answers what is wrong with the code when it was not sent. */ onSubmit: (code: string) => string | null; onCancel: () => void }) {
  const { label, state, connected } = props;
  const running = state.kind === "running" ? state : null;
  const cancel = running ? <button type="button" className="button setup-small" disabled={!connected || running.sending !== null} aria-label={`Cancel setting up ${label}`} onClick={props.onCancel}>Cancel</button> : null;
  const failed = state.kind === "ended" && (state.outcome === "failed" || state.outcome === "expired") && !props.blocked;
  return <>
    {/* Stays in place, so a screen reader hears each change. */}
    <p role="status" className="quiet">{props.blocked ?? progressWords(label, state)}</p>
    {failed ? <p className="access-error" role="alert">{state.message}</p> : null}
    {running?.operation.acceptsCode && running.sending !== "cancel"
      ? <CodeForm label={label} page={httpsUrl(running.operation.verificationUrl)} busy={running.sending === "code"} problem={running.problem} connected={connected} field={props.field} cancel={cancel} onSubmit={props.onSubmit} />
      : running ? <>
        {running.operation.userCode && running.sending !== "cancel" ? <DeviceCode label={label} page={httpsUrl(running.operation.verificationUrl)} code={running.operation.userCode} /> : null}
        {running.problem ? <p className="access-error" role="alert">{running.problem}</p> : null}
        <div className="access-actions">{cancel}</div>
      </> : null}
  </>;
}

function SignInPage(props: { label: string; page: string | null }) {
  return props.page
    ? <p><a href={props.page} target="_blank" rel="noopener noreferrer">Open the {props.label} sign-in page</a></p>
    : <p className="access-error">The server sent no sign-in page that is safe to open. Cancel and try again.</p>;
}

/** Some programs show a code to type on their page and need nothing back. */
function DeviceCode(props: { label: string; page: string | null; code: string }) {
  return <>
    <SignInPage label={props.label} page={props.page} />
    <p>Enter this code there and approve: <strong className="setup-command">{cleanLine(props.code, 128)}</strong></p>
  </>;
}

/** Takes the code from the sign-in page. The field is uncontrolled and
    emptied the moment it is read, so the code stays in no state, address or
    storage of this page. */
function CodeForm(props: { label: string; page: string | null; busy: boolean; problem: string | null; connected: boolean; field: RefObject<HTMLInputElement | null>; cancel: ReactNode; onSubmit: (code: string) => string | null }) {
  const { busy, field } = props;
  const [wrong, setWrong] = useState<string | null>(null);
  const id = useId();
  const problem = wrong ?? props.problem;
  const submit = () => {
    const input = field.current;
    if (!input || busy || !props.connected) return;
    const code = input.value;
    input.value = "";
    setWrong(props.onSubmit(code));
  };
  return <>
    <SignInPage label={props.label} page={props.page} />
    <p id={`${id}-hint`}>Approve there, then paste the code here.</p>
    <form className="access-form" onSubmit={(event) => { event.preventDefault(); submit(); }}>
      <label htmlFor={`${id}-code`}>Code from the sign-in page</label>
      <input ref={field} id={`${id}-code`} type="password" autoComplete="off" autoCapitalize="none" spellCheck={false} readOnly={busy} aria-invalid={problem ? true : undefined} aria-describedby={`${id}-hint${problem ? ` ${id}-error` : ""}`} />
      {problem ? <p id={`${id}-error`} className="access-error" role="alert">{problem}</p> : null}
      <div className="access-actions">
        <button type="submit" className="button primary setup-small" disabled={!props.connected || busy} aria-busy={busy || undefined}>Finish</button>
        {props.cancel}
      </div>
    </form>
  </>;
}
