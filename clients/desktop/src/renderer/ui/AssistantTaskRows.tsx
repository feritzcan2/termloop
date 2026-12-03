import type { PlaybookRuntimeResult, PlaybookWaitingOnDto, PlaybookWatchDto, TaskWorktreeCleanupPreviewDto } from "@termloop/contract/current";
import { useState, type PointerEvent } from "react";
import { taskJiraIssueKey, type Task, type TaskDeleteWorktreeResult, type TaskDeleteWorktreeReview } from "../model.js";
import { taskCardTitle } from "../task-card-copy.js";
import { OverlayPortal } from "./OverlayPortal.js";
import { DeleteTaskDialog } from "./task-dialogs/delete-task-dialog.js";
import { useOverlayLease } from "./overlay-lease.js";
import { PlaybookTaskNotes, type SavePlaybookTaskNotes } from "./PlaybookTaskNotes.js";
import { Icon } from "./Icon.js";
import { PlaybookTaskHistory, type LoadPlaybookTaskTimeline } from "./PlaybookTaskHistory.js";
import { PlaybookTaskDecisionStrip, type PlaybookTaskDecisionHandle } from "./PlaybookTaskDecision.js";
import type { CompanionMessageDto } from "@termloop/contract/current";
import { PlaybookTaskStewardMessages, type StewardMessagesSeen, type TaskStewardMessage } from "./PlaybookTaskStewardMessages.js";

/** What the Steward said about each Task, read once by the rail. */
export type PlaybookTaskStewardFeed = Readonly<{
  byTask: ReadonlyMap<string, readonly TaskStewardMessage[]>;
  transcript: readonly CompanionMessageDto[];
  seen: StewardMessagesSeen;
}>;

export type AssistantTaskPlacement = Readonly<{
  byRoutineId: ReadonlyMap<string, readonly Task[]>;
  completed: readonly Task[];
  unplaced: readonly Task[];
  closed: readonly Task[];
}>;

/** One line naming what a Task's step waits on, as its evaluator reported it.
    A connector wait reads as an evaluation that cannot run, not as progress. */
export function playbookWaitingOnCaption(
  waitingOn: PlaybookWaitingOnDto | undefined,
  watches: readonly PlaybookWatchDto[] = [],
): string | undefined {
  if (!waitingOn) return undefined;
  const reference = waitingOn.reference?.trim();
  const suffix = reference ? ` ${reference}` : "";
  switch (waitingOn.kind) {
    case "connector":
      return `Can't evaluate: ${reference || "a connector"} unavailable`;
    case "githubRun":
      return `Waiting on GitHub run${suffix}`;
    case "pullRequest":
      return `Waiting on pull request${suffix}`;
    case "jiraIssue":
      return `Waiting on Jira${suffix}`;
    case "agentWork":
      return "Waiting on the Task Agent";
    case "watch": {
      const watch = watches.find((value) => value.id === waitingOn.watchId);
      return `Waiting on ${watch?.title ?? waitingOn.watchId ?? "a watch"}${suffix}`;
    }
    default:
      return reference ? `Waiting on ${reference}` : undefined;
  }
}

/** The runtime is the authority for a Task's current pipeline position. Closed
    Tasks stay in their own archive group even if a just-refreshed runtime still
    mentions them, and a Task is rendered only at its first reported position. */
export function assistantTaskPlacement(
  tasks: readonly Task[],
  runtime: PlaybookRuntimeResult | null,
  renderedRoutineIds?: ReadonlySet<string>,
): AssistantTaskPlacement {
  const openTasks = tasks.filter((task) => task.status === "open");
  const taskById = new Map(openTasks.map((task) => [task.id, task]));
  const placed = new Set<string>();
  const take = (taskIds: readonly string[]): Task[] => taskIds.flatMap((taskId) => {
    const task = taskById.get(taskId);
    if (!task || placed.has(taskId)) return [];
    placed.add(taskId);
    return [task];
  });
  const byRoutineId = new Map<string, readonly Task[]>();
  for (const step of runtime?.steps ?? []) {
    if (renderedRoutineIds && !renderedRoutineIds.has(step.routineId)) continue;
    const positioned = take(step.waitingTaskIds);
    if (positioned.length > 0) {
      byRoutineId.set(step.routineId, [...(byRoutineId.get(step.routineId) ?? []), ...positioned]);
    }
  }
  const completed = take(runtime?.doneTaskIds ?? []);
  return {
    byRoutineId,
    completed,
    unplaced: openTasks.filter((task) => !placed.has(task.id)),
    closed: tasks.filter((task) => task.status === "closed"),
  };
}

