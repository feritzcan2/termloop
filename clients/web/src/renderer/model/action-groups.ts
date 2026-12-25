import { routeHref } from "../state/route.js";
import { isAct, type ActRef } from "./action-details.js";
import type { ActionRunView } from "./action-model.js";
import type { ChangeView } from "./change-model.js";
import type { ChangePath } from "./change-path.js";
import { changeLabel } from "./flow-changes.js";
import { actionKey, namedChange, type CountedChange } from "./line-changes.js";

/** What a step did, does or could not do about one change. */
export type StepAction = Readonly<{ taskId: string; change: string; pull: CountedChange["pull"]; run: ActionRunView; /** Its agent's run, once there is one to look at. */ runHref: string | null }>;

/** The actions that stand alike, under the word their cards count them by.
    `open`: it goes on, waits or went wrong, so nobody has to unfold it. */
export type ActionGroup = Readonly<{ label: string; open: boolean; actions: readonly StepAction[] }>;

const FIRST: readonly ActionRunView["tone"][] = ["error", "evaluating", "waiting"];

/** One that failed may never have had an agent, and a comment has none. */
export function actionRunHref(projectId: string, run: ActionRunView): string | null {
  return run.id && run.kind !== "comment" && (run.tone === "evaluating" || run.tone === "passed") ? routeHref({ view: "run", run: { projectId, kind: "action", id: run.id } }) : null;
}

/** What the cards behind a step count, the newest first in each group: only
    the latest run of each action for each change. `only`: of this one. */
export function actionGroups(changes: readonly ChangeView[], stepId: string, path: Pick<ChangePath, "kind">, only?: ActRef): readonly ActionGroup[] {
  const rank = ({ tone }: ActionRunView) => { const at = FIRST.indexOf(tone); return at < 0 ? FIRST.length : at; };
  const actions = changes.filter((change) => !change.off).flatMap((change): StepAction[] => {
    const runs = change.steps.find((step) => step.milestoneId === stepId)?.actions.filter((run) => !only || isAct(only, run)) ?? [];
    const latest = new Map([...runs].reverse().map((run) => [actionKey(stepId, run), run]));
    const pr = change.pullRequest;
    return [...latest.values()].map((run) => ({
      taskId: change.taskId, change: namedChange(changeLabel(change, path), change.title), pull: pr?.url ? { number: pr.number, url: pr.url } : null, run,
      runHref: actionRunHref(change.projectId, run),
    }));
  }).sort((left, right) => rank(left.run) - rank(right.run) || right.run.atEpochMs - left.run.atEpochMs);
  const groups = new Map<string, StepAction[]>();
  for (const action of actions) groups.set(action.run.label, [...groups.get(action.run.label) ?? [], action]);
  return [...groups].map(([label, list]) => ({ label: list[0]!.run.error && list.length > 1 ? `${label}s` : label, open: FIRST.includes(list[0]!.run.tone), actions: list }));
}
