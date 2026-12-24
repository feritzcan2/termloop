import { useEffect, useState } from "react";
import type { ServerHealthGetResult } from "@termloop/contract/current";
import { formatAgo, formatTimestamp } from "../model/duration.js";
import { healthRows, leftBehindView, workFolderRows, type HealthRow, type LeftBehindRow, type WorkFolderRow } from "../model/health-model.js";
import type { HealthPort, HealthSpan } from "../state/health.js";
import type { TeamsSnapshot } from "../state/teams-snapshot.js";
import { MeasureChart } from "./HealthChart.js";
import { PageHead, StatePanel } from "./parts.js";

export type HealthAccess = Readonly<{ port: HealthPort | null; connected: boolean }>;

/** The server takes a sample a minute. */
const READ_EVERY_MS = 60_000;
const SPANS: readonly Readonly<{ span: HealthSpan; label: string }>[] = [{ span: "day", label: "24 hours" }, { span: "week", label: "7 days" }];

type Read = Readonly<{ span: HealthSpan; value: ServerHealthGetResult }>;

/** Whether the server leaks: what its ended runs left behind, and what it used
    over the last days. */
export function HealthView(props: { access: HealthAccess; snapshot: TeamsSnapshot }) {
  const { port, connected } = props.access;
  const [span, setSpan] = useState<HealthSpan>("day");
  const [read, setRead] = useState<Read | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (!port || !connected) return;
    let current = true;
    const ask = () => void port.get(span).then((answer) => {
      if (!current) return;
      setError(answer.ok ? null : answer.message);
      if (answer.ok) setRead({ span, value: answer.value });
    });
    ask();
    const timer = setInterval(ask, READ_EVERY_MS);
    return () => { current = false; clearInterval(timer); };
  }, [port, connected, span]);
  return <>
    <PageHead crumbs={[{ label: "Health" }]}>
      {read ? <SpanChoice span={span} onSpan={setSpan} /> : null}
    </PageHead>
    <h2 className="visually-hidden">Health</h2>
    {!port ? <div className="page-body"><StatePanel title="Not available here"><p>This source does not measure a server.</p></StatePanel></div> : <>
      {error ? <p className="access-error health-note" role="alert">{error}</p> : null}
      {read ? <HealthPage health={read.value} span={read.span} snapshot={props.snapshot} /> : error ? null : <p className="quiet health-note" role="status">Reading the server's health…</p>}
    </>}
  </>;
}

export function SpanChoice(props: { span: HealthSpan; onSpan: (span: HealthSpan) => void }) {
  return <div className="segmented" role="group" aria-label="Time shown">
    {SPANS.map((choice) => <button key={choice.span} type="button" aria-pressed={choice.span === props.span} onClick={() => props.onSpan(choice.span)}>{choice.label}</button>)}
  </div>;
}

export function HealthPage(props: { health: ServerHealthGetResult; span: HealthSpan; snapshot: TeamsSnapshot }) {
  const { health, span } = props;
  const left = leftBehindView(health, props.snapshot);
  const folders = workFolderRows(health, props.snapshot);
  const now = health.nowEpochMs;
  const restart = health.restartsAtEpochMs.length > 0;
  return <div className="health">
    <section aria-labelledby="health-left">
      <header className="group-head"><h3 id="health-left">Left behind</h3></header>
      {left.rows.length ? <ul className="rows">{left.rows.map((row) => <LeftBehind key={row.key} row={row} now={now} />)}</ul> : null}
      {left.notes.length ? <p className="health-said">{left.notes.join(" ")}</p> : null}
    </section>
    {folders?.length ? <section aria-labelledby="health-folders">
      <header className="group-head"><h3 id="health-folders">Work folders</h3></header>
      <ul className="rows">{folders.map((row) => <WorkFolder key={row.projectId} row={row} />)}</ul>
    </section> : null}
    <section aria-labelledby="health-use">
      <header className="group-head"><h3 id="health-use">Use over time</h3>{restart ? <span className="health-key"><span aria-hidden="true" />Server restarted</span> : null}</header>
      <ul className="rows">{healthRows(health, span).map((row) => <Measure key={row.measure} row={row} />)}</ul>
    </section>
  </div>;
}

function LeftBehind({ row, now }: { row: LeftBehindRow; now: number }) {
  return <li className="left-row">
    <p className="left-what">{row.what}</p>
    <p className="left-name">{row.name}</p>
    <p className="left-from">{row.href ? <a href={row.href}>{row.from || "Its run"}</a> : row.from}</p>
    <p className="left-size">{row.size}</p>
    <p className="left-since"><time dateTime={new Date(row.since).toISOString()} title={formatTimestamp(row.since)}>Left {formatAgo(row.since, now)}</time></p>
  </li>;
}

function WorkFolder({ row }: { row: WorkFolderRow }) {
  return <li className="folder-row">
    <h4>{row.project}</h4>
    <p className="folder-places">{row.places}</p>
    {row.busy.length ? <ul className="folder-busy">{row.busy.map((place, index) => <li key={index}>
      <span>{place.href ? <a href={place.href}>{place.what}</a> : place.what}</span>
      <time dateTime={new Date(place.since).toISOString()} title={formatTimestamp(place.since)}>{place.elapsed}</time>
    </li>)}</ul> : null}
    {row.sizes.length ? <p className="folder-sizes">{row.sizes.map((size) => <span key={size}>{size}</span>)}</p> : null}
  </li>;
}

function Measure({ row }: { row: HealthRow }) {
  return <li className="measure-row">
    <div>
      <h4>{row.name}</h4>
      {row.value === null ? null : <p className="measure-value" title={row.measuredAt === null ? undefined : `Measured ${formatTimestamp(row.measuredAt)}`}>{row.value}</p>}
      <p className={`measure-words${row.leaking ? " leaking" : ""}`}>{row.words}</p>
    </div>
    {row.chart ? <MeasureChart row={row} chart={row.chart} /> : null}
  </li>;
}
