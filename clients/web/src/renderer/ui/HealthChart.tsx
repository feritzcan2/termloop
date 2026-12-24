import { useId, useState, type KeyboardEvent, type PointerEvent } from "react";
import { formatTimestamp } from "../model/duration.js";
import { formatValue, type ChartPoint, type HealthChart, type HealthRow } from "../model/health-model.js";

const WIDTH = 1_000;
const HEIGHT = 100;

const path = (line: readonly ChartPoint[]) => `M${line.map(({ x, y }) => `${(x * WIDTH).toFixed(1)} ${((1 - y) * HEIGHT).toFixed(1)}`).join("L")}${line.length === 1 ? "h0.1" : ""}`;

const percent = (part: number) => `${(part * 100).toFixed(2)}%`;

/** One measure over time. Pointing at it, or moving through it with the arrow
    keys, says the value and time of a point. */
export function MeasureChart(props: { row: Pick<HealthRow, "name" | "unit" | "leaking">; chart: HealthChart }) {
  const { row, chart } = props;
  const id = useId();
  const points = chart.lines.flat();
  const [chosen, setChosen] = useState<number | null>(null);
  const index = chosen === null ? null : Math.min(chosen, points.length - 1);
  const point = index === null ? null : points[index]!;
  const words = (value: ChartPoint) => `${formatValue(row.unit, value.value)}, ${formatTimestamp(value.at)}`;

  const onPointer = (event: PointerEvent<HTMLDivElement>) => {
    const box = event.currentTarget.getBoundingClientRect();
    if (box.width === 0) return;
    const x = (event.clientX - box.left) / box.width;
    setChosen(points.reduce((best, value, at) => Math.abs(value.x - x) < Math.abs(points[best]!.x - x) ? at : best, 0));
  };
  const onKey = (event: KeyboardEvent) => {
    const at = index ?? points.length - 1;
    const page = Math.max(1, Math.round(points.length / 12));
    const next = { ArrowLeft: at - 1, ArrowDown: at - 1, ArrowRight: at + 1, ArrowUp: at + 1, PageDown: at - page, PageUp: at + page, Home: 0, End: points.length - 1 }[event.key];
    if (next === undefined) return;
    event.preventDefault();
    setChosen(Math.min(points.length - 1, Math.max(0, next)));
  };

  return <div className={`health-chart${row.leaking ? " leaking" : ""}`}>
    <div className="health-ticks" aria-hidden="true">{[...chart.ticks].reverse().map((tick, at) => <span key={at}>{tick}</span>)}</div>
    <div
      className="health-plot" tabIndex={0} role="slider" aria-label={`${row.name} over time`} aria-describedby={`${id}-words`}
      aria-valuemin={0} aria-valuemax={points.length - 1} aria-valuenow={index ?? points.length - 1} aria-valuetext={words(point ?? points.at(-1)!)}
      onPointerMove={onPointer} onPointerDown={onPointer} onPointerLeave={() => setChosen(null)}
      onFocus={() => setChosen((known) => known ?? points.length - 1)} onBlur={() => setChosen(null)} onKeyDown={onKey}
    >
      <svg viewBox={`0 0 ${WIDTH} ${HEIGHT}`} preserveAspectRatio="none" aria-hidden="true">
        {[0, 1, 2].map((tick) => <line key={tick} className="health-grid" x1={0} x2={WIDTH} y1={tick * HEIGHT / 2} y2={tick * HEIGHT / 2} />)}
        {chart.limit === null ? null : <line className="health-limit" x1={0} x2={WIDTH} y1={(1 - chart.limit) * HEIGHT} y2={(1 - chart.limit) * HEIGHT} />}
        {chart.restarts.map(({ at, x }) => <line key={at} className="health-restart" x1={x * WIDTH} x2={x * WIDTH} y1={0} y2={HEIGHT} />)}
        {chart.lines.map((line) => <path key={line[0]!.at} className="health-line" d={path(line)} />)}
        {point ? <line className="health-cursor" x1={point.x * WIDTH} x2={point.x * WIDTH} y1={0} y2={HEIGHT} /> : null}
      </svg>
      {point ? <>
        <span className="health-dot" style={{ left: percent(point.x), top: percent(1 - point.y) }} aria-hidden="true" />
        <span className="health-readout" style={{ left: percent(point.x), transform: `translateX(-${percent(point.x)})` }} aria-hidden="true"><strong>{formatValue(row.unit, point.value)}</strong> {formatTimestamp(point.at)}</span>
      </> : null}
    </div>
    <p className="health-times" aria-hidden="true"><span>{chart.start}</span><span>Now</span></p>
    <p className="visually-hidden" id={`${id}-words`}>{chart.words}</p>
  </div>;
}
