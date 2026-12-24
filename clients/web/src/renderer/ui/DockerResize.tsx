import { useState, type ReactNode } from "react";
import type { ContainerEngineChangeDto, ContainerEngineOtherContainersDto, ContainerEngineResizeDto } from "@termloop/contract/current";
import { RESTARTS } from "../model/docker-model.js";
import { lastResize, otherContainersLine, resizeProblem, resizeSteps, type ResizeStep } from "../model/docker-resize.js";
import { formatMemory } from "../model/health-model.js";
import type { DockerPort, ResizeAnswer } from "../state/docker.js";
import { StatusIcon } from "./icons.js";

type Asked = Readonly<{ port: DockerPort; connected: boolean; now: number; onChanged: () => Promise<void> }>;

/** One request at a time, and what the server said against it. */
function useAsk(onChanged: () => Promise<void>) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const ask = (what: () => Promise<ResizeAnswer>, then?: (answer: ResizeAnswer) => void) => {
    if (busy) return;
    setBusy(true);
    setError(null);
    void what().then(async (answer) => {
      then?.(answer);
      if (!answer.ok && !answer.otherContainers) setError(answer.message);
      await onChanged();
      setBusy(false);
    });
  };
  return { busy, error, ask };
}

/** Lets the server set Docker's memory. The children are the steps by hand,
    which stand open while the server cannot do it. */
export function Resize(props: Asked & { resize: ContainerEngineResizeDto | undefined; /** What the button sets it to; null for none. */ target: number | null; children: ReactNode }) {
  const { resize, target, port, now } = props;
  const { busy, error, ask } = useAsk(props.onChanged);
  const [others, setOthers] = useState<Readonly<{ memoryMb: number; found: ContainerEngineOtherContainersDto; again: boolean }> | null>(null);
  const last = lastResize(resize, now);
  const previous = resize?.possible ? resize.previousMb : undefined;
  const problem = props.children ? resizeProblem(resize) : null;
  const disabled = busy || !props.connected;
  const set = (memoryMb: number, confirmed?: readonly string[]) => ask(() => port.resize(memoryMb, confirmed), ({ otherContainers: found }) => setOthers(found ? { memoryMb, found, again: confirmed !== undefined } : null));
  const act = (memoryMb: number) => `Set Docker to ${formatMemory(memoryMb)}`;
  if (!last && target === null && previous === undefined && !props.children && !error) return null;
  return <div className="docker-resize">
    {last?.failed ? <p className="access-notice" role="status">{last.text}</p> : last ? <p className="quiet" role="status">{last.text}</p> : null}
    {others ? <OtherContainers found={others.found} again={others.again} act={act(others.memoryMb)} disabled={disabled} onAgree={() => set(others.memoryMb, others.found.names)} onBack={() => setOthers(null)} />
      : target !== null || previous !== undefined ? <>
        <div className="access-actions">
          {target === null ? null : <button type="button" className="button primary" disabled={disabled} aria-busy={busy || undefined} onClick={() => set(target)}>{act(target)}</button>}
          {previous === undefined || previous === target ? null : <button type="button" className="button" disabled={disabled} onClick={() => set(previous)}>Set it back to {formatMemory(previous)}</button>}
        </div>
        <p className="quiet">{RESTARTS}</p>
      </> : null}
    {error ? <p className="access-error" role="alert">{error}</p> : null}
    {problem ? <p className="quiet">{problem}</p> : null}
    {!props.children ? null : target === null ? props.children : <details open={last?.failed || undefined}><summary>Do it yourself</summary>{props.children}</details>}
  </div>;
}

/** A change under way, in place of what is wrong. */
export function ResizeProgress(props: Asked & { change: ContainerEngineChangeDto }) {
  const { change, port } = props;
  const { busy, error, ask } = useAsk(props.onChanged);
  return <>
    <h3 id="docker-finding" role="status">Setting Docker from {formatMemory(change.fromMb)} to {formatMemory(change.toMb)}.</h3>
    <p>No new run starts until this is done. You can leave this page.</p>
    <ResizeSteps steps={resizeSteps(change, props.now)} />
    {change.canCancel ? <div className="access-actions"><button type="button" className="button" disabled={busy || !props.connected} aria-busy={busy || undefined} onClick={() => ask(() => port.resizeCancel(change.id))}>Call off</button></div> : null}
    {error ? <p className="access-error" role="alert">{error}</p> : null}
  </>;
}

const STEP_TONES = { done: "passed", ended: "blocked", next: "pending" } as const;
const STANDINGS: Record<ResizeStep["standing"], string> = { done: "done", now: "working", ended: "stopped here", next: "" };

function ResizeSteps(props: { steps: readonly ResizeStep[] }) {
  return <ol className="setup-steps">{props.steps.map(({ label, standing }) => <li key={label} className={standing} aria-current={standing === "now" ? "step" : undefined}>
    {standing === "now" ? <i className="spinner" aria-hidden="true" /> : <StatusIcon tone={STEP_TONES[standing]} />}
    <div>{label}{STANDINGS[standing] ? <span>{STANDINGS[standing]}</span> : null}</div>
  </li>)}</ol>;
}

/** Containers of others stop with Docker, so the admin agrees to exactly
    these first. */
export function OtherContainers(props: { found: ContainerEngineOtherContainersDto; /** They are not those agreed to a moment ago. */ again: boolean; act: string; disabled: boolean; onAgree: () => void; onBack: () => void }) {
  const { found } = props;
  return <div className="docker-others" role="group" aria-label="Other containers">
    {props.again ? <p role="status">Other containers run now than a moment ago. Look again.</p> : null}
    <p className="docker-names"><strong>{otherContainersLine(found)}</strong></p>
    <p className="quiet">{found.count === 1 ? "It is not TermLoop's, and TermLoop does not start it again." : "They are not TermLoop's, and TermLoop does not start them again."}</p>
    <div className="access-actions">
      <button type="button" className="button primary" disabled={props.disabled} onClick={props.onAgree}>{props.act} and stop {found.count === 1 ? "it" : `these ${found.count}`}</button>
      <button type="button" className="button" disabled={props.disabled} onClick={props.onBack}>Back</button>
    </div>
  </div>;
}
