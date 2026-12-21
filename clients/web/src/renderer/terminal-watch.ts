/** The port the dashboard's views use to show a watch-only terminal. The
    composition root wires it to the daemon's `/terminal` plane or to a
    canned recording; views only open a viewer on an element and read its
    state. There is no way through this port to send anything to a session. */

export type WatchTarget = Readonly<{ sessionId: string; epoch: number }>;

export type WatchStatus =
  | Readonly<{ kind: "connecting" }>
  | Readonly<{ kind: "live" }>
  /** The connection dropped; the next attempt is in `delayMs`. */
  | Readonly<{ kind: "reconnecting"; delayMs: number }>
  /** The page is in the background; the socket is closed until it returns. */
  | Readonly<{ kind: "paused" }>
  /** The session's process ended. Final. */
  | Readonly<{ kind: "ended" }>
  /** The daemon has no such running session (closed, restarted, removed). Final. */
  | Readonly<{ kind: "notFound" }>
  /** The server no longer accepts this browser's key. Final. */
  | Readonly<{ kind: "revoked" }>
  /** The server does not let this device watch terminals. Final. */
  | Readonly<{ kind: "denied" }>
  /** Something a person must fix (version mismatch, changed identity). Final. */
  | Readonly<{ kind: "failed"; message: string }>;

export type ViewerState = Readonly<{
  status: WatchStatus;
  /** The session's own PTY grid, once the daemon reported it. */
  grid: Readonly<{ rows: number; cols: number }> | null;
  /** Times output was skipped between the daemon and this page. */
  gaps: number;
  /** Lines the view is scrolled up from the live bottom. */
  scrolledBack: number;
}>;

export const INITIAL_VIEWER_STATE: ViewerState = { status: { kind: "connecting" }, grid: null, gaps: 0, scrolledBack: 0 };

/** The slice of the DOM a viewer draws with, so it runs without one in tests. */
export type ScreenElement = {
  className: string;
  textContent: string | null;
  readonly style: { color: string; backgroundColor: string };
  replaceChildren(...nodes: ScreenElement[]): void;
};

export type ScreenDocument = Readonly<{ createElement(tag: "div" | "span"): ScreenElement }>;

export interface TerminalViewerHandle {
  /** Moves this page's copy through its scrollback (negative = up). */
  scroll(lines: number): void;
  scrollToBottom(): void;
  /** Detaches and frees the viewer. */
  stop(): void;
}

export interface TerminalViewerPort {
  /** Starts watching `target`, drawing rows into `screen`. One viewer is
      live at a time: opening another stops the previous one. */
  open(options: Readonly<{
    target: WatchTarget;
    document: ScreenDocument;
    screen: ScreenElement;
    onState: (state: ViewerState) => void;
    /** Schedules a repaint; `requestAnimationFrame` in a browser. */
    schedule?: (callback: () => void) => void;
  }>): TerminalViewerHandle;
}
