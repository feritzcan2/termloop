import { useCallback, useContext, useEffect, useId, useRef, useState } from "react";
import { environmentState, keptWords, type EnvironmentState } from "../model/environment-state.js";
import { formatAgo } from "../model/duration.js";
import { cleanText } from "../model/untrusted.js";
import type { RunEnvironmentPort, RunEnvironmentStatus } from "../state/run-environment.js";
import type { PackageRegistryPort } from "../state/package-registries.js";
import { routeHref } from "../state/route.js";
import { AgentDockerSetting } from "./AgentDocker.js";
import { StatusIcon } from "./icons.js";
import type { Loaded } from "./parts.js";
import { useRegistryPassword, type PasswordOffer } from "./RegistryPassword.js";
import { usePolled } from "./Requests.js";
import { MaySeeDocker, SeeDocker } from "./WaitRemedyLink.js";

/** What this connection may do with Projects' environments. */
export type RunEnvironmentAccess = Readonly<{ port: RunEnvironmentPort | null; /** Passwords of package registries; for admins. */ registries?: PackageRegistryPort | null; admin: boolean; connected: boolean }>;

/** Where other parts of the settings page point to. */
export const ENVIRONMENT_SECTION_ID = "run-environment";

/** Before that nobody wonders whether to do something. */
const LONG_MS = 60_000;

const works = (status: RunEnvironmentStatus) => environmentState(status)?.working === true;

/** Reads it, and again by itself; sooner while the server works on it. */
export function useRunEnvironment(projectId: string, { port, connected }: RunEnvironmentAccess, changed: unknown) {
  const read = useCallback(() => port!.read(projectId), [port, projectId]);
  return usePolled(port && connected ? read : null, works, changed);
}

/** Over a Project's pages while its agents cannot build and test there. What
    only goes on is said in the menu. */
export function EnvironmentLine(props: { projectId: string; access: RunEnvironmentAccess; changed: unknown; /** The page says already that Docker is not there. */ dockerTold: boolean }) {
  const { projectId, access } = props;
  const { state: status, again } = useRunEnvironment(projectId, access, props.changed);
  const [open, setOpen] = useState(false);
  const id = useId();
  const state = status.kind === "ready" ? environmentState(status.value) : null;
  const place = useRef<HTMLParagraphElement>(null);
  const password = useRegistryPassword(state?.registry ?? null, access, place, again);
  const shown = state?.open === true && !state.working && !(state.docker && props.dockerTold);
  // The button that was pressed is gone with the line: the page has the focus.
  const before = useRef(shown);
  useEffect(() => {
    if (before.current && !shown && document.activeElement === document.body) document.getElementById("content")?.focus({ preventScroll: true });
    before.current = shown;
  }, [shown]);
  if (!state || !shown) return null;
  return <div className="environment-line">
    <p role="status" tabIndex={-1} ref={place}>{password.told ?? state.line}{password.others ? ` ${password.others}` : null}{password.button ? <> <button type="button" className="link-button" aria-expanded={password.button.open} aria-controls={password.button.controls} onClick={password.button.toggle}>{password.button.label}</button></> : null}{state.why && !password.told ? <> <button type="button" className="link-button" aria-expanded={open} aria-controls={id} onClick={() => setOpen(!open)}>Why?</button></> : null}<DockerLink state={state} /></p>
    {password.form}
    {state.why && !password.told ? <div id={id} hidden={!open}><p>{state.why}</p><Attempts projectId={projectId} attempts={state.attempts} admin={access.admin} /><Again key={state.line} state={state} projectId={projectId} access={access} onChanged={again} /></div> : null}
  </div>;
}

function DockerLink({ state }: { state: EnvironmentState }) {
  return useContext(MaySeeDocker) && state.docker ? <> <SeeDocker /></> : null;
}

/** The same in the Project's settings, where every state is said. `opened`
    when the link here named it. */
export function EnvironmentSection(props: { projectId: string; access: RunEnvironmentAccess; status: Loaded<RunEnvironmentStatus>; opened: boolean; onChanged: () => Promise<void>; now: number }) {
  const { status, opened, access } = props;
  const section = useRef<HTMLElement>(null);
  const known = status.kind !== "loading";
  // Not before its place on the page is known.
  useEffect(() => {
    if (!opened || !known) return;
    section.current?.scrollIntoView?.();
    section.current?.focus({ preventScroll: true });
  }, [opened, known]);
  const state = status.kind === "ready" ? environmentState(status.value) : null;
  const password = useRegistryPassword(state?.registry ?? null, access, section, props.onChanged, true);
  if (status.kind === "ready" && !state) return null;
  return <section id={ENVIRONMENT_SECTION_ID} className="setting-group" tabIndex={-1} ref={section}>
    <h3>Building and testing</h3>
    {status.kind === "loading" ? <p className="setting quiet" aria-busy="true">Loading…</p>
      : status.kind === "failed" ? <p className="access-error" role="alert">{status.message}</p>
        : <><Status state={state!} kept={state!.tone === "passed" ? keptWords(status.value.cache, props.now) : null} password={password} {...props} />{status.value.agentDocker ? <AgentDockerSetting docker={status.value.agentDocker} preparing={status.value.setUp?.state === "running"} projectId={props.projectId} access={access} onChanged={props.onChanged} /> : null}</>}
  </section>;
}

