import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { roleLabel, type ChangeSessionView } from "../model/session-model.js";
import {
  INITIAL_VIEWER_STATE,
  type ScreenDocument,
  type ScreenElement,
  type TerminalViewerHandle,
  type TerminalViewerPort,
  type ViewerState,
  type WatchStatus,
} from "../terminal-watch.js";

const LIFECYCLE_WORDS: Record<NonNullable<ChangeSessionView["lifecycle"]>, string> = {
  running: "Running",
  exited: "Finished",
  stale: "Stopped",
  resuming: "Resuming",
  resumeFailed: "Could not resume",
};

/** Shown wherever a terminal is shown, and never dismissible. */
export function TerminalSecretsNotice() {
  return <p className="terminal-notice" role="note">
    <strong>Watch-only.</strong> Nothing you do here reaches the session: no typing, no resizing.{" "}
    <strong>Terminal output may contain secrets</strong> (tokens, keys, customer data) and is visible to everyone who can sign in to this server.
  </p>;
}

type Watching = Readonly<{ sessionId: string; epoch: number; title: string }>;

/** The terminals that belong to one change. One can be watched at a time;
    leaving the change, closing the viewer or picking another detaches. The
    viewer stays open after its session ends or leaves the list, so its last
    output and final state remain readable until it is closed. */
