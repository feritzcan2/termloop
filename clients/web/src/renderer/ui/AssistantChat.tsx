import { useEffect, useId, useRef, type ReactNode } from "react";
import type { WorkflowAssistantDto, WorkflowAssistantMessageDto, WorkflowAssistantTurnDto } from "@termloop/contract/current";
import { COUNTING, countingNow } from "../model/change-history.js";
import { messageAuthor, proposalStanding, turnFailure, turnNeedsGitHub, turnNeedsRuntimes, turnRuns } from "../model/assistant-model.js";
import { cleanLine, cleanText } from "../model/untrusted.js";
import { routeHref } from "../state/route.js";
import { MESSAGE_MAX_BYTES } from "../state/workflow.js";
import { Glyph } from "./icons.js";
import { Elapsed, type Loaded } from "./parts.js";

/** The message being written. Null for someone who may only read. */
export type Composer = Readonly<{
  text: string;
  /** What the message is about, as its name. */
  subject: string | null;
  /** Counts up when the box should take the focus. */
  focus: number;
  disabled: boolean;
  onText: (text: string) => void;
  onExample: (text: string) => void;
  onDropSubject: () => void;
  onSend: () => void;
  onCancel: (turnId: string) => void;
  onSendAgain: (message: WorkflowAssistantMessageDto) => void;
  onClear: () => void;
}>;

/** Where a workflow is changed: one line to write in, and above it, while it
    is open, the conversation. */
export function AssistantChat(props: {
  conversation: Loaded<WorkflowAssistantDto>; composer: Composer | null; examples: readonly string[]; error: string | null; now: number;
  open: boolean; onOpen: (open: boolean) => void;
}) {
  const { conversation, composer, now, open, onOpen } = props;
  const assistant = conversation.kind === "ready" ? conversation.value : null;
  const messages = assistant?.messages ?? [];
  const running = turnRuns(assistant?.turn);
  const log = useRef<HTMLDivElement>(null);
  const toggle = useRef<HTMLButtonElement>(null);
  const id = useId();
  // The newest is at the bottom, where the line is.
  useEffect(() => { log.current?.scrollTo?.({ top: log.current.scrollHeight }); }, [open, messages.length, assistant?.turn?.state]);
  const turn = assistant?.turn ? <Turn turn={assistant.turn} message={messages.find((message) => message.id === assistant.turn!.messageId)} composer={composer} /> : null;
  return <section
    className="chat" aria-label="Assistant"
    onKeyDown={(event) => {
      if (event.key !== "Escape" || !open || event.defaultPrevented) return;
      // Escape would leave the page.
      event.preventDefault();
      onOpen(false);
      toggle.current?.focus();
    }}
  >
    {open ? <div id={id} className="chat-panel">
      <header>
        <h3>Assistant</h3>
        {composer && messages.length && !running ? <button type="button" className="button quiet small" disabled={composer.disabled} onClick={composer.onClear}>Clear</button> : null}
        <button type="button" className="icon-button" aria-label="Close the conversation" onClick={() => onOpen(false)}><Glyph name="close" /></button>
      </header>
      <div className="chat-log" ref={log} role="log" aria-label="Conversation" tabIndex={0}>
        {conversation.kind === "loading" ? <p className="quiet">Loading…</p> : null}
        {assistant && !messages.length ? composer
          ? <div className="chat-start">
            <p>Say what should happen to a pull request. You see the change before it is applied.</p>
            <ul>{props.examples.map((example) => <li key={example}><button type="button" onClick={() => composer.onExample(example)}>{example}</button></li>)}</ul>
          </div>
          : <p className="quiet">Nobody has asked for a change yet.</p> : null}
        {messages.map((message) => <Message key={message.id} message={message} assistant={assistant!} now={now} />)}
        {turn}
      </div>
    </div> : turn}
    {conversation.kind === "failed" ? <p className="access-error" role="alert">{conversation.message}</p> : null}
    <div className="chat-line">
      <button ref={toggle} type="button" className="button chat-toggle" aria-expanded={open} aria-controls={open ? id : undefined} onClick={() => onOpen(!open)}><Glyph name="comment" />{messages.length ? "Conversation" : composer ? "Examples" : "Conversation"}</button>
      {composer ? <ChatBox composer={composer} running={running} error={props.error} placeholder="What should change?" hint="Everyone on this server can read it" /> : <p className="chat-viewer">Only an admin can ask for changes.</p>}
    </div>
  </section>;
}

function Message(props: { message: WorkflowAssistantMessageDto; assistant: WorkflowAssistantDto; now: number }) {
  const { message, assistant } = props;
  const proposal = message.proposalId && assistant.proposal?.id === message.proposalId ? assistant.proposal : null;
  return <ChatMessage message={message} now={props.now} about={message.subject ? cleanLine(message.subject.name, 120) : null}>
    {proposal ? <p className="message-proposal"><strong>{cleanLine(proposal.title, 200)}</strong><span>{proposalStanding(proposal)}</span></p>
      : message.proposalId ? <p className="message-proposal"><span>Earlier proposal, replaced</span></p> : null}
  </ChatMessage>;
}