function Status(props: { state: EnvironmentState; kept: string | null; password: PasswordOffer; projectId: string; access: RunEnvironmentAccess; onChanged: () => Promise<void>; now: number }) {
  const { state, password, access } = props;
  const { button } = password;
  const mayDocker = useContext(MaySeeDocker);
  return <div className="setting">
    <div className="setting-words" role="status">
      <p className="setting-status"><StatusIcon tone={password.told ? "evaluating" : state.tone} />{password.told ? "Preparing…" : state.title}</p>
      <p>{password.told ?? state.sentence}{password.others ? ` ${password.others}` : null}{state.since === null ? null : ` Started ${formatAgo(state.since, props.now)}.`}</p>
      {state.agentRunId && !password.told ? <p><AgentRun projectId={props.projectId} id={state.agentRunId}>{state.working ? "Watch the agent" : "See what the setup agent did"}</AgentRun></p> : null}
      {props.kept && !password.told ? <p className="setting-note">{props.kept}</p> : null}
      {state.note && state.since !== null && props.now - state.since >= LONG_MS && !password.told ? <p className="setting-note">{state.note}</p> : null}
    </div>
    {button ? button.open ? null : <button type="button" className="button primary" aria-expanded={false} aria-controls={button.controls} onClick={button.toggle}>{button.label}</button>
      : state.docker && mayDocker ? <a className="button" href={routeHref({ view: "docker" })}>Open Docker</a>
        : <Again key={state.line} state={state} projectId={props.projectId} access={access} onChanged={props.onChanged} />}
    {password.form ? <div className="setting-more" hidden={!button?.open}>{password.form}</div> : null}
    {state.attempts.length && !password.told ? <details className="setting-more setting-details"><summary>Details</summary><Attempts projectId={props.projectId} attempts={state.attempts} admin={access.admin} unfolded /></details> : null}
  </div>;
}

const REFUSALS: Readonly<Record<string, string>> = {
  alreadyRunning: "The server is preparing it already.",
  notManaged: "It was set up by hand or turned off, so the server leaves it as it is.",
};

function AgentRun(props: { projectId: string; id: string; children: string }) {
  return <a href={routeHref({ view: "run", run: { projectId: props.projectId, kind: "setup", id: props.id } })}>{props.children}</a>;
}

/** What was tried; only an admin sees what it printed. */
function Attempts({ projectId, attempts, admin, unfolded }: { projectId: string; attempts: EnvironmentState["attempts"]; admin: boolean; unfolded?: boolean }) {
  const printed = (output: string) => <pre className="team-instructions" tabIndex={0}>{cleanText(output, 9_000)}</pre>;
  return attempts.length ? <ul className="environment-attempts" aria-label="What was tried">{attempts.map(({ words, output, agentRunId }, index) => <li key={index}>
    {!admin || !output ? words : unfolded ? <>{words}{printed(output)}</> : <details><summary>{words}</summary>{printed(output)}</details>}
    {agentRunId ? <> <AgentRun projectId={projectId} id={agentRunId}>See what it did</AgentRun></> : null}
  </li>)}</ul> : null;
}

/** Beginning anew. A new one for every line: what was asked for is over once
    the server says something else. */
function Again(props: { state: EnvironmentState; projectId: string; access: RunEnvironmentAccess; onChanged: () => Promise<void> }) {
  const { state, projectId } = props;
  const { port, admin, connected } = props.access;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [asked, setAsked] = useState(false);
  const retry = () => {
    if (busy || !port) return;
    setBusy(true);
    setError(null);
    void port.retry(projectId, state.takeOver).then(async (result) => {
      if (!result.ok) setError(result.message);
      else if (result.value.accepted) setAsked(true);
      else setError((result.value.refusal && REFUSALS[result.value.refusal]) ?? "The server did not do it.");
      await props.onChanged();
      setBusy(false);
    });
  };
  if (!admin || !state.again) return null;
  return <>
    {asked ? <p className="quiet" role="status">The server begins anew.</p>
      : <button type="button" className="button" disabled={busy || !connected} aria-busy={busy || undefined} onClick={retry}>{state.again}</button>}
    {error ? <p className="access-error setting-more" role="alert">{error}</p> : null}
  </>;
}
