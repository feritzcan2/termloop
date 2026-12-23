const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

/** Compact elapsed time: "just now", "12m", "3h 5m", "4d 2h". Negative spans
    (clock skew) read as "just now". */
export function formatElapsed(fromEpochMs: number, nowEpochMs: number): string {
  const span = nowEpochMs - fromEpochMs;
  if (!Number.isFinite(span) || span < MINUTE) return "just now";
  if (span < HOUR) return `${Math.floor(span / MINUTE)}m`;
  if (span < DAY) {
    const hours = Math.floor(span / HOUR);
    const minutes = Math.floor((span % HOUR) / MINUTE);
    return minutes ? `${hours}h ${minutes}m` : `${hours}h`;
  }
  const days = Math.floor(span / DAY);
  const hours = Math.floor((span % DAY) / HOUR);
  return hours ? `${days}d ${hours}h` : `${days}d`;
}

/** How long something took: "42s", "3m 10s", "1h 5m". */
export function formatDuration(fromEpochMs: number, toEpochMs: number): string {
  const span = Math.max(0, toEpochMs - fromEpochMs);
  if (!Number.isFinite(span)) return "";
  if (span < MINUTE) return `${Math.floor(span / 1_000)}s`;
  if (span >= HOUR) return formatElapsed(fromEpochMs, toEpochMs);
  const seconds = Math.floor((span % MINUTE) / 1_000);
  return `${Math.floor(span / MINUTE)}m${seconds ? ` ${seconds}s` : ""}`;
}

/** "5m ago", or "just now". */
export function formatAgo(fromEpochMs: number, nowEpochMs: number): string {
  const elapsed = formatElapsed(fromEpochMs, nowEpochMs);
  return elapsed === "just now" ? elapsed : `${elapsed} ago`;
}

/** How far away a future moment is: "now", "in 4m", "in 2h". */
export function formatUntil(atEpochMs: number, nowEpochMs: number): string {
  const span = atEpochMs - nowEpochMs;
  if (!Number.isFinite(span) || span < MINUTE) return "now";
  return `in ${formatElapsed(nowEpochMs, atEpochMs)}`;
}

/** Elapsed spans past this read as aging on cards. */
export const AGING_AFTER_MS = DAY;

export function isAging(fromEpochMs: number, nowEpochMs: number): boolean {
  return nowEpochMs - fromEpochMs >= AGING_AFTER_MS;
}

/** A fixed, locale-independent timestamp so every screen on a wall reads the
    same: "2026-12-21 14:05 UTC". */
export function formatTimestamp(epochMs: number): string {
  const date = new Date(epochMs);
  if (Number.isNaN(date.getTime())) return "unknown";
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${date.getUTCFullYear()}-${pad(date.getUTCMonth() + 1)}-${pad(date.getUTCDate())} ${pad(date.getUTCHours())}:${pad(date.getUTCMinutes())} UTC`;
}
