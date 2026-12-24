import type { ContainerEngineLimitsDto, SharedRunLimitsDto } from "@termloop/contract/current";
import { formatDuration } from "./duration.js";
import { formatMemory } from "./health-model.js";

/** What one job of any Project may use, and how many work at once. */

type LimitKey = keyof SharedRunLimitsDto;
type Limit = Readonly<{
  key: LimitKey; label: string; words: (value: number) => string;
  /** What is typed, and how much of the stored number one of it is. */
  unit: string; size: number; min: number; max: number;
}>;

const GB = 1_024;
const seconds = (value: number) => formatDuration(0, value * 1_000);

/** In the order they are shown. The server holds the same bounds. */
export const LIMITS: readonly Limit[] = [
  { key: "memoryMb", label: "Memory per job", words: formatMemory, unit: "GB", size: GB, min: 256, max: 65_536 },
  { key: "cpus", label: "CPUs per job", words: String, unit: "", size: 1, min: 1, max: 32 },
  { key: "diskMb", label: "Disk per job", words: formatMemory, unit: "GB", size: GB, min: 1_024, max: 524_288 },
  { key: "commandTimeoutSeconds", label: "Time per command", words: seconds, unit: "minutes", size: 60, min: 10, max: 3_600 },
  { key: "totalSeconds", label: "Time per job", words: seconds, unit: "minutes", size: 60, min: 300, max: 7_200 },
  { key: "jobsAtOnce", label: "Jobs at once", words: String, unit: "", size: 1, min: 1, max: 8 },
];

/** The most this engine allows one job, where the server says so. */
export function limitMax({ key, max }: Limit, { memoryMaxMb, cpusMax }: ContainerEngineLimitsDto): number {
  return Math.min(max, (key === "memoryMb" ? memoryMaxMb : key === "cpus" ? cpusMax : undefined) ?? max);
}

/** As typed, by limit. */
export type LimitDraft = Readonly<Record<LimitKey, string>>;

/** At most two digits after the point. */
const typed = ({ size }: Limit, value: number) => String(Math.round(value / size * 100) / 100);

export function limitDraft(current: SharedRunLimitsDto): LimitDraft {
  return Object.fromEntries(LIMITS.map((limit) => [limit.key, typed(limit, current[limit.key])])) as LimitDraft;
}

/** The limits a draft stands for, or what is wrong with one of them. What
    nobody touched stays exactly as it is. */
export function readLimits(draft: LimitDraft, limits: ContainerEngineLimitsDto): Readonly<{ ok: true; value: SharedRunLimitsDto }> | Readonly<{ ok: false; key: LimitKey; message: string }> {
  const { current } = limits;
  const value = { ...current };
  for (const limit of LIMITS) {
    const text = draft[limit.key].trim().replace(",", ".");
    if (text === typed(limit, current[limit.key])) continue;
    const number = /^\d+(\.\d+)?$/.test(text) ? Number(text) * limit.size : NaN;
    const max = limitMax(limit, limits);
    if (!(number >= limit.min && number <= max) || (limit.size === 1 && !Number.isInteger(number))) {
      return { ok: false, key: limit.key, message: `${limit.label}: from ${limit.words(limit.min)} to ${limit.words(max)}.` };
    }
    value[limit.key] = Math.round(number);
  }
  return { ok: true, value };
}
