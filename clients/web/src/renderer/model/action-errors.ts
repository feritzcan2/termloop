import type { ActionRunView } from "./action-model.js";
import type { ChangeView } from "./change-model.js";
import type { ChangePath } from "./change-path.js";
import { changeLabel } from "./flow-changes.js";
import { actionKey, namedChange, type CountedChange } from "./line-changes.js";

/** Something a step was to do about one change, and could not. */
export type ActionError = Readonly<{ taskId: string; change: string; pull: CountedChange["pull"]; run: ActionRunView }>;

/** The errors the cards behind a step count, the newest first: only the
    latest run of each action for each change. */
export function actionErrors(changes: readonly ChangeView[], stepId: string, path: Pick<ChangePath, "kind">): readonly ActionError[] {
  return changes.filter((change) => !change.off).flatMap((change): ActionError[] => {
    const runs = change.steps.find((step) => step.milestoneId === stepId)?.actions ?? [];
    const latest = new Map([...runs].reverse().map((run) => [actionKey(stepId, run), run]));
    const pr = change.pullRequest;
    return [...latest.values()].filter((run) => run.error).map((run) => ({
      taskId: change.taskId, change: namedChange(changeLabel(change, path), change.title), pull: pr?.url ? { number: pr.number, url: pr.url } : null, run,
    }));
  }).sort((left, right) => right.run.atEpochMs - left.run.atEpochMs);
}
