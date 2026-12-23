import type { PlaybookDecisionActorDto, PlaybookStepProgressDto } from "@termloop/contract/current";
import { normalizeReason, passedMilestoneCount, type DecisionOutcome, type PositionDecision } from "../../state/decision.js";
import { projectLines } from "../../model/workflow-lines.js";
import type { TeamsProjectSnapshot } from "../../state/teams-snapshot.js";

/** Applies a hand-given decision to an in-memory Project the way the daemon
    does (`playbook.taskPositionSet`): the first N steps count as passed,
    every later answer is dropped, and the move is kept as the Task's last
    manual move. Returns a refusal or conflict instead when the daemon
    would. For looking at the UI without a daemon only. */
export function applyFixtureDecision(
  project: TeamsProjectSnapshot,
  decision: PositionDecision,
  actor: PlaybookDecisionActorDto,
  now: number,
): Readonly<{ outcome: DecisionOutcome; project: TeamsProjectSnapshot }> {
  const { playbook, runtime } = project;
  const reason = normalizeReason(decision.reason);
  if (!reason) return { outcome: { kind: "refused", message: "The server refused the decision: reason is required. Nothing was changed." }, project };
  if (!playbook || !runtime) return { outcome: { kind: "refused", message: "This Project has no Playbook. Nothing was changed." }, project };
  const ids = playbook.milestones.map((milestone) => milestone.id);
  const from = passedMilestoneCount(decision.taskId, ids, runtime);
  if (playbook.revision !== decision.expectedPlaybookRevision || from !== decision.fromPassedMilestoneCount) {
    return { outcome: { kind: "conflict", message: "The change moved since you looked. Nothing was changed. Review it again." }, project };
  }
  const to = decision.toPassedMilestoneCount;
  // On independent lines a decision is about one of them; the others stay.
  const line = runtime.taskLines ? projectLines(project).find((value) => from! < value.end) : undefined;
  const steps = runtime.steps.map((step) => {
    const index = ids.indexOf(step.milestoneId);
    if (line && (index < line.first || index >= line.end)) return step;
    const kept = step.progress.filter((row) => row.taskId !== decision.taskId);
    const previous = step.progress.find((row) => row.taskId === decision.taskId);
    let progress = kept;
    if (index < to) {
      const passed: PlaybookStepProgressDto = previous?.verdict === "passed"
        ? previous
        : { evaluator: "user", deterministicFallback: null, taskId: decision.taskId, verdict: "passed", evidence: "", decidedAtEpochMs: now, nextAttemptAtEpochMs: null, decidedBy: actor, decisionReason: reason };
      progress = [...kept, passed];
    }
    return {
      ...step,
      progress,
      waitingTaskIds: [...step.waitingTaskIds.filter((id) => id !== decision.taskId), ...(index === to && index < (line?.end ?? ids.length) ? [decision.taskId] : [])],
    };
  });
  const move = {
    taskId: decision.taskId,
    movedBy: actor,
    reason,
    fromPassedMilestoneCount: from,
    toPassedMilestoneCount: to,
    playbookRevision: playbook.revision,
    movedAtEpochMs: now,
  };
  return {
    outcome: { kind: "recorded" },
    project: {
      ...project,
      runtime: {
        ...runtime,
        steps,
        ...(runtime.stoppedTasks ? { stoppedTasks: runtime.stoppedTasks.filter((stopped) => stopped.taskId !== decision.taskId) } : {}),
        ...(runtime.taskRoutes ? { taskRoutes: runtime.taskRoutes.map((route) => route.taskId === decision.taskId ? { taskId: route.taskId, path: ids.slice(0, to + 1), stepEntries: [] } : route) } : {}),
        ...(runtime.taskLines ? { taskLines: runtime.taskLines.map((task) => task.taskId !== decision.taskId ? task : {
          ...task, lines: task.lines.map((value) => value.startMilestoneId !== line?.start ? value : {
            startMilestoneId: value.startMilestoneId, ...(value.startedAtEpochMs === undefined ? {} : { startedAtEpochMs: value.startedAtEpochMs }),
            ...(to < line.end ? { state: "at" as const, milestoneId: ids[to]! } : { state: "done" as const }),
          }),
        }) } : {}),
        doneTaskIds: [...runtime.doneTaskIds.filter((id) => id !== decision.taskId), ...(to >= ids.length ? [decision.taskId] : [])],
        lastManualMoves: [...(runtime.lastManualMoves ?? []).filter((value) => value.taskId !== decision.taskId), move],
        stateRevision: runtime.stateRevision + 1,
      },
    },
  };
}
