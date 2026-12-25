import { useCallback, useContext, useEffect, useId, useRef, useState } from "react";
import { environmentState, type EnvironmentState } from "../model/environment-state.js";
import { cleanText } from "../model/untrusted.js";
import type { RunEnvironmentPort, RunEnvironmentStatus } from "../state/run-environment.js";
import type { PackageRegistryPort } from "../state/package-registries.js";
import type { Loaded } from "./parts.js";
import { useRegistryPassword } from "./RegistryPassword.js";
import { usePolled } from "./Requests.js";
import { MaySeeDocker, SeeDocker } from "./WaitRemedyLink.js";

/** What this connection may do with Projects' environments. */
export type RunEnvironmentAccess = Readonly<{ port: RunEnvironmentPort | null; /** Passwords of package registries; for admins. */ registries?: PackageRegistryPort | null; admin: boolean; connected: boolean }>;

/** Where other parts of the settings page point to. */
export const ENVIRONMENT_SECTION_ID = "run-environment";

const works = (status: RunEnvironmentStatus) => environmentState(status)?.working === true;

/** Reads it, and again by itself; sooner while the server works on it. */
export function useRunEnvironment(projectId: string, { port, connected }: RunEnvironmentAccess, changed: unknown) {
  const read = useCallback(() => port!.read(projectId), [port, projectId]);
  return usePolled(port && connected ? read : null, works, changed);
}

/** Over a Project's pages while its agents cannot build and test there. */
export function EnvironmentLine(props: { projectId: string; access: RunEnvironmentAccess; changed: unknown; /** The page says already that Docker is not there. */ dockerTold: boolean }) {
  const { projectId, access } = props;
  const { state: status, again } = useRunEnvironment(projectId, access, props.changed);
  const [open, setOpen] = useState(false);
  const id = useId();
  const state = status.kind === "ready" ? environmentState(status.value) : null;
  const place = useRef<HTMLParagraphElement>(null);
  const password = useRegistryPassword(state?.registry ?? null, access, place, again);
  if (!state?.open || state.docker && props.dockerTold) return null;
  return <div className="environment-line">
    <p role="status" tabIndex={-1} ref={place}>{password.told ?? state.line}{password.act}{state.why && !password.told ? <> <button type="button" className="link-button" aria-expanded={open} aria-controls={id} onClick={() => setOpen(!open)}>Why?</button></> : null}<DockerLink state={state} /></p>
    {password.form}
    {state.why && !password.told ? <div id={id} hidden={!open}><p>{state.why}</p><Tried key={state.line} state={state} projectId={projectId} access={access} onChanged={again} /></div> : null}
  </div>;
}

function DockerLink({ state }: { state: EnvironmentState }) {
  return useContext(MaySeeDocker) && state.docker ? <> <SeeDocker /></> : null;
}

/** The same in the Project's settings, where every state is said. `opened`
    when the link here named it. */
export function EnvironmentSection(props: { projectId: string; access: RunEnvironmentAccess; status: Loaded<RunEnvironmentStatus>; opened: boolean; onChanged: () => Promise<void> }) {
  const { status, opened } = props;
  const section = useRef<HTMLElement>(null);
  const known = status.kind !== "loading";
  // Not before its place on the page is known.
  useEffect(() => {
    if (!opened || !known) return;
    section.current?.scrollIntoView?.();
    section.current?.focus({ preventScroll: true });
  }, [opened, known]);
  const state = status.kind === "ready" ? environmentState(status.value) : null;
  const password = useRegistryPassword(state?.registry ?? null, props.access, section, props.onChanged);
  if (status.kind === "ready" && !state) return null;
  return <section id={ENVIRONMENT_SECTION_ID} className="detail-section" tabIndex={-1} ref={section}>
    <h3 className="section-title">Building and testing</h3>
    {status.kind === "loading" ? <p className="quiet" aria-busy="true">Loading…</p>
      : status.kind === "failed" ? <p className="access-error" role="alert">{status.message}</p>
        : <>
          <p role="status">{password.told ?? (state!.registry ? state!.line : state!.why ?? state!.line)}{password.act}<DockerLink state={state!} /></p>
          {password.form}
          {state!.registry && state!.why && !password.told ? <p>{state!.why}</p> : null}
          <Tried key={state!.line} state={state!} projectId={props.projectId} access={props.access} onChanged={props.onChanged} />
        </>}
  </section>;
}

const REFUSALS: Readonly<Record<string, string>> = {
  alreadyRunning: "The server is preparing it already.",
  notManaged: "It was set up by hand or turned off, so the server leaves it as it is.",
};

/** What was tried, and beginning anew. A new one for every line: what was
    asked for is over once the server says something else. */
function Tried(props: { state: EnvironmentState; projectId: string; access: RunEnvironmentAccess; onChanged: () => Promise<void> }) {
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
  const { attempts } = state;
  return <>
    {/* One alone is what the reason says. */}
    {attempts.length > 1 || attempts.some(({ output }) => admin && output) ? <ul className="environment-attempts" aria-label="What was tried">{attempts.map(({ words, output }, index) => <li key={index}>
      {admin && output ? <details><summary>{words}</summary><pre className="team-instructions">{cleanText(output, 9_000)}</pre></details> : words}
    </li>)}</ul> : null}
    {!admin || !state.again ? null : asked ? <p className="quiet" role="status">The server begins anew.</p>
      : <div className="access-actions"><button type="button" className="button" disabled={busy || !connected} aria-busy={busy || undefined} onClick={retry}>{state.again}</button></div>}
    {error ? <p className="access-error" role="alert">{error}</p> : null}
  </>;
}
