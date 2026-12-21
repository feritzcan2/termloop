import type { SessionDto, SessionKind, SessionLifecycleState } from "@termloop/contract/current";
import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";
import { isSessionId } from "../transport/terminal/watch-frames.js";
import { cleanLine } from "./untrusted.js";

/** Why a Session belongs to a change. Every relation is a fact the daemon
    reports; none is guessed from names, folders or terminal output.

    - `evaluator`: `playbook.runtime` lists it as the evaluator checking this
      Task at a step (`evaluations[].sessionId`), or the daemon launched it
      from the built-in Playbook evaluator template.
    - `taskAgent`: the Task Agent an evaluation forked from
      (`evaluations[].sourceSessionId`), the Session that reported a step for
      this Task (`steps[].agentReports[].sessionId`), or an agent the daemon
      counts as running in the Task's worktree
      (`task.worktree_presence.attached_sessions`).
    - `worktreeTerminal`: a plain terminal the daemon counts as running in
      the Task's worktree. */
export type ChangeSessionRole = "evaluator" | "taskAgent" | "worktreeTerminal";

export type ChangeSessionView = Readonly<{
  sessionId: string;
  role: ChangeSessionRole;
  /** Display name: the Session's own name (cleaned) or its role. */
  label: string;
  /** The step an evaluator is checking, when the runtime says so. */
  stepTitle: string | null;
  kind: SessionKind | null;
  /** `null` when `session.list` does not list it (gone, or unreadable). */
  lifecycle: SessionLifecycleState | null;
  /** The runtime epoch to attach with; null when not listed. */
  epoch: number | null;
  /** Only a running, listed Session has a live terminal to watch. */
  watchable: boolean;
}>;

const EVALUATOR_TEMPLATE = "builtin.agent.playbook-evaluator";

const ROLE_LABELS: Record<ChangeSessionRole, string> = {
  evaluator: "Evaluator agent",
  taskAgent: "Task Agent",
  worktreeTerminal: "Terminal",
};

const ROLE_ORDER: Record<ChangeSessionRole, number> = { evaluator: 0, taskAgent: 1, worktreeTerminal: 2 };

/** The Sessions that belong to one change, evaluators first. */
export function changeSessions(snapshot: TeamsProjectSnapshot, taskId: string): ChangeSessionView[] {
  const listed = new Map<string, SessionDto>((snapshot.sessions ?? []).map((session) => [session.id, session]));
  const milestones = snapshot.playbook?.milestones ?? [];
  const stepTitleOf = (routineId: string): string | null => {
    const step = snapshot.runtime?.steps.find((value) => value.routineId === routineId);
    const milestone = step ? milestones.find((value) => value.id === step.milestoneId) : undefined;
    return milestone ? cleanLine(milestone.title, 120) || "Untitled step" : null;
  };
  const related = new Map<string, { role: ChangeSessionRole; stepTitle: string | null }>();
  const relate = (sessionId: string | null | undefined, role: ChangeSessionRole, stepTitle: string | null = null) => {
    if (!sessionId || !isSessionId(sessionId)) return;
    const existing = related.get(sessionId);
    if (!existing || ROLE_ORDER[role] < ROLE_ORDER[existing.role]) related.set(sessionId, { role, stepTitle: stepTitle ?? existing?.stepTitle ?? null });
  };

  for (const evaluation of snapshot.runtime?.evaluations ?? []) {
    if (evaluation.taskId !== taskId) continue;
    relate(evaluation.sessionId, "evaluator", stepTitleOf(evaluation.routineId));
    relate(evaluation.sourceSessionId, "taskAgent");
  }
  for (const step of snapshot.runtime?.steps ?? []) {
    for (const report of step.agentReports) if (report.taskId === taskId) relate(report.sessionId, "taskAgent");
  }
  const task = snapshot.tasks.find((value) => value.id === taskId);
  for (const attached of task?.worktree_presence?.attached_sessions ?? []) {
    const session = listed.get(attached.session_id);
    if (session?.process.template_ref === EVALUATOR_TEMPLATE) relate(attached.session_id, "evaluator");
    else relate(attached.session_id, attached.kind === "Agent" ? "taskAgent" : "worktreeTerminal");
  }

  return [...related].map(([sessionId, relation]) => {
    const session = listed.get(sessionId);
    const lifecycle = session?.lifecycle_state ?? null;
    return {
      sessionId,
      role: relation.role,
      label: cleanLine(session?.name ?? "", 80) || ROLE_LABELS[relation.role],
      stepTitle: relation.stepTitle,
      kind: session?.kind ?? null,
      lifecycle,
      epoch: session ? session.runtime_epoch : null,
      watchable: Boolean(session && lifecycle === "running" && session.archived_at_epoch_ms === null && Number.isSafeInteger(session.runtime_epoch)),
    };
  }).sort((left, right) => ROLE_ORDER[left.role] - ROLE_ORDER[right.role] || left.label.localeCompare(right.label) || left.sessionId.localeCompare(right.sessionId));
}

export function roleLabel(role: ChangeSessionRole): string {
  return ROLE_LABELS[role];
}