export function TerminalsSection(props: { sessions: readonly ChangeSessionView[]; source: TerminalViewerPort | null | undefined }) {
  const { sessions, source } = props;
  const [selected, setSelected] = useState<Watching | null>(null);
  return <section className="detail-section" aria-labelledby="terminals-heading">
    <h3 id="terminals-heading" className="section-title">Terminals</h3>
    {sessions.length === 0
      ? <p className="quiet">No agent or terminal is running for this change. Evaluator terminals appear here while a step is being checked; the server does not keep them after the check finishes.</p>
      : <>
        <TerminalSecretsNotice />
        <ul className="terminal-list">
          {sessions.map((session) => <li key={session.sessionId} className={`terminal-item${session.sessionId === selected?.sessionId ? " selected" : ""}`}>
            <div className="terminal-item-text">
              <span className="terminal-role">{roleLabel(session.role)}</span>
              <span className="terminal-label">{session.label}</span>
              {session.stepTitle ? <span className="quiet">checking {session.stepTitle}</span> : null}
              <span className="quiet">{session.lifecycle ? LIFECYCLE_WORDS[session.lifecycle] : "Not listed by the server"}</span>
            </div>
            {!source ? null
              : session.sessionId === selected?.sessionId
                ? <button type="button" className="button" onClick={() => setSelected(null)}>Stop watching</button>
                : <button type="button" className="button" disabled={!session.watchable || session.epoch === null}
                  onClick={() => session.epoch !== null && setSelected({ sessionId: session.sessionId, epoch: session.epoch, title: `${roleLabel(session.role)}: ${session.label}` })}
                  title={session.watchable ? undefined : "Only a running session has a live terminal"}>Watch</button>}
          </li>)}
        </ul>
        {!source ? <p className="quiet">Terminals can't be watched from this page.</p> : null}
      </>}
    {source && selected
      ? <TerminalWatchView key={`${selected.sessionId}:${selected.epoch}`} source={source} sessionId={selected.sessionId} epoch={selected.epoch} title={selected.title} onClose={() => setSelected(null)} />
      : null}
  </section>;
}

function statusText(status: WatchStatus): string {
  switch (status.kind) {
    case "connecting": return "Connecting…";
    case "live": return "Live";
    case "reconnecting": return `Connection lost. Trying again in ${Math.max(1, Math.round(status.delayMs / 1000))} s…`;
    case "paused": return "Paused while this tab is in the background. It reconnects when you come back.";
    case "ended": return "The session ended. This is its last output.";
    case "notFound": return "This session is no longer running on the server.";
    case "revoked": return "This browser was signed out: the server no longer accepts its key.";
    case "denied": return "The server does not let this device watch terminals.";
    case "failed": return status.message;
  }
}

/** The font size that fits `cols` cells into `width` pixels, given the
    font's advance per pixel of size, clamped to a readable range. Below the
    minimum the screen scrolls sideways instead. */
export function fittedFontSize(width: number, cols: number, advancePerPixel: number, min = 7, max = 14): number {
  if (!(width > 0) || !(cols > 0) || !(advancePerPixel > 0)) return max;
  return Math.max(min, Math.min(max, Math.floor((width / (cols * advancePerPixel)) * 4) / 4));
}

const SCROLL_KEYS: Record<string, number | "end"> = { PageUp: -10, PageDown: 10, ArrowUp: -1, ArrowDown: 1, End: "end" };

/** One watched terminal, drawn at the session's own size and scaled or
    scrolled to fit. Keys and wheel scroll this page's copy only. */
export function TerminalWatchView(props: { source: TerminalViewerPort; sessionId: string; epoch: number; title: string; onClose: () => void }) {
  const frameRef = useRef<HTMLDivElement>(null);
  const screenRef = useRef<HTMLDivElement>(null);
  const viewerRef = useRef<TerminalViewerHandle | null>(null);
  const [state, setState] = useState<ViewerState>(INITIAL_VIEWER_STATE);
  const { source, sessionId, epoch } = props;

  useEffect(() => {
    const screen = screenRef.current;
    if (!screen) return;
    const viewer = source.open({
      target: { sessionId, epoch },
      document: document as unknown as ScreenDocument,
      screen: screen as unknown as ScreenElement,
      onState: setState,
      schedule: (callback) => { requestAnimationFrame(callback); },
    });
    viewerRef.current = viewer;
    const onWheel = (event: WheelEvent) => {
      const lines = Math.trunc(event.deltaY / 40) || Math.sign(event.deltaY);
      if (lines === 0) return;
      event.preventDefault();
      viewer.scroll(lines);
    };
    screen.addEventListener("wheel", onWheel, { passive: false });
    return () => {
      screen.removeEventListener("wheel", onWheel);
      viewerRef.current = null;
      viewer.stop();
    };
  }, [source, sessionId, epoch]);

  // Scale the session's grid to the available width.
  const cols = state.grid?.cols ?? 80;
  useLayoutEffect(() => {
    const frame = frameRef.current;
    const screen = screenRef.current;
    if (!frame || !screen || typeof ResizeObserver === "undefined") return;
    const probe = document.createElement("span");
    probe.className = "tw-probe";
    probe.textContent = "M".repeat(100);
    frame.append(probe);
    const advance = probe.getBoundingClientRect().width / (100 * 100);
    probe.remove();
    const fit = () => { screen.style.fontSize = `${fittedFontSize(frame.clientWidth - 16, cols, advance)}px`; };
    fit();
    const observer = new ResizeObserver(fit);
    observer.observe(frame);
    return () => observer.disconnect();
  }, [cols]);

  return <div className="terminal-viewer" role="region" aria-label={`Terminal: ${props.title}`}>
    <header className="terminal-viewer-head">
      <span className="terminal-watch-tag">Watch-only</span>
      <span className="terminal-viewer-title">{props.title}</span>
      {state.grid ? <span className="quiet mono">{state.grid.cols}×{state.grid.rows}</span> : null}
      <span className={`terminal-status terminal-status-${state.status.kind}`} role="status" aria-live="polite">{statusText(state.status)}</span>
      <button type="button" className="button" onClick={props.onClose}>Close</button>
    </header>
    <TerminalSecretsNotice />
    {state.gaps > 0 ? <p className="stale-note">Some output was skipped because it arrived faster than this page could take it.</p> : null}
    <div className="terminal-frame" ref={frameRef}>
      <div
        className="terminal-screen"
        ref={screenRef}
        tabIndex={0}
        aria-label="Terminal output (read only). Page Up and Page Down scroll; End returns to live output."
        onKeyDown={(event) => {
          const action = SCROLL_KEYS[event.key];
          if (action === undefined) return;
          event.preventDefault();
          if (action === "end") viewerRef.current?.scrollToBottom();
          else viewerRef.current?.scroll(action);
        }}
      />
    </div>
    {state.scrolledBack > 0
      ? <p className="terminal-scrollback">Showing older output ({state.scrolledBack} lines up). <button type="button" className="link-button" onClick={() => viewerRef.current?.scrollToBottom()}>Back to live output</button></p>
      : null}
  </div>;
}
