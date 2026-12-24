import type { ServerHealthGetResult, ServerHealthLeftBehindItemDto, ServerHealthMeasureDto, ServerHealthPointDto } from "@termloop/contract/current";
import type { HealthSpan } from "../state/health.js";
import { routeHref } from "../state/route.js";
import { RUN_KINDS } from "../state/runs.js";
import type { TeamsSnapshot } from "../state/teams-snapshot.js";
import { formatAgo, formatElapsed } from "./duration.js";
import { cleanLine } from "./untrusted.js";

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

export type HealthMeasure = ServerHealthMeasureDto["measure"];

const MEASURES: readonly Readonly<{ measure: HealthMeasure; name: string; unit: "bytes" | "count" }>[] = [
  { measure: "serverMemoryBytes", name: "Server memory", unit: "bytes" },
  { measure: "agentMemoryBytes", name: "Agent memory", unit: "bytes" },
  { measure: "agentProcessCount", name: "Agent processes", unit: "count" },
  { measure: "openFileCount", name: "Open files", unit: "count" },
  { measure: "stateDirectoryBytes", name: "Server data on disk", unit: "bytes" },
  { measure: "diskFreeBytes", name: "Free disk space", unit: "bytes" },
  { measure: "memoryFreeBytes", name: "Free memory", unit: "bytes" },
];

const UNITS = ["B", "KB", "MB", "GB", "TB"] as const;

/** "840 KB", "1.4 GB": in thousands, as disks are sold. */
export function formatBytes(bytes: number): string {
  let value = bytes;
  let unit = 0;
  while (unit < UNITS.length - 1 && Math.round(value) >= 1_000) { value /= 1_000; unit += 1; }
  const text = value < 10 && unit > 0 ? value.toFixed(1).replace(/\.0$/, "") : String(Math.round(value));
  return `${text} ${UNITS[unit]}`;
}

export const formatValue = (unit: "bytes" | "count", value: number) => unit === "bytes" ? formatBytes(value) : String(Math.round(value));

/** "since yesterday" for a day, and otherwise how long it took. */
function during(since: number, now: number): string {
  const hours = Math.max(1, Math.round((now - since) / HOUR));
  if (hours === 24) return "since yesterday";
  if (hours >= 48) return `in the last ${Math.round(hours / 24)} days`;
  return hours === 1 ? "in the last hour" : `in the last ${hours} hours`;
}

/** Where a measure is heading, in one sentence. The server decides it. */
export function trendWords(row: ServerHealthMeasureDto, unit: "bytes" | "count", now: number): string {
  if (row.trend === "steady") return "Steady";
  const { change, sinceEpochMs: since } = row;
  if (row.trend === "notEnoughHistory" || !change || since === undefined) return "Not enough history yet";
  const moved = `${change > 0 ? "up" : "down"} ${formatValue(unit, Math.abs(change))} ${during(since, now)}`;
  if (row.trend === "rising") return `Rising: ${moved}`;
  if (row.trend === "falling") return `Falling: ${moved}`;
  return moved.charAt(0).toUpperCase() + moved.slice(1);
}

export type ChartPoint = Readonly<{ at: number; value: number; /** From 0 at the start of the chart to 1 now, and from 0 at the bottom to 1. */ x: number; y: number }>;

export type HealthChart = Readonly<{
  /** Lines without a gap: none spans a restart or a time without samples. */
  lines: readonly (readonly ChartPoint[])[];
  /** From the bottom up, evenly spaced. */
  ticks: readonly string[];
  restarts: readonly Readonly<{ at: number; x: number }>[];
  /** When it starts: later than asked while there is less history. */
  start: string;
  /** What a person who cannot see it needs. */
  words: string;
}>;

export type HealthRow = Readonly<{
  measure: HealthMeasure;
  name: string;
  unit: "bytes" | "count";
  /** Null while it is not known. */
  value: string | null;
  measuredAt: number | null;
  words: string;
  /** It keeps going the bad way. */
  leaking: boolean;
  chart: HealthChart | null;
}>;

/** An axis of two even steps that holds every value. It starts at zero unless
    the values are far from it, and is never so close that noise looks like a
    slope. */
export function axis(values: readonly number[]): Readonly<{ from: number; step: number }> {
  const low = Math.min(...values);
  const high = Math.max(...values);
  const wanted = Math.max(high - low, high * .2, 2);
  const start = low < wanted ? 0 : Math.max(0, (low + high) / 2 - wanted / 2);
  for (let power = 10 ** Math.floor(Math.log10(wanted / 2)); ; power *= 10) {
    for (const factor of [1, 2, 2.5, 5]) {
      const step = factor * power;
      if (step < 1 || !Number.isInteger(step)) continue;
      const from = Math.floor(start / step) * step;
      if (from + 2 * step >= high) return { from, step };
    }
  }
}

const SPAN_MS: Record<HealthSpan, number> = { day: DAY, week: 7 * DAY };
const SPAN_WORDS: Record<HealthSpan, string> = { day: "24 hours", week: "7 days" };

