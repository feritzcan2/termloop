import type { SideAction } from "./flow-actions.js";
import type { CardView, ExitWords, LineRow } from "./line-view.js";

/** A line as a tree. What stands in one branch starts together; what stands
    behind something waits for it. */
export type TreeBranch = Readonly<{
  /** The answer that leads here; empty for what simply comes next. */
  word: "yes" | "no" | "";
  /** Whose answer it follows; null for what the start of the line sets off. */
  stepId: string | null;
  answer: ExitWords["answer"];
  /** No answer of the step before leads here, only one from elsewhere. */
  gap: boolean;
  leads: readonly TreeNode[];
}>;

export type TreeNode = Readonly<{ key: string; branches: readonly TreeBranch[] }> & (
  | Readonly<{ kind: "step"; card: CardView; /** Nothing is set up to follow its no. */ nothing: boolean }>
  | Readonly<{ kind: "action"; stepId: string; action: SideAction }>
  | Readonly<{ kind: "fixer"; stepId: string; exit: ExitWords }>
  | Readonly<{ kind: "exit"; exit: ExitWords }>
  /** The line has no steps yet. */
  | Readonly<{ kind: "empty" }>
);

type Asked = NonNullable<LineRow["event"]>;

/** What follows the start of a line, its steps nested in one another. */
export function lineTree({ event, cards }: LineRow): readonly TreeBranch[] {
  const stepAt = (index: number): TreeNode | null => {
    const card = cards[index];
    if (!card) return null;
    const branches = after(card, index + 1);
    return { key: card.step.id, kind: "step", card, branches, nothing: card.mark !== "removed" && !branches.some((branch) => branch.word === "no") };
  };

  /** The branches of a step whose next one in the line is at `index`. */
  const after = (asked: Asked, index: number, starts = false): TreeBranch[] => {
    const stepId = asked.step.id;
    const next = stepAt(index);
    const onYes = asked.goesOn || asked.mark === "removed";
    const onNo = !onYes && next !== null && asked.exits.some((exit) => exit.answer === "no" && exit.to?.id === next.key);
    const branch = (answer: TreeBranch["answer"], leads: readonly TreeNode[], word: TreeBranch["word"] = answer, gap = false): TreeBranch[] => leads.length ? [{ word, stepId: starts && answer === "yes" ? null : stepId, answer, gap, leads }] : [];
    const acts = (answer: TreeBranch["answer"]) => asked.actions.filter((action) => action.answer === answer).map((action) => ({ key: `${stepId}:${answer}:${action.kind}`, kind: "action" as const, stepId, action, branches: [] as readonly TreeBranch[] }));
    const ends = (answer: TreeBranch["answer"]) => asked.exits.filter((exit) => exit.answer === answer && !exit.fixer && !(onNo && answer === "no" && !exit.fresh)).map((exit): TreeNode => ({ key: `${stepId}:${answer}:exit`, kind: "exit", exit, branches: [] }));

    const yesActs = acts("yes");
    // The next step is asked only once this pull request landed.
    const held = onYes && next ? yesActs.find(({ action }) => action.waits && action.mark !== "removed") : undefined;
    const goingOn: TreeNode[] = held ? [{ ...held, branches: branch("yes", [next!], "") }] : onYes && next ? [next] : starts && !cards.length && !yesActs.length ? [{ key: "empty", kind: "empty", branches: [] }] : [];
    const yes = [...goingOn, ...yesActs.filter((act) => act !== held), ...ends("yes")];

    // A no counts only once its fixer has no turn left.
    const no = [...onNo ? [next!] : [], ...acts("no"), ...ends("no")];
    const fixing = asked.exits.find((exit) => exit.fixer);
    return [
      ...branch("yes", yes, starts || asked.mark === "removed" ? "" : "yes"),
      ...branch("no", fixing ? [{ key: `${stepId}:fixer`, kind: "fixer", stepId, exit: fixing, branches: branch("no", no) }] : no),
      ...next && !onYes && !onNo ? branch("yes", [next], "", true) : [],
    ];
  };

  if (event) return after(event, 0, true);
  return [{ word: "", stepId: null, answer: "yes", gap: false, leads: [stepAt(0) ?? { key: "empty", kind: "empty", branches: [] }] }];
}
