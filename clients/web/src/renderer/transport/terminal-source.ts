import type { WatchStatus, WatchTarget } from "../terminal-watch.js";

export type { WatchStatus, WatchTarget } from "../terminal-watch.js";

/** The seam between a terminal viewer and where its bytes come from: the
    daemon's `/terminal` plane, or a canned recording in the fixture build.
    Watching is all there is: a source has no way to send anything to a
    session. */

export type WatchEvent =
  | Readonly<{ kind: "status"; status: WatchStatus }>
  /** A fresh attach begins: forget the screen, a replay follows. */
  | Readonly<{ kind: "reset" }>
  /** The session's own PTY grid; render at this size. */
  | Readonly<{ kind: "grid"; rows: number; cols: number }>
  | Readonly<{ kind: "output"; bytes: Uint8Array }>
  | Readonly<{ kind: "gap" }>;

export type WatchListener = (event: WatchEvent) => void;

export interface TerminalWatchSource {
  /** Starts watching; returns the function that stops (and detaches).
      Events arrive asynchronously, never during `watch`. A source keeps at
      most one live watch: starting another stops the previous one. */
  watch(target: WatchTarget, listener: WatchListener): () => void;
}
