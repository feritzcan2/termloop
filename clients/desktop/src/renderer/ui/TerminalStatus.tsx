import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { TerminalPresentationPort } from "../terminal-presentation.js";
import "./terminal-status.css";
import { ConversationHistory } from "./ConversationHistory.js";

const subscribeEmpty = () => () => {};
const SLOW_START_MS = 5_000;
export function TerminalStatus({ sessionId, port, agent }: { sessionId: string; port?: TerminalPresentationPort | undefined; agent?: string | undefined }) {
  const state = useSyncExternalStore(port?.subscribe ?? subscribeEmpty, () => port?.snapshot(sessionId), () => port?.snapshot(sessionId));
  const conversationPort = port?.conversation;
  const conversation = useSyncExternalStore(conversationPort?.subscribe ?? subscribeEmpty, () => conversationPort?.snapshot(sessionId), () => conversationPort?.snapshot(sessionId));
  const [reconnecting, setReconnecting] = useState(false);
  const [error, setError] = useState<string>();
  const pending = useRef(false);
  useEffect(() => { setError(undefined); }, [sessionId, state?.phase]);
  useEffect(() => () => { conversationPort?.close(sessionId); }, [conversationPort, sessionId]);
  const starting = agent !== undefined && state?.phase === "live" && state.blank === true;
  const [slowStart, setSlowStart] = useState(false);
  useEffect(() => {
    setSlowStart(false);
    if (!starting) return;
    const timer = setTimeout(() => setSlowStart(true), SLOW_START_MS);
    return () => clearTimeout(timer);
  }, [sessionId, starting]);
  if (!state) return null;
  const waiting = starting && slowStart;
  const reading = state.reading !== undefined;
  const unavailable = state.phase === "reconnecting" || state.phase === "failed" || state.phase === "connecting";
  const needsAttention = unavailable || state.input === "uncertain" || Boolean(state.notice);
  if (!reading && !needsAttention && !waiting && !reconnecting && !error && !conversation) return null;
  const phase = ({ connecting: "Connecting — input unavailable", replaying: "Loading recent output", live: "Live", reconnecting: "Connection lost — you cannot type here", exited: "Process exited", failed: "Terminal unavailable — input unavailable" })[state.phase];
  // Routine progress (live, sending, confirmed) is not news; only problems speak.
  const input = state.input === "uncertain" ? "Last input delivery unconfirmed. Check the terminal before sending again." : undefined;
  const notice = state.notice && !state.notice.startsWith("Input delivery unconfirmed.") ? state.notice : undefined;
  const showMessage = unavailable || reading || Boolean(input || notice || error);
  const reconnect = async () => {
    if (pending.current || !port?.reconnect) return;
    pending.current = true;
    setReconnecting(true);
    setError(undefined);
    try { await port.reconnect(sessionId); }
    catch (failure) { setError(`Could not reconnect: ${failure instanceof Error ? failure.message : String(failure)}`); }
    finally { pending.current = false; setReconnecting(false); }
  };
  return <>
    {conversation && conversationPort ? <ConversationHistory sessionId={sessionId} state={conversation} port={conversationPort} /> : reading ? <pre className="terminal-reading-view" tabIndex={0} aria-label="Paused terminal output">{state.reading || "No output yet."}</pre> : null}
    <div className={`terminal-stream-status${unavailable ? " terminal-stream-status--unavailable" : ""}`}>
      <div className="terminal-stream-message" role={unavailable ? "alert" : "status"}>
        {showMessage && state.phase !== "live" ? <strong>{unavailable ? "⚠ " : ""}{phase}{state.progress === undefined ? "" : ` · ${state.progress}%`}</strong> : null}
        {unavailable ? <span>{state.phase === "failed" ? "Reconnect to the computer or reopen the terminal view." : "Trying to reconnect automatically. The output shown may be out of date."}</span> : null}
        {reading ? <span>Reading paused · {state.phase === "live" ? "session keeps running" : "return to live after reconnecting"}</span> : null}
        {waiting ? <span>{agent} is still starting and has not shown anything yet. It will appear here when it responds.</span> : null}
        {input ? <span>{input}</span> : null}
        {notice ? <span>{notice}</span> : null}
        {error ? <span role="alert">{error}</span> : null}
      </div>
      <div className="terminal-stream-actions">
        {port?.reconnect && (unavailable || reconnecting || error) ? <button type="button" className="terminal-reconnect-button" disabled={reconnecting} onClick={() => { void reconnect(); }} title="Reset control and terminal connections for this computer. Running sessions are preserved.">{reconnecting ? "Reconnecting…" : "Force reconnect"}</button> : null}
        {state.phase === "failed" ? <button type="button" onClick={() => port?.recover(sessionId)}>Reopen view</button> : null}
        {!conversation && (reading || !waiting) ? <button type="button" onClick={() => port?.read(sessionId, !reading)} aria-pressed={reading}>{reading ? `${state.unread ? "New output · " : ""}Return to live` : "Pause to read"}</button> : null}
      </div>
    </div>
  </>;
}