function chartOf(health: ServerHealthGetResult, measure: HealthMeasure, unit: "bytes" | "count", span: HealthSpan): HealthChart | null {
  const until = health.nowEpochMs;
  const asked = until - SPAN_MS[span];
  const first = health.points[0]?.atEpochMs ?? asked;
  const short = first - asked > SPAN_MS[span] / 24;
  const from = short ? first : asked;
  const known = health.points.flatMap((point: ServerHealthPointDto) => {
    const value = point[measure];
    return value === undefined ? [] : [{ at: point.atEpochMs, value }];
  });
  if (known.length < 2) return null;
  const across = (at: number) => Math.min(1, Math.max(0, (at - from) / (until - from)));
  const values = known.map(({ value }) => value);
  const { from: bottom, step } = axis(values);
  const lines: ChartPoint[][] = [];
  // A few points may be missing before it counts as a gap.
  const gap = Math.max(SPAN_MS[span] / 288 * 3, 50 * MINUTE);
  let last = -Infinity;
  for (const { at, value } of known) {
    if (at - last > gap || health.restartsAtEpochMs.some((restart) => restart > last && restart <= at)) lines.push([]);
    lines.at(-1)!.push({ at, value, x: across(at), y: (value - bottom) / (2 * step) });
    last = at;
  }
  const restarts = health.restartsAtEpochMs.map((at) => ({ at, x: across(at) }));
  const again = restarts.length === 0 ? "" : restarts.length === 1 ? " The server restarted once." : ` The server restarted ${restarts.length} times.`;
  return {
    lines,
    ticks: [0, 1, 2].map((index) => formatValue(unit, bottom + index * step)),
    restarts,
    start: short ? formatAgo(from, until) : `${SPAN_WORDS[span]} ago`,
    words: `Between ${formatValue(unit, Math.min(...values))} and ${formatValue(unit, Math.max(...values))} ${short ? `in the last ${formatElapsed(from, until)}` : `in the last ${SPAN_WORDS[span]}`}.${again}`,
  };
}

/** One row for each measure this client knows, whether or not the server could
    take it. */
export function healthRows(health: ServerHealthGetResult, span: HealthSpan): readonly HealthRow[] {
  return MEASURES.map(({ measure, name, unit }) => {
    const row = health.measures.find((value) => value.measure === measure);
    const known = row?.value !== undefined;
    return {
      measure, name, unit,
      value: known ? formatValue(unit, row.value!) : null,
      measuredAt: row?.atEpochMs ?? null,
      words: known ? trendWords(row, unit, health.nowEpochMs) : health.measures.length ? "Not known on this server" : "Not measured yet",
      leaking: row?.trend === "rising" || row?.trend === "falling",
      chart: chartOf(health, measure, unit, span),
    };
  });
}

export type LeftBehindRow = Readonly<{
  key: string;
  what: string;
  name: string;
  /** The change or work it came from, and its run when that is known. */
  from: string;
  href: string | null;
  since: number;
  size: string;
}>;

const KINDS: Readonly<Record<string, string>> = { checkout: "Checkout", container: "Container", network: "Network" };

function leftBehindRow(item: ServerHealthLeftBehindItemDto, snapshot: TeamsSnapshot, index: number): LeftBehindRow {
  const count = item.count ?? 1;
  const project = snapshot.projects.find((value) => value.project.id === item.projectId)?.project.name;
  const run = item.run && RUN_KINDS.includes(item.run.kind) && item.projectId ? { projectId: item.projectId, kind: item.run.kind, id: item.run.id } : null;
  return {
    key: `${item.kind}:${item.name}:${index}`,
    what: item.kind === "processes" ? count === 1 ? "1 process" : `${count} processes` : KINDS[item.kind] ?? "Something else",
    name: cleanLine(item.name, 300),
    from: [cleanLine(item.title, 200), cleanLine(project, 100)].filter(Boolean).join(" · "),
    href: run ? routeHref({ view: "run", run }) : null,
    since: item.sinceEpochMs,
    size: item.bytes === undefined ? "" : item.kind === "processes" ? `${formatBytes(item.bytes)} memory` : formatBytes(item.bytes),
  };
}

export type LeftBehindView = Readonly<{ rows: readonly LeftBehindRow[]; /** What there is to say besides the rows. */ notes: readonly string[] }>;

export function leftBehindView(health: ServerHealthGetResult, snapshot: TeamsSnapshot): LeftBehindView {
  const { items, notChecked, checkedAtEpochMs: at } = health.leftBehind;
  const rows = items.map((item, index) => leftBehindRow(item, snapshot, index));
  const missing = [
    ...notChecked.includes("processes") ? ["Couldn't check processes."] : [],
    ...notChecked.includes("containers") ? ["Couldn't check containers: the container engine did not answer."] : [],
  ];
  const nothing = rows.length ? [] : at === undefined ? ["Not checked yet."] : [`${missing.length ? "Nothing else found" : "Nothing found"}, checked ${formatAgo(at, health.nowEpochMs)}.`];
  return { rows, notes: [...missing, ...nothing] };
}
