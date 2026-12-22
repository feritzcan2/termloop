import type { PlaybookRuntimeResult, SystemConnectionIdentityResult } from "@termloop/contract/current";

/** What the daemon says about this browser's own connection
    (`system.connectionIdentity`). The name is the one the server's owner
    gave the pairing code; it is untrusted display text. */
export type ConnectionIdentity = SystemConnectionIdentityResult;

export type IdentityState =
  | Readonly<{ kind: "pending" }>
  | Readonly<{ kind: "reported"; identity: ConnectionIdentity }>
  /** The server did not say (an older daemon without the method). Nothing
      is shown as if it knew, and no decision can be sent. */
  | Readonly<{ kind: "unreported" }>;

/** The hand-given moves the dashboard offers. All three are one
    `playbook.taskPositionSet`: the position the Task is set to differs.
    - `pass`: the current step counts as passed; the Task moves to the next.
    - `sendBack`: the Task returns to an earlier step; that step and every
      later one lose their answers and are checked again.
    - `recheck`: the Task stays where it is; the current step's answer is
      cleared and its check runs again now. TermLoop has no hand-given
      "blocked" verdict, so this is the nearest thing, and it is labelled as
      what it does. */
export type DecisionKind = "pass" | "sendBack" | "recheck";

export type PositionDecision = Readonly<{
  projectId: string;
  taskId: string;
  kind: DecisionKind;
  /** Where the person saw the Task: passed steps on the pipeline at
      `expectedPlaybookRevision`. The transport re-reads both before sending
      and refuses to send when either moved. */
  fromPassedMilestoneCount: number;
  toPassedMilestoneCount: number;
  expectedPlaybookRevision: number;
  reason: string;
}>;

/** What happened to a decision. Only `recorded` means the server accepted
    it; the dashboard then shows the server's own record after a refresh. */
export type DecisionOutcome =
  | Readonly<{ kind: "recorded" }>
  /** The server (or this dashboard's guard) refused it. Nothing changed. */
  | Readonly<{ kind: "refused"; message: string }>
  /** The change moved since the person looked. Nothing was sent or changed. */
  | Readonly<{ kind: "conflict"; message: string }>
  /** The connection ended before an answer: it may or may not have been
      recorded. */
  | Readonly<{ kind: "disconnected"; message: string }>;

/** The daemon's bound on a decision reason (`playbookTaskPositionSetParams.reason`). */
export const DECISION_REASON_MAX_BYTES = 600;

const encoder = new TextEncoder();

/** A reason as it is sent: line endings normalised and surrounding space
    trimmed. */
export function normalizeReason(reason: string): string {
  return reason.replace(/\r\n?/g, "\n").trim();
}

export function reasonBytes(reason: string): number {
  return encoder.encode(normalizeReason(reason)).length;
}

/** Why this reason cannot be sent, or null when it can. Mirrors the
    daemon's rule: not blank, at most 600 bytes, no control characters
    other than line breaks. */
export function reasonProblem(reason: string): string | null {
  const normalized = normalizeReason(reason);
  if (!normalized) return "A reason is required.";
  if (encoder.encode(normalized).length > DECISION_REASON_MAX_BYTES) return `The reason is longer than ${DECISION_REASON_MAX_BYTES} bytes.`;
  // eslint-disable-next-line no-control-regex
  if (/[\u0000-\u0009\u000b-\u001f\u007f-\u009f]/.test(normalized)) return "The reason contains characters the server does not accept (tabs or control characters).";
  return null;
}

/** How many steps a Task has passed on the pipeline `milestoneIds`, as the
    runtime view places it: the index of the step it waits at, or every step
    when it is done, or the step it stopped at. Null when the view does not
    place it. */
export function passedMilestoneCount(
  taskId: string,
  milestoneIds: readonly string[],
  runtime: Pick<PlaybookRuntimeResult, "steps" | "doneTaskIds" | "stoppedTasks">,
): number | null {
  for (const step of runtime.steps) {
    if (!step.waitingTaskIds.includes(taskId)) continue;
    const index = milestoneIds.indexOf(step.milestoneId);
    if (index >= 0) return index;
  }
  if (runtime.doneTaskIds.includes(taskId)) return milestoneIds.length;
  const stopped = runtime.stoppedTasks?.find((task) => task.taskId === taskId);
  const index = stopped ? milestoneIds.indexOf(stopped.milestoneId) : -1;
  return index >= 0 ? index : null;
}