/** One message of a conversation with an assistant, and below it what came
    with it. */
export function ChatMessage(props: { message: Pick<WorkflowAssistantMessageDto, "author" | "actor" | "text" | "sentAtEpochMs">; about?: string | null; now: number; children?: ReactNode }) {
  const { message } = props;
  return <article className={`message from-${message.author}`}>
    <p className="message-head"><strong>{messageAuthor(message)}</strong><Elapsed since={message.sentAtEpochMs} now={props.now} /></p>
    {props.about ? <p className="message-about">About {props.about}</p> : null}
    <p className="message-text">{cleanText(message.text, 9_000)}</p>
    {props.children}
  </article>;
}

function Turn(props: { turn: WorkflowAssistantTurnDto; message: WorkflowAssistantMessageDto | undefined; composer: Composer | null }) {
  const { turn, message, composer } = props;
  const works = countingNow(turn) ? COUNTING : turn.state === "waiting" ? WAITS_FOR_AGENTS : "Reading the workflow and the repository";
  return <ChatTurn
    works={turnRuns(turn) ? works : null} failure={turnFailure(turn)} failed={turn.state === "failed"} disabled={composer?.disabled ?? true}
    help={turnNeedsRuntimes(turn) ? <SeeRuntimes /> : turnNeedsGitHub(turn) ? <a href={routeHref({ view: "github" })}>See GitHub</a> : null}
    onCancel={composer ? () => composer.onCancel(turn.id) : null} onSendAgain={composer && message ? () => composer.onSendAgain(message) : null}
  />;
}

export const WAITS_FOR_AGENTS = "Waiting: other agents are using the server";
export const SeeRuntimes = () => <a href={routeHref({ view: "teamRuntimes" })}>See Runtimes</a>;

/** The last message while it is worked on, and why it got no answer. */
export function ChatTurn(props: {
  /** What it does now; null once it ended. */ works: string | null; failure: string | null; failed: boolean; /** Where to look. */ help: ReactNode;
  disabled: boolean; /** Both null for someone who may only read. */ onCancel: (() => void) | null; onSendAgain: (() => void) | null;
}) {
  const { works, failure, failed, help, disabled, onCancel, onSendAgain } = props;
  if (works) return <div className="turn" role="status">
    <span className="spinner" aria-hidden="true" />
    <span>{works}</span>
    {onCancel ? <button type="button" className="button quiet small" disabled={disabled} onClick={onCancel}>Cancel</button> : null}
  </div>;
  if (!failure) return null;
  return <div className="turn" role={failed ? "alert" : "status"}>
    <span className={`status-dot${failed ? " failed" : ""}`} />
    <span>{failure}{help ? <> {help}</> : null}</span>
    {onSendAgain ? <button type="button" className="button quiet small" disabled={disabled} onClick={onSendAgain}>Send again</button> : null}
  </div>;
}

/** The line a message is written in. */
export function ChatBox(props: {
  composer: Pick<Composer, "text" | "subject" | "focus" | "disabled" | "onText" | "onDropSubject" | "onSend">; running: boolean; error: string | null; placeholder: string; /** Who reads it. */ hint: string;
}) {
  const { composer, running } = props;
  const id = useId();
  const box = useRef<HTMLTextAreaElement>(null);
  useEffect(() => {
    if (!composer.focus) return;
    // After the page took the focus for itself on a new route.
    const timer = setTimeout(() => {
      const field = box.current;
      field?.focus();
      field?.setSelectionRange(field.value.length, field.value.length);
    }, 0);
    return () => clearTimeout(timer);
  }, [composer.focus]);
  const over = new TextEncoder().encode(composer.text.trim()).length > MESSAGE_MAX_BYTES;
  const blocked = composer.disabled || running || over || !composer.text.trim();
  return <form className="chat-box" onSubmit={(event) => { event.preventDefault(); if (!blocked) composer.onSend(); }}>
    {props.error ? <p className="access-error" role="alert">{props.error}</p> : null}
    {composer.subject ? <p className="chat-subject"><span>About <strong>{composer.subject}</strong></span><button type="button" className="link-button" onClick={composer.onDropSubject}>Remove</button></p> : null}
    <label className="visually-hidden" htmlFor={id}>Message to the assistant</label>
    <div className="chat-send">
      <textarea
        id={id} ref={box} rows={1} value={composer.text} placeholder={props.placeholder} aria-invalid={over || undefined} aria-describedby={`${id}-hint`}
        onChange={(event) => composer.onText(event.target.value)}
        onKeyDown={(event) => {
          // Escape would leave the page.
          if (event.key === "Escape") { event.preventDefault(); event.currentTarget.blur(); }
          if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) { event.preventDefault(); if (!blocked) composer.onSend(); }
        }}
      />
      <button type="submit" className="button" disabled={blocked}>Ask</button>
    </div>
    <p id={`${id}-hint`} className={`field-hint${over ? " over" : ""}`}>{over ? "This message is too long." : props.hint}</p>
  </form>;
}
