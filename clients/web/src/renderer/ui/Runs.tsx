import { useCallback, useEffect, useId, useMemo, useRef, useState, type ReactNode } from "react";
import type { AgentRunDto } from "@termloop/contract/current";
import { RESULT_LABELS, runAgentChoices, runDays, runView, type RunView } from "../model/run-model.js";
import { formatTimestamp } from "../model/duration.js";
import { cleanLine } from "../model/untrusted.js";
import { runsRoute } from "../state/project-choice.js";
import { routeHref } from "../state/route.js";
import { RUN_RESULTS, withNewest, withOlder, type LoadedRuns, type RunFilter, type RunsPort } from "../state/runs.js";
import type { TeamsSnapshot } from "../state/teams-snapshot.js";
import { Mark } from "./FlowMark.js";
import { Glyph, StatusIcon } from "./icons.js";
import { PageHead, StatePanel } from "./parts.js";

/** What this connection may read of the runs. */
export type RunsAccess = Readonly<{ port: RunsPort | null; connected: boolean }>;

const PAGE = 50;

/** The runs of a filter, read again whenever the server reports a change.
    The owner gives a new filter a new instance. */
function useRuns(access: RunsAccess, filter: RunFilter, limit: number, changed: unknown) {
  const { port, connected } = access;
  const { projectId, agentId, taskId, result } = filter;
  const asked = useMemo<RunFilter>(() => ({ ...(projectId ? { projectId } : {}), ...(agentId ? { agentId } : {}), ...(taskId ? { taskId } : {}), ...(result ? { result } : {}) }), [projectId, agentId, taskId, result]);
  const [runs, setRuns] = useState<LoadedRuns | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const alive = useRef(true);
  useEffect(() => { alive.current = true; return () => { alive.current = false; }; }, []);
  useEffect(() => {
    if (!port || !connected) return;
    let current = true;
    void port.list(asked, { limit }).then((answer) => {
      if (!current) return;
      setError(answer.ok ? null : answer.message);
      if (answer.ok) setRuns((known) => withNewest(known, answer.value));
    });
    return () => { current = false; };
  }, [port, connected, asked, limit, changed]);
  const next = runs?.next ?? null;
  const older = useCallback(() => {
    if (!port || !next) return;
    setBusy(true);
    void port.list(asked, { limit, cursor: next }).then((answer) => {
      if (!alive.current) return;
      setBusy(false);
      setError(answer.ok ? null : answer.message);
      if (answer.ok) setRuns((known) => known && withOlder(known, next, answer.value));
    });
  }, [port, asked, limit, next]);
  return { runs, error, busy, older };
}

/** Every run of an agent, in one Project or in all. */
export function RunsView(props: { snapshot: TeamsSnapshot; access: RunsAccess; filter: RunFilter; canAsk: boolean; now: number }) {
  const { snapshot, access, filter, now } = props;
  return <>
    <PageHead crumbs={[{ label: "Runs" }]}>
      {props.canAsk ? <a className="button" href={routeHref({ view: "newWork" })}><Glyph name="add" />Give an agent work</a> : null}
    </PageHead>
    <h2 className="visually-hidden">Runs</h2>
    {!access.port ? <div className="page-body"><StatePanel title="Not available here"><p>This source lists no runs.</p></StatePanel></div> : <>
      <RunFilters snapshot={snapshot} filter={filter} />
      <FilteredRuns key={routeHref({ view: "runs", filter })} snapshot={snapshot} access={access} filter={filter} now={now} />
    </>}
  </>;
}

function FilteredRuns(props: { snapshot: TeamsSnapshot; access: RunsAccess; filter: RunFilter; now: number }) {
  const { snapshot, access, filter, now } = props;
  const { runs, error, busy, older } = useRuns(access, filter, PAGE, snapshot.observedAtEpochMs);
  return <>
    {error ? <p className="access-error runs-error" role="alert">{error}</p> : null}
    {!runs ? error ? null : <p className="quiet runs-note" role="status">Reading the runs…</p>
      : runs.current.length || runs.entries.length ? <RunRows runs={runs} snapshot={snapshot} now={now} oneProject={filter.projectId !== undefined} />
        : filter.agentId || filter.taskId || filter.result ? <StatePanel title="No runs like that"><p>No kept run matches these filters.</p><p><a href={routeHref(runsRoute(filter.projectId ?? null))}>Show every run</a></p></StatePanel>
          : <StatePanel title="No runs yet"><p>Every time an agent checks, fixes or does something, it is listed here.</p></StatePanel>}
    {runs?.next ? <p className="runs-more"><button type="button" className="button" disabled={busy || !access.connected} aria-busy={busy || undefined} onClick={older}>{busy ? "Reading…" : "Show older runs"}</button></p> : null}
  </>;
}

