import { useCallback, useEffect, useRef, useState } from "react";
import type { ContainerCapacityDto, ContainerEngineGetResult } from "@termloop/contract/current";
import { dockerFinding, dockerProjects, dockerRuns, dockerWarning, memoryUse, type DockerProjectRow, type DockerReason, type DockerRunRow, type DockerStep } from "../model/docker-model.js";
import { dockerDown } from "../model/docker-down.js";
import { lastResize, resizeRows, resizeTarget, type ResizeRow } from "../model/docker-resize.js";
import { formatTimestamp } from "../model/duration.js";
import type { DockerPort } from "../state/docker.js";
import type { HealthSpan } from "../state/health.js";
import type { TeamsSnapshot } from "../state/teams-snapshot.js";
import { DockerChat } from "./DockerChat.js";
import { DockerLimits } from "./DockerLimits.js";
import { Resize, ResizeProgress } from "./DockerResize.js";
import { SpanChoice } from "./Health.js";
import { MeasureChart } from "./HealthChart.js";
import { StatusIcon } from "./icons.js";
import { PageHead, StatePanel } from "./parts.js";
import { usePolled } from "./Requests.js";

export type DockerAccess = Readonly<{ port: DockerPort | null; admin: boolean; connected: boolean; /** Tells the menu what the page read. */ onCapacity: (value: ContainerCapacityDto) => void }>;

/** As many of the last runs as are listed at first. */
const RUNS_SHOWN = 10;

type Read = Readonly<{ span: HealthSpan; engine: ContainerEngineGetResult }>;
/** Something goes on that is worth reading again soon. */
const goesOn = ({ engine }: Read) => dockerDown(engine.capacity.runtime) !== null || engine.resize?.change !== undefined || engine.runs.some((run) => run.finishedAtEpochMs === undefined);

/** Whether the container engine is big enough, and the agent that explains
    it. For admins. */
export function DockerView(props: { access: DockerAccess; snapshot: TeamsSnapshot; now: number }) {
  const { port, admin, connected, onCapacity } = props.access;
  const [span, setSpan] = useState<HealthSpan>("day");
  const read = useCallback(() => port!.get(span).then((answer) => answer.ok ? { ok: true as const, value: { span, engine: answer.value } } : answer), [port, span]);
  const { state, again } = usePolled(port && admin && connected ? read : null, goesOn, props.snapshot.observedAtEpochMs);
  const capacity = state.kind === "ready" ? state.value.engine.capacity : null;
  useEffect(() => { if (capacity) onCapacity(capacity); }, [capacity, onCapacity]);
  const chat = useRef<HTMLElement>(null);
  const none = !port ? <StatePanel title="Not available here"><p>This source does not measure Docker.</p></StatePanel>
    : !admin ? <StatePanel title="Only an admin can see this"><p>This device can only view. Ask the server's owner for an admin pairing code.</p></StatePanel> : null;
  return <>
    <PageHead crumbs={[{ label: "Docker" }]}>{!none && state.kind === "ready" ? <SpanChoice span={span} onSpan={setSpan} /> : null}</PageHead>
    <h2 className="visually-hidden">Docker</h2>
    {none ? <div className="page-body">{none}</div> : <div className="docker">
      <div className="docker-facts">
        {state.kind === "failed" ? <p className="access-error health-note" role="alert">{state.message}</p>
          : state.kind === "loading" ? <p className="quiet health-note" role="status">Reading what Docker has…</p>
            : <DockerFacts read={state.value} port={port!} connected={connected} snapshot={props.snapshot} onChanged={again} onAsk={() => chat.current?.querySelector("textarea")?.focus()} />}
      </div>
      <DockerChat ref={chat} port={port!} connected={connected} capacity={capacity} snapshot={props.snapshot} now={props.now} onApplied={() => void again()} />
    </div>}
  </>;
}

