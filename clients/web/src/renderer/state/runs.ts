import type { AgentRunDto, AgentRunGetResult, AgentRunKind, AgentRunListResult, AgentRunResult } from "@termloop/contract/current";

/** Which runs a list shows. It is part of the link, so it can be shared. */
export type RunFilter = Readonly<{ projectId?: string; agentId?: string; taskId?: string; result?: AgentRunResult }>;

export const RUN_RESULTS: readonly AgentRunResult[] = ["running", "yes", "no", "waiting", "failed"];
export const RUN_KINDS: readonly AgentRunKind[] = ["check", "fix", "action", "work", "request", "containerHelp", "setup", "stepHelp"];

export type RunKey = Readonly<{ projectId: string; kind: AgentRunKind; id: string }>;

export type RunsResult<T> = Readonly<{ ok: true; value: T }> | Readonly<{ ok: false; message: string }>;

/** Everyone signed in reads the runs; nothing here changes one. */
export interface RunsPort {
  list(filter: RunFilter, page: Readonly<{ limit: number; cursor?: string }>): Promise<RunsResult<AgentRunListResult>>;
  get(run: RunKey): Promise<RunsResult<AgentRunGetResult>>;
}

/** The runs a page has read so far. */
export type LoadedRuns = Readonly<{ current: readonly AgentRunDto[]; entries: readonly AgentRunDto[]; next: string | null }>;

const keyOf = (run: AgentRunDto) => `${run.kind}:${run.id}`;

/** What is shown once the newest page was read again: it replaces the runs it
    covers and the older ones already read stay. When more came in than one
    page holds, nothing tells what lies between, so the list starts over. */
export function withNewest(known: LoadedRuns | null, page: AgentRunListResult): LoadedRuns {
  const fresh: LoadedRuns = { current: page.current, entries: page.entries, next: page.nextCursor ?? null };
  if (!known || fresh.next === null) return fresh;
  const covered = new Set(page.entries.map(keyOf));
  const last = known.entries.reduce((found, run, index) => covered.has(keyOf(run)) ? index : found, -1);
  const older = last < 0 ? [] : known.entries.slice(last + 1);
  return older.length ? { ...fresh, entries: [...fresh.entries, ...older], next: known.next } : fresh;
}

/** Adds the page after `cursor`, unless the list started over meanwhile. */
export function withOlder(known: LoadedRuns, cursor: string, page: AgentRunListResult): LoadedRuns {
  if (known.next !== cursor) return known;
  const shown = new Set([...known.current, ...known.entries].map(keyOf));
  return { ...known, entries: [...known.entries, ...page.entries.filter((run) => !shown.has(keyOf(run)))], next: page.nextCursor ?? null };
}
