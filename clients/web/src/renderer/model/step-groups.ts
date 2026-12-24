import type { ChangePath } from "./change-path.js";
import type { ChangeView } from "./change-model.js";
import type { FlowChange } from "./flow-changes.js";
import { changesCounted, countedParts, namedChange, type Counted, type CountedChange, type StepCounts } from "./line-changes.js";
import { OFF_WORDS } from "./off-change.js";
import { capitalized } from "./workflow-facts.js";

/** One change in a group. `state` is what the flow says about it while it
    stands at the step. */
export type GroupedChange = CountedChange & Readonly<{ state: string }>;

/** The changes of a step that came to the same, under the word and the number
    its card shows. `off`: their developers are off, so no card counts them. */
export type StepGroup = Readonly<{ key: Counted | "off"; word: string; changes: readonly GroupedChange[] }>;

/** What waits for a person comes first, what is over last. */
const ORDER: readonly Counted[] = ["no", "needs", "unchecked", "fixing", "checking", "waiting", "passed", "merged"];

export function stepGroups(all: readonly ChangeView[], here: readonly FlowChange[], counts: StepCounts | undefined, stepId: string, path: Pick<ChangePath, "kind">): readonly StepGroup[] {
  const standing = new Map(here.map((change) => [change.taskId, change]));
  const parts = countedParts(counts);
  const groups = ORDER.flatMap((key): StepGroup[] => {
    const part = parts.find((value) => value.key === key);
    return part ? [{ key, word: capitalized(part.word), changes: changesCounted(all, stepId, key, path).map((change) => ({ ...change, state: standing.get(change.taskId)?.text ?? "" })) }] : [];
  });
  const offIds = new Set(all.filter((change) => change.off).map((change) => change.taskId));
  const off = here.filter((change) => offIds.has(change.taskId)).map(({ taskId, label, title, reason, pull }): GroupedChange => ({ taskId, name: namedChange(label, title), reason, pull, state: "" }));
  return off.length ? [...groups, { key: "off", word: OFF_WORDS, changes: off }] : groups;
}