/** Closing a completed Task from the Playbook reuses the Task rail's close
    path: a Task with a worktree goes through the same inspected removal
    dialog, and one without a worktree closes directly. */
export type CloseCompletedTask = Readonly<{
  inspect(taskId: string): Promise<TaskWorktreeCleanupPreviewDto>;
  closeTaskAndWorktree(taskId: string, review?: TaskDeleteWorktreeReview): Promise<TaskDeleteWorktreeResult>;
  busyTaskIds: ReadonlySet<string>;
  overlayContainer: Element | undefined;
  /** The native terminal sits above the page; while the dialog is open it
      must hold an overlay lease or the terminal keeps its clicks and focus. */
  overlayVisibilityChanged(visible: boolean): void;
}>;

function CloseCompletedTaskButton(props: { task: Task; close: CloseCompletedTask; disabled?: boolean | undefined }) {
  const [reviewing, setReviewing] = useState(false);
  useOverlayLease(reviewing, props.close.overlayVisibilityChanged);
  const busy = props.close.busyTaskIds.has(props.task.id);
  const label = props.task.worktree
    ? `Close ${props.task.title} and remove its worktree`
    : `Close ${props.task.title}`;
  return <>
    <button
      type="button"
      className="assistant-task-close"
      aria-label={label}
      title={props.task.worktree ? "Close Task and remove worktree" : "Close Task"}
      disabled={props.disabled || busy}
      onClick={() => {
        if (props.task.worktree) setReviewing(true);
        else void props.close.closeTaskAndWorktree(props.task.id);
      }}
    ><Icon name="close" /></button>
    {reviewing ? <OverlayPortal container={props.close.overlayContainer}><DeleteTaskDialog
      task={props.task}
      inspect={props.close.inspect}
      close={() => setReviewing(false)}
      closeAfterWorktreeRemoval
      remove={(review) => { void props.close.closeTaskAndWorktree(props.task.id, review); }}
    /></OverlayPortal> : null}
  </>;
}

/** Pointer travel under which a drag that dropped nowhere reads as a click. */
/** Pointer travel before a press on a Task row becomes a drag. Anything
    shorter stays a click, so the row opens on every ordinary press. */
const PLAYBOOK_ROW_DRAG_START_PX = 8;

export function playbookPointerStartsDrag(
  start: { x: number; y: number },
  point: { clientX: number; clientY: number },
): boolean {
  return Math.hypot(point.clientX - start.x, point.clientY - start.y) > PLAYBOOK_ROW_DRAG_START_PX;
}

type PlaybookPressPoint = { clientX: number; clientY: number; type: string; preventDefault(): void };

/** Follows one press on a Task row through window pointer events: it becomes
    a drag only after enough travel and ends on release or cancel. Returns the
    press's abandon, which detaches it without dropping. */
export function trackPlaybookTaskPress(
  events: Pick<EventTarget, "addEventListener" | "removeEventListener">,
  start: { x: number; y: number },
  handlers: {
    dragStarted(): void;
    dragMoved(point: PlaybookPressPoint): void;
    /** A drag ended; `point` is its release, or undefined when cancelled or abandoned. */
    dragEnded(point: PlaybookPressPoint | undefined): void;
  },
): () => void {
  let dragging = false;
  const move = (event: Event) => {
    const point = event as unknown as PlaybookPressPoint;
    if (!dragging) {
      if (!playbookPointerStartsDrag(start, point)) return;
      dragging = true;
      handlers.dragStarted();
    }
    point.preventDefault();
    handlers.dragMoved(point);
  };
  let attached = true;
  const end = (point: PlaybookPressPoint | undefined) => {
    if (!attached) return;
    attached = false;
    events.removeEventListener("pointermove", move);
    events.removeEventListener("pointerup", finish);
    events.removeEventListener("pointercancel", finish);
    if (dragging) handlers.dragEnded(point?.type === "pointerup" ? point : undefined);
  };
  const finish = (event: Event) => end(event as unknown as PlaybookPressPoint);
  events.addEventListener("pointermove", move);
  events.addEventListener("pointerup", finish);
  events.addEventListener("pointercancel", finish);
  return () => end(undefined);
}

