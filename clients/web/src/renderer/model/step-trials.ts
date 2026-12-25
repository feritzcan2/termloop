import type { PlaybookActionRunDto, PlaybookMilestoneDto, PlaybookStepTrialDto } from "@termloop/contract/current";
import { routeHref } from "../state/route.js";
import type { StatusTone } from "../ui/icons.js";
import { isAct, type ActRef } from "./action-details.js";
import { actionRunHref } from "./action-groups.js";
import { actionRunViews } from "./action-model.js";
import type { ChangePath } from "./change-path.js";
import type { ChangeView } from "./change-model.js";
import { changeLabel } from "./flow-changes.js";
import { namedChange } from "./line-changes.js";
import { outcomeOf } from "./run-model.js";
import { cleanLine, cleanText } from "./untrusted.js";
import { agentDecides } from "./workflow-facts.js";

/** One try of a step with a change. The step was not answered by it, unless it
    was the first run. */
export type StepTrial = Readonly<{
  id: string;
  change: string;
  /** Null once the Project no longer lists the change. */
  changeHref: string | null;
  label: string;
  tone: StatusTone;
  running: boolean;
  /** The step's own first run, so what it said counts. */
  first: boolean;
  /** What the agent said, or why it said nothing. */
  said: string;
  atEpochMs: number;
  /** Its agent's run, once there is one to look at. */
  runHref: string | null;
  /** What it made on GitHub. */
  made: readonly Readonly<{ label: string; url: string }>[];
}>;

/** A change a step can be tried with. */
export type TriableChange = Readonly<{ taskId: string; name: string }>;

export function canBeTried(step: Pick<PlaybookMilestoneDto, "deterministicCheck" | "gate">): boolean {
  return agentDecides(step) && step.gate !== "human";
}

export function stepTrials(trials: readonly PlaybookStepTrialDto[] | undefined, changes: readonly ChangeView[], stepId: string, projectId: string, path: Pick<ChangePath, "kind">): readonly StepTrial[] {
  return (trials ?? []).filter((trial) => trial.milestoneId === stepId).map((trial) => {
    const change = changes.find((value) => value.taskId === trial.taskId);
    const running = trial.outcome === "inProgress";
    const { label, tone } = outcomeOf(running ? trial.hasRun ? "running" : "preparing" : trial.outcome);
    return {
      id: trial.id,
      change: change ? named(change, path) : cleanLine(trial.taskTitle, 200) || "Untitled change",
      changeHref: change ? routeHref({ view: "change", projectId, taskId: change.taskId }) : null,
      label, tone, running, first: trial.first === true,
      said: cleanText(trial.evidence, 600),
      atEpochMs: trial.finishedAtEpochMs ?? trial.startedAtEpochMs,
      runHref: trial.hasRun ? routeHref({ view: "run", run: { projectId, kind: "check", id: trial.id } }) : null,
      made: [],
    };
  });
}

/** The same for one action of a step, which really was carried out. */
export function actionTrials(trials: readonly PlaybookActionRunDto[] | undefined, changes: readonly ChangeView[], stepId: string, act: ActRef, projectId: string, path: Pick<ChangePath, "kind">): readonly StepTrial[] {
  return (trials ?? []).filter((trial) => trial.milestoneId === stepId && isAct(act, trial)).flatMap((trial): StepTrial[] => {
    const change = changes.find((value) => value.taskId === trial.taskId);
    return actionRunViews([trial], change?.pullRequest?.url ?? null).map((run) => ({
      id: run.id ?? `${trial.taskId}:${trial.createdAtEpochMs}`,
      change: change ? named(change, path) : "A change that is gone",
      changeHref: change ? routeHref({ view: "change", projectId, taskId: change.taskId }) : null,
      label: run.label, tone: run.tone, running: trial.state === "waiting" || trial.state === "running", first: trial.first === true,
      said: [run.reason, run.message, run.note].filter(Boolean).join("\n"),
      atEpochMs: run.atEpochMs,
      runHref: actionRunHref(projectId, run),
      made: [
        ...run.pullRequest?.url ? [{ label: run.pullRequest.label, url: run.pullRequest.url }] : [],
        ...run.pullRequests.flatMap(({ number, url }) => url ? [{ label: `Pull request: #${number}`, url }] : []),
        ...run.commentUrl ? [{ label: "The comment", url: run.commentUrl }] : [],
      ],
    }));
  });
}

/** The newest pull request first. One whose developer is off is left alone. */
export function triableChanges(changes: readonly ChangeView[], path: Pick<ChangePath, "kind">): readonly TriableChange[] {
  return changes.filter((change) => change.pullRequest && !change.off && !change.closed)
    .sort((left, right) => right.pullRequest!.number - left.pullRequest!.number)
    .map((change) => {
      const [name, number] = [named(change, path), `#${change.pullRequest!.number}`];
      return { taskId: change.taskId, name: name.includes(number) ? name : `${name} (${number})` };
    });
}

function named(change: ChangeView, path: Pick<ChangePath, "kind">): string {
  return namedChange(changeLabel(change, path), change.title);
}