function DockerFacts(props: { read: Read; port: DockerPort; connected: boolean; snapshot: TeamsSnapshot; onChanged: () => Promise<void>; onAsk: () => void }) {
  const { read: { span, engine }, snapshot } = props;
  const { resize, nowEpochMs: now } = engine;
  const [all, setAll] = useState(false);
  const [limiting, setLimiting] = useState(false);
  const changeLimits = engine.limits ? () => setLimiting(true) : null;
  const down = dockerDown(engine.capacity.runtime) !== null;
  const failed = down ? lastResize(resize, now) : null;
  const { headline, others, advice, steps, aside } = dockerFinding(engine.capacity, snapshot, now, resize?.currentMb);
  const changes = resizeRows(resize, now);
  const memory = memoryUse(engine, span);
  const projects = dockerProjects(engine, snapshot);
  const runs = dockerRuns(engine, snapshot);
  return <>
    <section className="docker-finding" aria-labelledby="docker-finding">
      {resize?.change ? <ResizeProgress change={resize.change} port={props.port} connected={props.connected} now={now} onChanged={props.onChanged} /> : <>
        <h3 id="docker-finding">{dockerWarning(engine.capacity) ? <span className="status-dot" /> : null}<Said reason={headline} onLimits={changeLimits} /></h3>
        {others.map((reason) => <p key={reason.text}><Said reason={reason} onLimits={changeLimits} /></p>)}
        {advice ? <p className="docker-advice">{advice}</p> : null}
        {down ? <>
          {failed?.failed ? <p className="access-notice" role="status">{failed.text}</p> : null}
          <ByHand steps={steps} />
          <p>{aside}</p>
        </> : <Resize resize={resize} target={steps.length ? resizeTarget(resize, engine.capacity.sizing) : null} port={props.port} connected={props.connected} now={now} onChanged={props.onChanged}>
          {steps.length ? <ByHand steps={steps} /> : null}
        </Resize>}
      </>}
      <button type="button" className="button docker-ask" onClick={props.onAsk}>Ask about it</button>
    </section>
    <section aria-labelledby="docker-memory">
      <header className="group-head"><h3 id="docker-memory">Memory in use</h3>{memory.chart && memory.limit ? <span className="health-key docker-key"><span aria-hidden="true" />What Docker has, {memory.limit}</span> : null}</header>
      <div className="measure-row">
        <div><p className="measure-value">{memory.value}</p><p className="measure-words">{memory.words}</p></div>
        {memory.chart ? <MeasureChart row={{ name: "Memory in use", unit: "memory", leaking: false }} chart={memory.chart} /> : null}
      </div>
    </section>
    {engine.limits ? <DockerLimits limits={engine.limits} port={props.port} connected={props.connected} editing={limiting} onEditing={setLimiting} onChanged={props.onChanged} /> : null}
    {projects.length ? <section aria-labelledby="docker-projects">
      <header className="group-head"><h3 id="docker-projects">What the heaviest command needs</h3></header>
      <ul className="rows">{projects.map((row) => <ProjectNeeds key={row.projectId} row={row} />)}</ul>
    </section> : null}
    {runs.length ? <section aria-labelledby="docker-runs">
      <header className="group-head"><h3 id="docker-runs">Last runs</h3></header>
      <ul className="rows">{(all ? runs : runs.slice(0, RUNS_SHOWN)).map((row) => <UsedRow key={row.key} row={row} />)}</ul>
      {all || runs.length <= RUNS_SHOWN ? null : <p className="runs-more"><button type="button" className="button" onClick={() => setAll(true)}>Show {runs.length - RUNS_SHOWN} more</button></p>}
    </section> : null}
    {changes.length ? <section aria-labelledby="docker-changes">
      <header className="group-head"><h3 id="docker-changes">Changes to Docker's memory</h3></header>
      <ul className="rows">{changes.map((row) => <UsedRow key={row.key} row={row} />)}</ul>
    </section> : null}
  </>;
}

function ByHand({ steps }: { steps: readonly DockerStep[] }) {
  return <ol className="docker-steps">{steps.map((step) => <li key={step.text}>{step.text}{step.link ? <> <a className="remedy-link" href={step.link.href} target="_blank" rel="noopener noreferrer">{step.link.label}</a></> : null}
    {step.tools ? <dl>{step.tools.map(({ tool, command, words }) => <div key={tool}><dt>{tool}</dt><dd>{command ? <code className="setup-command">{command}</code> : words}</dd></div>)}</dl> : null}
  </li>)}</ol>;
}

function Said({ reason, onLimits }: { reason: DockerReason; onLimits: (() => void) | null }) {
  return <span>{reason.text}{reason.byLimits && onLimits ? <> <button type="button" className="link-button remedy-link" onClick={onLimits}>Change the limit</button></> : null}</span>;
}

function ProjectNeeds({ row }: { row: DockerProjectRow }) {
  return <li className="need-row">
    <h4>{row.name}</h4>
    <p className={`need-size${row.low ? " low" : ""}`}>{row.needs}</p>
    <p className="need-basis">{row.basis}</p>
  </li>;
}

/** One of the last runs, or of the changes to Docker's memory. */
function UsedRow({ row }: { row: ResizeRow & Partial<Pick<DockerRunRow, "href" | "memory" | "killed">> }) {
  return <li><div className="row used-row">
    <StatusIcon tone={row.tone} />
    <p className="used-title">{row.href ? <a className="stretched" href={row.href}>{row.title}</a> : row.title}</p>
    <p className="used-about">{row.about}</p>
    <p className={`used-memory${row.killed ? " low" : ""}`}>{row.memory}{row.killed ? <span className="used-killed">{row.memory ? ", ran out" : "Ran out of memory"}</span> : null}</p>
    <p className="used-result">{row.result}</p>
    <time className="used-when" dateTime={new Date(row.at).toISOString()} title={formatTimestamp(row.at)}>{row.ago}</time>
  </div></li>;
}