/** The step a dragged Task would land on: only a step that currently accepts
    the drop carries its routine id. */
export function playbookDropTarget(element: Element | null): { step: number; routineId: string } | undefined {
  const node = element?.closest<HTMLElement>("[data-playbook-drop-routine]");
  const routineId = node?.dataset.playbookDropRoutine;
  const step = Number(node?.dataset.playbookDropPosition);
  return routineId && Number.isInteger(step) ? { step, routineId } : undefined;
}

export function AssistantTaskRow(props: {
  task: Task;
  /** Every Task whose own step check is running; each is checked independently. */
  processingTaskIds: readonly string[];
  openTask(taskId: string): void;
  saveTaskNotes?: SavePlaybookTaskNotes | undefined;
  /** Opens this Task's retained Playbook check history beside the row. */
  loadTaskTimeline?: LoadPlaybookTaskTimeline | undefined;
  notesDisabled?: boolean | undefined;
  dragging?: boolean;
  /** The Task pointed at or clicked in the Task rail. */
  highlighted?: boolean | undefined;
  /** Pointing at the row lets the Shell mark the same Task in the Task rail. */
  taskHovered?: ((taskId: string | undefined) => void) | undefined;
  /** A press on an open Task's row; the rail turns it into a pointer drag
      once it travels, and leaves a press that does not as the row's click. */
  beginDrag?: ((task: Task, event: PointerEvent<HTMLButtonElement>) => void) | undefined;
  decision?: PlaybookTaskDecisionHandle | null | undefined;
  stewardFeed?: PlaybookTaskStewardFeed | undefined;
  openSteward?: (() => void) | undefined;
  closeTask?: CloseCompletedTask | undefined;
  /** What the Task's step waits on, from its newest unpassed evaluation. */
  waitingCaption?: string | undefined;
  /** Offered only at a human gate: the approver passes the Task through it. */
  approve?: { approver: string | null; busy: boolean; run(): void } | undefined;
}) {
  const decision = props.decision?.decision.taskIds.includes(props.task.id) ? props.decision : null;
  const processing = props.processingTaskIds.includes(props.task.id);
  const draggable = props.task.status === "open" && props.beginDrag !== undefined;
  /** The ticket key leads the title, as on the Task rail's card. */
  const title = taskCardTitle(props.task.title, props.task.jira_url ? taskJiraIssueKey(props.task.jira_url) : undefined);
  return <div className="assistant-task-item" role="listitem"><button
    type="button"
    className={`assistant-task-row${processing ? " processing" : ""}${props.dragging ? " dragging" : ""}${props.highlighted ? " highlighted" : ""}`}
    data-highlighted={props.highlighted ? "true" : undefined}
    data-playbook-task-id={draggable ? props.task.id : undefined}
    data-playbook-processing={processing ? "true" : undefined}
    aria-label={processing ? `${props.task.title}, processing now` : props.task.title}
    onPointerDown={draggable ? (event) => {
      if (event.button === 0) props.beginDrag?.(props.task, event);
    } : undefined}
    onClick={() => props.openTask(props.task.id)}
    onMouseEnter={props.taskHovered ? () => props.taskHovered?.(props.task.id) : undefined}
    onMouseLeave={props.taskHovered ? () => props.taskHovered?.(undefined) : undefined}
  >
    <span className="assistant-task-icon" aria-hidden="true"><Icon name="task" /></span>
    <span className="assistant-task-copy">
      <strong>{title.key ? <span className="assistant-task-key">{title.key}</span> : null}{title.scope ? `[${title.scope}] ` : ""}{title.title}</strong>
      <small>{props.task.branch?.name ?? (props.task.worktree ? "Worktree ready" : "No worktree")}</small>
      {props.waitingCaption ? <small className={`assistant-task-waiting${props.waitingCaption.startsWith("Can't") ? " unavailable" : ""}`}>{props.waitingCaption}</small> : null}
    </span>
    {processing ? <em>Active</em> : null}
  </button>{props.approve && props.task.status === "open"
    ? <button
      type="button"
      className="assistant-task-approve"
      aria-label={`Approve ${props.task.title} and pass this gate`}
      title={props.approve.approver ? `Approve as ${props.approve.approver} and move to the next step` : "Approve and move to the next step"}
      disabled={props.notesDisabled || props.approve.busy}
      onClick={props.approve.run}
    ><Icon name="check" /></button>
    : null}{props.closeTask && props.task.status === "open"
    ? <CloseCompletedTaskButton task={props.task} close={props.closeTask} disabled={props.notesDisabled} />
    : null}{props.stewardFeed ? <PlaybookTaskStewardMessages
      task={props.task}
      messages={props.stewardFeed.byTask.get(props.task.id) ?? []}
      transcript={props.stewardFeed.transcript}
      seen={props.stewardFeed.seen}
      openSteward={props.openSteward}
    /> : null}{props.loadTaskTimeline ? <PlaybookTaskHistory task={props.task} load={props.loadTaskTimeline} />
    : null}{props.saveTaskNotes ? <PlaybookTaskNotes task={props.task} save={props.saveTaskNotes} disabled={props.notesDisabled} /> : null}
  {decision ? <PlaybookTaskDecisionStrip
    taskTitle={props.task.title}
    handle={decision}
    disabled={props.notesDisabled}
    openSteward={props.openSteward ?? (() => props.openTask(props.task.id))}
  /> : null}</div>;
}

