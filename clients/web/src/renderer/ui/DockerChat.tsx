import { useCallback, useEffect, useRef, useState, type RefObject } from "react";
import type { ContainerAssistantDto, ContainerCapacityState } from "@termloop/contract/current";
import { proposalState, turnFailure, turnNeedsRuntimes, turnRuns } from "../model/assistant-model.js";
import { dockerProposal, dockerQuestions } from "../model/docker-model.js";
import type { DockerAnswer, DockerPort } from "../state/docker.js";
import { routeHref } from "../state/route.js";
import type { TeamsSnapshot } from "../state/teams-snapshot.js";
import { ChatBox, ChatMessage, ChatTurn, SeeRuntimes, WAITS_FOR_AGENTS } from "./AssistantChat.js";
import { usePolled } from "./Requests.js";

const working = (assistant: ContainerAssistantDto) => turnRuns(assistant.turn);

/** The conversation with the agent that knows what the server measured of
    Docker, and what it proposes. */
export function DockerChat(props: { ref: RefObject<HTMLElement | null>; port: DockerPort; connected: boolean; state: ContainerCapacityState; snapshot: TeamsSnapshot; now: number; /** A Project may have changed. */ onApplied: () => void }) {
  const { port, connected, snapshot, now } = props;
  const read = useCallback(() => port.assistant(), [port]);
  const { state: conversation, show } = usePolled(connected ? read : null, working, null);
  const [text, setText] = useState("");
  const [focus, setFocus] = useState(0);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const assistant = conversation.kind === "ready" ? conversation.value : null;
  const messages = assistant?.messages ?? [];
  const running = turnRuns(assistant?.turn);
  const log = useRef<HTMLDivElement>(null);
  useEffect(() => { log.current?.scrollTo?.({ top: log.current.scrollHeight }); }, [messages.length, assistant?.turn?.state]);

  const run = (what: () => Promise<DockerAnswer>, then?: (answer: DockerAnswer) => void) => {
    if (busy) return;
    setBusy(true);
    setError(null);
    void what().then((result) => {
      setBusy(false);
      const standing = result.ok ? result.value : result.standing;
      if (standing) show(standing);
      if (result.ok) then?.(result);
      else setError(result.message);
    });
  };
  const send = (message: string, then?: () => void) => run(() => port.send(message.trim()), then);
  const disabled = busy || !connected;
  const turn = assistant?.turn;
  const asked = messages.find((message) => message.id === turn?.messageId);
  const { proposal } = assistant ?? {};
  const open = proposal?.state === "open" ? dockerProposal(proposal, snapshot) : null;
  return <section className="docker-chat" aria-labelledby="docker-chat" ref={props.ref}>
    <header>
      <h3 id="docker-chat">Docker setup</h3>
      {messages.length && !running ? <button type="button" className="button quiet small" disabled={disabled} onClick={() => run(() => port.clear())}>Clear</button> : null}
    </header>
    <div className="chat-log" ref={log} role="log" aria-label="Conversation" tabIndex={0}>
      {conversation.kind === "loading" ? <p className="quiet">Loading…</p> : null}
      {conversation.kind === "failed" ? <p className="access-error" role="alert">{conversation.message}</p> : null}
      {assistant && !messages.length ? <div className="chat-start">
        <p>An agent that reads what the server measured, history included. It changes nothing by itself.</p>
        <ul>{dockerQuestions(props.state).map((question) => <li key={question}><button type="button" disabled={disabled} onClick={() => { setText(question); setFocus((count) => count + 1); }}>{question}</button></li>)}</ul>
      </div> : null}
      {messages.map((message) => <ChatMessage key={message.id} message={message} now={now}>
        {!message.proposalId ? null : <p className="message-proposal">{proposal?.id === message.proposalId
          ? <><strong>{dockerProposal(proposal, snapshot).title}</strong><span>{proposal.state === "open" ? proposal.stale ? "Out of date" : "Open, below" : proposalState(proposal.state)}</span></>
          : <span>Earlier proposal, replaced</span>}</p>}
      </ChatMessage>)}
      {turn ? <ChatTurn
        works={!running ? null : turn.state === "waiting" ? WAITS_FOR_AGENTS : "Reading what the server measured"} failure={turnFailure(turn)} failed={turn.state === "failed"} disabled={disabled}
        help={turnNeedsRuntimes(turn) ? <SeeRuntimes /> : null} onCancel={() => run(() => port.cancel(turn.id))} onSendAgain={asked ? () => send(asked.text) : null}
      /> : null}
    </div>
    <footer>
      {open && proposal ? <div className="docker-proposal" role="group" aria-labelledby="docker-proposal">
        <p><strong id="docker-proposal">{open.title}</strong></p>
        <p className="quiet">{open.project}. {proposal.stale ? "Its run environment changed since, so this can no longer be applied." : open.does}</p>
        {open.numbers.length ? <dl>{open.numbers.map(({ label, before, after }) => <div key={label}><dt>{label}</dt><dd>{before === null ? null : <><del>{before}</del> <span aria-hidden="true">→</span> </>}<ins>{after}</ins></dd></div>)}</dl> : null}
        <div className="access-actions">
          {proposal.stale ? null : <button type="button" className="button primary" disabled={disabled} onClick={() => run(() => port.apply(proposal.id), ({ setUpProjectId }) => {
            if (setUpProjectId) window.location.hash = routeHref({ view: "projectSettings", projectId: setUpProjectId, section: "runEnvironment" });
            else props.onApplied();
          })}>{open.act}</button>}
          <button type="button" className="button" disabled={disabled} onClick={() => run(() => port.discard(proposal.id))}>Discard</button>
        </div>
      </div> : null}
      <ChatBox
        composer={{ text, focus, subject: null, disabled, onText: (value) => { setText(value); setError(null); }, onDropSubject: () => undefined, onSend: () => send(text, () => setText("")) }}
        running={running} error={error} placeholder="Ask about Docker" hint="Every admin can read it"
      />
    </footer>
  </section>;
}
