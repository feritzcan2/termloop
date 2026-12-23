import type { TaskSourceFailureReason, TaskSourceRuntimeState } from "@termloop/contract/current";
import type { TeamsProjectSnapshot, TeamsSnapshot } from "../state/teams-snapshot.js";
import { candidatesByTask, changeView, gateKind, projectChanges, type AttentionKind, type ChangeView, type GateKind } from "./change-model.js";
import { everyoneOff } from "./developer-model.js";
import { cleanLine } from "./untrusted.js";

export type BoardColumn = Readonly<{
  /** Milestone id, or `done` / `stopped` / `unplaced` / `off` for the
      synthetic columns. */
  id: string;
  title: string;
  gate: GateKind | null;
  changes: readonly ChangeView[];
  attentionCount: number;
}>;

export type SourceView = Readonly<{
  id: string;
  name: string;
  trackedBranches: readonly string[];
  enabled: boolean;
  runtimeState: TaskSourceRuntimeState;
  failureReason: TaskSourceFailureReason | null;
  lastSuccessfulAtEpochMs: number | null;
}>;

export type ProjectBoard = Readonly<{
  projectId: string;
  name: string;
  pipelineName: string | null;
  columns: readonly BoardColumn[];
  changeCount: number;
  attentionCount: number;
  /** Nothing starts here, as every developer is off. */
  everyoneOff: boolean;
  sources: readonly SourceView[];
}>;

export const DONE_COLUMN_ID = "done";
export const STOPPED_COLUMN_ID = "stopped";
export const OFF_COLUMN_ID = "off";
export const UNPLACED_COLUMN_ID = "unplaced";

/** Attention first (the kind people act on soonest first), then the oldest.
    A pull request closed without merging comes first: nothing about that
    change moves again until a person decides. */
const ATTENTION_ORDER: Record<AttentionKind, number> = { closedUnmerged: 0, stopped: 1, blocked: 2, noEvaluator: 3, cannotEvaluate: 4, humanGate: 5, reverted: 6 };

export function byUrgency(left: ChangeView, right: ChangeView): number {
  const leftRank = left.attention ? ATTENTION_ORDER[left.attention.kind] ?? 9 : 10;
  const rightRank = right.attention ? ATTENTION_ORDER[right.attention.kind] ?? 9 : 10;
  return leftRank - rightRank || left.sinceEpochMs - right.sinceEpochMs || left.taskId.localeCompare(right.taskId);
}

/** Changes grouped into one column per Playbook milestone, in Playbook order,
    then Done. Columns for changes that stopped, for ones the runtime has not
    placed yet, and for ones whose developer is off, wherever they stand,
    appear only when there are any. */
export function projectBoard(snapshot: TeamsProjectSnapshot): ProjectBoard {
  const all = projectChanges(snapshot);
  const changes = all.filter((change) => !change.off);
  const milestones = snapshot.playbook?.milestones ?? [];
  const column = (id: string, title: string, gate: GateKind | null, members: ChangeView[]): BoardColumn => {
    const sorted = [...members].sort(byUrgency);
    return { id, title, gate, changes: sorted, attentionCount: sorted.filter((change) => change.attention).length };
  };
  const columns: BoardColumn[] = [];
  const unplaced = changes.filter((change) => change.position.kind === "unplaced");
  if (unplaced.length) columns.push(column(UNPLACED_COLUMN_ID, "Not placed yet", null, unplaced));
  for (const milestone of milestones) {
    columns.push(column(
      milestone.id,
      cleanLine(milestone.title, 120),
      gateKind(milestone),
      changes.filter((change) => change.position.kind === "step" && change.position.milestoneId === milestone.id),
    ));
  }
  columns.push(column(DONE_COLUMN_ID, "Done", null, changes.filter((change) => change.position.kind === "done")));
  const stopped = changes.filter((change) => change.position.kind === "stopped");
  if (stopped.length) columns.push(column(STOPPED_COLUMN_ID, "Stopped", null, stopped));
  const off = all.filter((change) => change.off);
  // First where it is all there is, or the board would look empty.
  if (off.length) columns[changes.length ? "push" : "unshift"](column(OFF_COLUMN_ID, "Off", null, off));
  return {
    projectId: snapshot.project.id,
    name: cleanLine(snapshot.project.name, 120) || "Unnamed Project",
    pipelineName: snapshot.playbook ? cleanLine(snapshot.playbook.activePipelineName, 120) : null,
    columns,
    changeCount: all.length,
    attentionCount: changes.filter((change) => change.attention).length,
    everyoneOff: everyoneOff(snapshot),
    sources: snapshot.pullRequestSources.map((source) => ({
      id: source.id,
      name: cleanLine(source.name, 120),
      trackedBranches: source.trackedBranches.map((branch) => cleanLine(branch, 120)),
      enabled: source.enabled,
      runtimeState: source.runtimeState,
      failureReason: source.failureReason,
      lastSuccessfulAtEpochMs: source.lastSuccessfulAtEpochMs,
    })),
  };
}

export type OverviewStep = Readonly<{ id: string; title: string; count: number; attentionCount: number; gate: GateKind | null }>;

export type OverviewProject = Readonly<{
  projectId: string;
  name: string;
  pipelineName: string | null;
  steps: readonly OverviewStep[];
  changeCount: number;
  attentionCount: number;
  hasPlaybook: boolean;
}>;

export type Overview = Readonly<{
  projects: readonly OverviewProject[];
  needsPerson: readonly ChangeView[];
  changeCount: number;
}>;

/** Counts per step for every Project and one list of every change that needs
    a person, most urgent and oldest first. */
export function overview(snapshot: TeamsSnapshot): Overview {
  const boards = snapshot.projects.map((project) => ({ project, board: projectBoard(project) }));
  const needsPerson = boards
    .flatMap(({ board }) => board.columns.flatMap((column) => column.changes))
    .filter((change) => change.attention)
    .sort(byUrgency);
  return {
    projects: boards.map(({ project, board }) => ({
      projectId: board.projectId,
      name: board.name,
      pipelineName: board.pipelineName,
      steps: board.columns.map((column) => ({
        id: column.id,
        title: column.title,
        count: column.changes.length,
        attentionCount: column.attentionCount,
        gate: column.gate,
      })),
      changeCount: board.changeCount,
      attentionCount: board.attentionCount,
      hasPlaybook: Boolean(project.playbook && project.playbook.milestones.length),
    })),
    needsPerson,
    changeCount: boards.reduce((total, { board }) => total + board.changeCount, 0),
  };
}

/** A change by its Task id, closed ones included so an old deep link still
    shows where the change ended. */
export function findChange(snapshot: TeamsSnapshot, projectId: string, taskId: string): ChangeView | null {
  const project = snapshot.projects.find((value) => value.project.id === projectId);
  const task = project?.tasks.find((value) => value.id === taskId);
  if (!project || !task) return null;
  return changeView(task, project, candidatesByTask(project.pullRequestCandidates).get(taskId), snapshot.teamAgents?.agents);
}