export function AssistantTaskTail(props: {
  placement: AssistantTaskPlacement;
  processingTaskIds: readonly string[];
  openTask(taskId: string): void;
  saveTaskNotes?: SavePlaybookTaskNotes | undefined;
  loadTaskTimeline?: LoadPlaybookTaskTimeline | undefined;
  notesDisabled?: boolean | undefined;
  draggingTaskId?: string | undefined;
  highlightedTaskId?: string | undefined;
  taskHovered?: ((taskId: string | undefined) => void) | undefined;
  beginDrag?: ((task: Task, event: PointerEvent<HTMLButtonElement>) => void) | undefined;
  decision?: PlaybookTaskDecisionHandle | null | undefined;
  stewardFeed?: PlaybookTaskStewardFeed | undefined;
  openSteward?: (() => void) | undefined;
  /** Offered only on Completed Tasks: they finished the Playbook and are ready to close. */
  closeTask?: CloseCompletedTask | undefined;
}) {
  const groups = [
    { key: "completed", label: "Completed Tasks", tasks: props.placement.completed },
    { key: "unplaced", label: "Tasks awaiting pipeline position", tasks: props.placement.unplaced },
  ] as const;
  return <>{groups.map((group) => group.tasks.length > 0 ? <section
    key={group.key}
    className={`assistant-task-tail ${group.key}`}
    aria-label={group.label}
  >
    <span className="ar-routines-label">{group.label} · {group.tasks.length}</span>
    <div role="list">{group.tasks.map((task) => <AssistantTaskRow
      key={task.id}
      task={task}
      processingTaskIds={props.processingTaskIds}
      openTask={props.openTask}
      saveTaskNotes={props.saveTaskNotes}
      loadTaskTimeline={props.loadTaskTimeline}
      notesDisabled={props.notesDisabled}
      dragging={props.draggingTaskId === task.id}
      highlighted={props.highlightedTaskId === task.id}
      taskHovered={props.taskHovered}
      beginDrag={props.beginDrag}
      decision={props.decision}
      stewardFeed={props.stewardFeed}
      openSteward={props.openSteward}
      closeTask={group.key === "completed" ? props.closeTask : undefined}
    />)}</div>
  </section> : null)}</>;
}