/** The newest runs of an agent, on its own page. */
export function RecentRuns(props: { snapshot: TeamsSnapshot; access: RunsAccess; filter: RunFilter; now: number; empty: string }) {
  const { runs, error } = useRuns(props.access, props.filter, 10, props.snapshot.observedAtEpochMs);
  if (!props.access.port) return <p className="quiet">This source lists no runs.</p>;
  if (error) return <p className="access-error" role="alert">{error}</p>;
  if (!runs) return <p className="quiet" aria-busy="true">Reading the runs…</p>;
  if (!runs.current.length && !runs.entries.length) return <p className="quiet">{props.empty}</p>;
  return <>
    <RunRows runs={runs} snapshot={props.snapshot} now={props.now} />
    <p className="runs-all"><a href={routeHref({ view: "runs", filter: props.filter })}>See all its runs</a></p>
  </>;
}

/** Each choice is a link of its own, so the back button undoes it. The Project
    is chosen in the menu. */
function RunFilters(props: { snapshot: TeamsSnapshot; filter: RunFilter }) {
  const { snapshot, filter } = props;
  const id = useId();
  const choose = (change: Partial<Record<keyof RunFilter, string>>) => {
    const chosen = Object.fromEntries(Object.entries({ ...filter, ...change }).filter(([, value]) => value));
    window.location.hash = routeHref({ view: "runs", filter: chosen as RunFilter });
  };
  const select = (name: "agentId" | "result", label: string, all: string, options: readonly Readonly<{ id: string; name: string }>[]) => <>
    <label className="visually-hidden" htmlFor={`${id}-${name}`}>{label}</label>
    <select id={`${id}-${name}`} className="setup-select" value={filter[name] ?? ""} onChange={(event) => choose({ [name]: event.target.value })}>
      <option value="">{all}</option>
      {options.map((option) => <option key={option.id} value={option.id}>{option.name}</option>)}
    </select>
  </>;
  const change = filter.taskId ? snapshot.projects.flatMap((project) => project.tasks).find((task) => task.id === filter.taskId)?.title : undefined;
  return <div className="runs-filters" role="group" aria-label="Which runs">
    {select("agentId", "Agent", "All agents", runAgentChoices(snapshot, filter))}
    {select("result", "Result", "All results", RUN_RESULTS.map((result) => ({ id: result, name: RESULT_LABELS[result] })))}
    {filter.taskId ? <button type="button" className="button runs-change" title="Show the runs of every change" onClick={() => choose({ taskId: "" })}>
      <span className="visually-hidden">Only the runs of </span><span className="chip-text">{cleanLine(change, 120) || "One change"}</span><Glyph name="close" /><span className="visually-hidden">Remove this filter</span>
    </button> : null}
  </div>;
}

/** Those not over first, then the others by day. Runs of `oneProject` need
    not name it. */
export function RunRows(props: { runs: LoadedRuns; snapshot: TeamsSnapshot; now: number; oneProject?: boolean }) {
  const { runs, snapshot, now } = props;
  const view = (run: AgentRunDto) => ({ ...runView(run, snapshot, now), ...(props.oneProject ? { projectName: "" } : {}) });
  return <div className="runs">
    {runs.current.length ? <RunGroup label="Now" runs={runs.current.map(view)} /> : null}
    {runDays(runs.entries.map(view), now).map((day) => <RunGroup key={day.day} label={<>{day.label}<span className="runs-zone"> UTC</span></>} runs={day.runs} />)}
  </div>;
}

function RunGroup(props: { label: ReactNode; runs: readonly RunView[] }) {
  return <section>
    <header className="group-head"><h3>{props.label}</h3></header>
    <ul className="rows">{props.runs.map((run) => <RunRow key={`${run.key.kind}:${run.key.id}`} run={run} />)}</ul>
  </section>;
}

function RunRow({ run }: { run: RunView }) {
  const at = formatTimestamp(run.atEpochMs);
  const place = [run.projectName, run.at].filter(Boolean).join(" · ");
  return <li><div className="row run-row">
    <StatusIcon tone={run.tone} />
    <time className="run-time" dateTime={new Date(run.atEpochMs).toISOString()} title={at}>{at.slice(11, 16)}</time>
    <p className="run-agent" title={run.agentName}><Mark mark={run.mark} /><span>{run.agentName}</span></p>
    <p className="run-title"><a className="stretched" href={routeHref({ view: "run", run: run.key })} title={run.title}>{run.title}</a>{run.pullRequest ? <span className="run-number">{run.pullRequest}</span> : null}</p>
    <p className="row-fact run-place" title={place}>{place}</p>
    <p className="run-result">{run.label}</p>
    <p className="run-duration">{run.duration}</p>
  </div></li>;
}
