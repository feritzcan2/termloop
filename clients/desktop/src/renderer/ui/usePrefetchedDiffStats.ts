import { useEffect, useRef, useState } from "react";
import { parseDiff } from "react-diff-view";
import type { CachedDiff } from "../change-source.js";
import { diffStats, type DiffStats } from "../diff-review.js";
import type { ChangeEntry } from "./ChangeFileTree.js";

/// Files read ahead per listing; a larger change set counts only its first ones.
export const MAX_PREFETCHED_STATS = 200;
/// The daemon runs one Git observation per Project at a time, so more reads
/// in flight would only queue ahead of the file the reader opens next.
const CONCURRENT_READS = 2;
/// Counts that arrive together are shown together, so a large listing does
/// not re-render the whole review once per file.
const PREFETCHED_STATS_FLUSH_MS = 120;

/// Added/removed line counts for every listed file, read in the background
/// so the file tree shows them before a file is opened. Only the counts are
/// kept; read patches are dropped and stay out of the bounded diff cache.
/// `scope` names the listing (source and observation); a new scope starts over.
/// While `paused`, no new read starts, so the opened file's own reads do not
/// wait behind read-ahead in the daemon's Git lane; reads in flight finish.
export function usePrefetchedDiffStats({ scope, paused, entries, readDiff, cachedDiff }: {
  scope: string | undefined;
  paused: boolean;
  entries: readonly ChangeEntry[];
  readDiff(entryId: string): Promise<CachedDiff>;
  cachedDiff(entryId: string): CachedDiff | undefined;
}): ReadonlyMap<string, DiffStats> {
  const [counted, setCounted] = useState<{ scope: string | undefined; stats: ReadonlyMap<string, DiffStats> }>(
    () => ({ scope, stats: new Map() }),
  );
  const reads = useRef({ readDiff, cachedDiff });
  reads.current = { readDiff, cachedDiff };
  const requested = useRef<{ scope: string | undefined; ids: Set<string> }>({ scope, ids: new Set() });
  const gate = useRef<{ paused: boolean; resume: (() => void)[] }>({ paused, resume: [] });
  gate.current.paused = paused;

  useEffect(() => {
    if (paused) return;
    const waiting = gate.current.resume.splice(0);
    for (const resume of waiting) resume();
  }, [paused]);

  useEffect(() => {
    if (!scope) return;
    if (requested.current.scope !== scope) requested.current = { scope, ids: new Set() };
    const ids = requested.current.ids;
    const queue = entries
      .filter((entry) => entry.render_state !== "notShown")
      .slice(0, MAX_PREFETCHED_STATS)
      .map((entry) => entry.entry_id)
      .filter((id) => !ids.has(id));
    if (!queue.length) return;
    for (const id of queue) ids.add(id);
    let active = true;
    let stopped = false;
    let pending = new Map<string, DiffStats>();
    let flushTimer: ReturnType<typeof setTimeout> | undefined;
    const flush = () => {
      clearTimeout(flushTimer);
      flushTimer = undefined;
      if (!active || pending.size === 0) return;
      const batch = pending;
      pending = new Map();
      setCounted((current) => {
        const stats = new Map(current.scope === scope ? current.stats : undefined);
        for (const [id, value] of batch) stats.set(id, value);
        return { scope, stats };
      });
    };
    const resumed = () => gate.current.paused
      ? new Promise<void>((resume) => { gate.current.resume.push(resume); })
      : undefined;
    const worker = async () => {
      for (;;) {
        await resumed();
        const id = active && !stopped ? queue.shift() : undefined;
        if (id === undefined) return;
        let stats: DiffStats | undefined;
        try {
          const diff = reads.current.cachedDiff(id) ?? await reads.current.readDiff(id);
          if (diff.state === "patch" && diff.patch) {
            const file = parseDiff(diff.patch)[0];
            if (file) stats = diffStats(file.hunks);
          }
        } catch {
          // A failed read usually means the listing went stale; stop reading
          // ahead and leave the rest uncounted until the next listing.
          stopped = true;
        }
        if (!active || stopped) {
          ids.delete(id);
          return;
        }
        if (stats) {
          pending.set(id, stats);
          flushTimer ??= setTimeout(flush, PREFETCHED_STATS_FLUSH_MS);
        }
      }
    };
    void Promise.all(Array.from({ length: CONCURRENT_READS }, worker)).then(() => {
      flush();
      if (stopped) for (const id of queue) ids.delete(id);
    });
    return () => {
      active = false;
      clearTimeout(flushTimer);
      // Files read but not yet shown are read again by the next run.
      for (const id of queue) ids.delete(id);
      for (const id of pending.keys()) ids.delete(id);
      const waiting = gate.current.resume.splice(0);
      for (const resume of waiting) resume();
    };
  }, [entries, scope]);

  return counted.scope === scope ? counted.stats : EMPTY;
}

const EMPTY: ReadonlyMap<string, DiffStats> = new Map();
