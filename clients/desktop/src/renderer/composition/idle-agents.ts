import type { AgentStatus, Session, Task, WorkflowExecution } from "../model.js";
import { isLiveSession, sessionDismissCommand, sessionIsPlaybookEvaluator, sessionLabel } from "../model.js";
import { agentIsWaitingOnPendingWakes } from "../session-presentation.js";
import { controlErrorMessage, sessionDismissErrorMessage } from "../control-error.js";
import type { DesktopApi } from "../transport/desktop-api.js";
import { askToHelpersForSources, taskAttachedSessionIds } from "../ui/TaskRail.js";
import type { IdleAgent, IdleAgentCloseResult } from "../ui/IdleAgentSettings.js";

type IdleAgentApi = Pick<DesktopApi, "projectList" | "sessionList" | "agentStatusList" | "taskList" | "workflowConfigurationList">;

const HOUR_MS = 60 * 60 * 1_000;

/// The Steward and Routine Workers are run by the daemon, not by the user.
const DAEMON_OWNED_TEMPLATES = new Set([
  "builtin.assistant.activation", "builtin.steward.executor", "builtin.worker.executor",
]);

/// An unobserved live Agent may be working, so it is never taken for idle.
function mayStillAct(status: AgentStatus): boolean {
  return status.status === "unknown" || status.status === "working" || status.status === "compacting"
    || agentIsWaitingOnPendingWakes(status) || (status.subagents?.length ?? 0) > 0;
}

/// Every Session a Task shows, helpers included. The projection lists only some
/// live Sessions and matches stopped ones by the exact worktree root, so any
/// Session started below a Task's worktree counts too.
function taskSessionIds(sessions: readonly Session[], tasks: readonly Task[]): ReadonlySet<string> {
  const sessionsById = new Map(sessions.map((session) => [session.id, session]));
  const attached = new Set(taskAttachedSessionIds(tasks, sessionsById));
  for (const task of tasks) {
    const root = task.worktree?.path;
    if (!root) continue;
    for (const session of sessions) {
      const cwd = session.process.cwd;
      if (cwd.startsWith(`${root}/`) || cwd.startsWith(`${root}\\`)) attached.add(session.id);
    }
  }
  return new Set([...attached, ...askToHelpersForSources(attached, sessionsById)]);
}

/// Agents outside every Task last used at least `idleMs` ago. One with no recorded activity stays:
/// nothing proves how long it has been unused.
export function selectIdleAgents(
  sessions: readonly Session[],
  statuses: readonly AgentStatus[],
  tasks: readonly Task[],
  executions: readonly WorkflowExecution[],
  idleMs: number,
  nowEpochMs: number,
): Session[] {
  const statusById = new Map(statuses.map((status) => [status.sessionId, status]));
  const kept = new Set([...taskSessionIds(sessions, tasks), ...executions
    .filter((execution) => execution.status !== "completed" || execution.taskId !== null)
    .flatMap((execution) => [execution.coordinatorSessionId, ...execution.participants.map((member) => member.sessionId)])]);
  const idle = sessions.filter((session) => {
    if (session.kind !== "Agent" || session.archived_at_epoch_ms !== null || !sessionDismissCommand(session)) return false;
    if (session.lifecycle_state === "resuming" || kept.has(session.id)) return false;
    if (DAEMON_OWNED_TEMPLATES.has(session.process.template_ref ?? "") || sessionIsPlaybookEvaluator(session)) return false;
    const status = statusById.get(session.id);
    const lastActivity = status?.lastActivityAtEpochMs;
    return !!status && !!lastActivity && !mayStillAct(status) && nowEpochMs - lastActivity >= idleMs;
  });
  // An Agent stays while a helper it asked is still in use: the answer returns to it.
  const idleIds = new Set(idle.map((session) => session.id));
  const live = sessions.filter((session) => session.archived_at_epoch_ms === null && isLiveSession(session));
  for (let changed = true; changed;) {
    changed = false;
    for (const helper of live) {
      const source = helper.ask_to_source_session_id;
      if (source && !idleIds.has(helper.id) && idleIds.delete(source)) changed = true;
    }
  }
  return idle.filter((session) => idleIds.has(session.id));
}

/// With `onlyId`, answers for that one Agent and reads no other Project's Tasks or workflows.
async function readIdle(api: IdleAgentApi, hours: number, now: number, onlyId?: string) {
  const [sessions, statuses] = await Promise.all([api.sessionList(), api.agentStatusList()]);
  const tasks: Task[] = [];
  const executions: WorkflowExecution[] = [];
  const wanted = () => selectIdleAgents(sessions, statuses, tasks, executions, hours * HOUR_MS, now)
    .filter((session) => onlyId === undefined || session.id === onlyId);
  // One at a time: the control connection refuses too many requests at once.
  for (const projectId of new Set(wanted().map((session) => session.project_id))) {
    tasks.push(...await api.taskList(projectId, undefined, "all"));
    executions.push(...(await api.workflowConfigurationList({ projectId })).executions);
  }
  return { sessions: wanted(), statuses };
}

export async function findIdleAgents(api: IdleAgentApi, hours: number, now = Date.now()): Promise<IdleAgent[]> {
  const [projects, { sessions, statuses }] = await Promise.all([api.projectList(), readIdle(api, hours, now)]);
  const names = new Map(projects.map((project) => [project.id, project.name]));
  const lastActivity = new Map(statuses.map((status) => [status.sessionId, status.lastActivityAtEpochMs ?? 0]));
  return sessions.map((session) => ({
    id: session.id, name: sessionLabel(session), projectName: names.get(session.project_id) ?? "Unknown project",
    lastActivityAtEpochMs: lastActivity.get(session.id) ?? 0,
  }));
}

/** Closes only the Agents the user confirmed, and checks each one again right
 * before closing it, so an Agent used in the meantime stays open. */
export async function closeIdleAgents(
  api: IdleAgentApi,
  hours: number,
  confirmedIds: readonly string[],
  dismiss: (session: Session) => Promise<void>,
): Promise<IdleAgentCloseResult> {
  const result: IdleAgentCloseResult = { closed: 0, skipped: 0, failures: [] };
  for (const id of confirmedIds) {
    let session: Session | undefined;
    try {
      session = (await readIdle(api, hours, Date.now(), id)).sessions[0];
    } catch (error) {
      // Without a fresh reading nothing more may be closed.
      result.failures.push(`Stopped before closing the rest: ${controlErrorMessage(error)}`);
      break;
    }
    if (!session) { result.skipped += 1; continue; }
    try {
      await dismiss(session);
      result.closed += 1;
    } catch (error) {
      result.failures.push(`${sessionLabel(session)}: ${sessionDismissErrorMessage(error)}`);
    }
  }
  return result;
}
