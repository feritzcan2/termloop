import { useCallback, useMemo, useRef, useState } from "react";
import type { CompanionMessageDto } from "@termloop/contract/current";
import type { Task } from "../model.js";
import { companionMessageBadge } from "./companion-chat.js";
import { Icon } from "./Icon.js";
import { companionMessageTaskIds, type RoutineFindingTasks } from "./PlaybookTaskDecision.js";
import { ProposedActionSummary } from "./proposed-action.js";
import "./playbook-task-notes.css";

/** One Steward message about a Task, with how many identical repeats it
    stands for. The Steward restates the same finding on every wake, so the
    row shows it once, like the chat does. */
export type TaskStewardMessage = Readonly<{ message: CompanionMessageDto; repeats: number }>;

/** How many of a Task's Steward messages the row keeps; the full story stays
    in the Steward chat. */
const TASK_STEWARD_MESSAGE_LIMIT = 20;

/** Core's receipt for a finding the Steward set aside. It records that the
    Steward chose to do nothing, so it is not news about the Task. Core writes
    it as an `action` with this fixed lead (`record_steward_finding_resolution`). */
export function isDismissedFindingReceipt(message: CompanionMessageDto): boolean {
  return message.kind === "action"
    && (message.content.startsWith("Dismissed finding:") || message.content.startsWith("Dismissed a finding."));
}

/** Only these ask something of the user. Updates and completed actions
    restate movement the Playbook already shows, and a proposal or suggestion
    has its own decision strip on the row. */
const NEEDS_USER_KINDS: ReadonlySet<CompanionMessageDto["kind"]> = new Set(["attention", "problem"]);
/** A later message of these kinds means the Task moved on, so the questions
    before it are no longer open. */
const MOVED_ON_KINDS: ReadonlySet<CompanionMessageDto["kind"]> = new Set(["update", "action"]);

/** The Steward's still-open asks of the user per Task: `attention` and
    `problem` messages newer than the Task's latest update or completed
    action. A Task is tied by its own reference or through the Playbook
    findings a message answers. Dismissal receipts are ignored. Newest first. */
export function stewardMessagesByTask(
  messages: readonly CompanionMessageDto[],
  findingTasks: RoutineFindingTasks,
): ReadonlyMap<string, readonly TaskStewardMessage[]> {
  const byTask = new Map<string, TaskStewardMessage[]>();
  const movedOn = new Set<string>();
  const newestFirst = messages
    .filter((message) => message.author === "steward" && !isDismissedFindingReceipt(message))
    .sort((left, right) => right.sequence - left.sequence);
  for (const message of newestFirst) {
    for (const taskId of companionMessageTaskIds(message, findingTasks)) {
      if (movedOn.has(taskId)) continue;
      if (MOVED_ON_KINDS.has(message.kind)) { movedOn.add(taskId); continue; }
      if (!NEEDS_USER_KINDS.has(message.kind)) continue;
      const list = byTask.get(taskId) ?? [];
      const index = list.findIndex((entry) => entry.message.kind === message.kind && entry.message.content === message.content);
      if (index >= 0) list[index] = { message: list[index]!.message, repeats: list[index]!.repeats + 1 };
      else if (list.length < TASK_STEWARD_MESSAGE_LIMIT) list.push({ message, repeats: 1 });
      byTask.set(taskId, list);
    }
  }
  return byTask;
}

/** The newest Steward message sequence each Task has been looked at up to.
    Kept by the rail for this run of the app only: a viewer convenience, not
    a fact Core owns. */
export type StewardMessagesSeen = Readonly<{
  seenSequence(taskId: string): number;
  markSeen(taskId: string, sequence: number): void;
}>;

/** Messages older than this when the rail first reads the transcript count
    as already seen, so opening the app lights up only recent news. */
export const STEWARD_MESSAGE_FRESH_MS = 24 * 60 * 60 * 1000;

export function useStewardMessagesSeen(
  projectId: string,
  messages: readonly CompanionMessageDto[],
  now: () => number = Date.now,
): StewardMessagesSeen {
  const baseline = useRef<{ projectId: string; sequence: number } | null>(null);
  const [seen, setSeen] = useState<Readonly<{ projectId: string; byTask: ReadonlyMap<string, number> }>>(
    { projectId, byTask: new Map() });
  if (messages.length > 0 && baseline.current?.projectId !== projectId) {
    const cutoff = now() - STEWARD_MESSAGE_FRESH_MS;
    baseline.current = {
      projectId,
      sequence: messages.reduce((max, message) =>
        message.createdAtEpochMs < cutoff && message.sequence > max ? message.sequence : max, 0),
    };
  }
  const byTask = seen.projectId === projectId ? seen.byTask : undefined;
  const floor = baseline.current?.projectId === projectId ? baseline.current.sequence : Number.MAX_SAFE_INTEGER;
  const markSeen = useCallback((taskId: string, sequence: number) => setSeen((current) => {
    const next = new Map(current.projectId === projectId ? current.byTask : []);
    if ((next.get(taskId) ?? 0) >= sequence) return current;
    next.set(taskId, sequence);
    return { projectId, byTask: next };
  }), [projectId]);
  return useMemo(() => ({
    seenSequence: (taskId: string) => Math.max(floor, byTask?.get(taskId) ?? 0),
    markSeen,
  }), [byTask, floor, markSeen]);
}

/** A Task row's open Steward asks. The bell shows only while one is open,
    lights up while one is newer than the last look, and opens them in place. */
export function PlaybookTaskStewardMessages(props: {
  task: Task;
  messages: readonly TaskStewardMessage[];
  /** The whole transcript, so each chip reads a proposal's real outcome. */
  transcript: readonly CompanionMessageDto[];
  seen: StewardMessagesSeen;
  openSteward?: (() => void) | undefined;
}) {
  const [open, setOpen] = useState(false);
  const newest = props.messages[0]?.message.sequence ?? 0;
  if (newest === 0) return null;
  const unread = props.messages.filter((entry) => entry.message.sequence > props.seen.seenSequence(props.task.id)).length;
  const toggle = () => {
    setOpen(!open);
    props.seen.markSeen(props.task.id, newest);
  };
  const label = unread > 0
    ? `${unread} new Steward message${unread === 1 ? "" : "s"} for ${props.task.title}`
    : `Steward messages for ${props.task.title}`;
  return <>
    <button type="button" className={`playbook-steward-toggle${unread > 0 ? " unread" : ""}`}
      aria-label={label} title={unread > 0 ? "New Steward messages" : "Steward messages"}
      aria-expanded={open} onClick={toggle}>
      <Icon name="bell" />
      {unread > 0 ? <span className="playbook-steward-count">{unread}</span> : null}
    </button>
    {open ? <section className="playbook-task-steward" aria-label={`Steward messages for ${props.task.title}`}>
      <header>
        <strong>Steward</strong>
        {props.openSteward ? <button type="button" onClick={props.openSteward}>Open Steward</button> : null}
      </header>
      <ol>{props.messages.map(({ message, repeats }) => {
        const badge = companionMessageBadge(props.transcript, message);
        return <li key={message.id}>
          <div className="playbook-task-steward-meta">
            {badge ? <span className={`ap-msg-kind tone-${badge.tone}`}>{badge.label}</span> : null}
            <time dateTime={new Date(message.createdAtEpochMs).toISOString()}>{new Date(message.createdAtEpochMs).toLocaleString()}</time>
          </div>
          <ProposedActionSummary action={message.action} />
          <p>{message.content}</p>
          {repeats > 1 ? <small>Repeated {repeats}×</small> : null}
        </li>;
      })}</ol>
    </section> : null}
  </>;
}
