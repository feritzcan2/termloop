import type { PlaybookMilestoneDto, PlaybookStepActionDto, PlaybookStepAnswer } from "@termloop/contract/current";
import { serviceTools, type FlowTool } from "./flow-tools.js";
import { cleanLine } from "./untrusted.js";
import { actionName, stepActions } from "./workflow-actions.js";
import type { ChangeMark, ProposedFlow } from "./workflow-proposal.js";

/** What a step does after an answer, as one line of text under it. Nothing
    goes on from it. */
export type SideAction = Readonly<{
  kind: PlaybookStepActionDto["kind"];
  answer: PlaybookStepAnswer;
  title: string;
  /** What comes of it, and whether the change waits for that. */
  effect: string;
  tools: readonly FlowTool[];
  mark: ChangeMark | null;
}>;

type Told = Pick<SideAction, "title"> & Partial<Pick<SideAction, "effect" | "tools">>;

/** How each kind is told. A new kind needs one entry here; one without an
    entry shows only its name. */
const KINDS: Readonly<Partial<Record<string, (action: PlaybookStepActionDto) => Told>>> = {
  comment: () => ({ title: "comment on the pull request" }),
  agent: (action) => ({ title: actionName(action), tools: serviceTools(action.tools ?? []) }),
  pullRequest: (action) => ({ title: actionName(action), effect: action.waits ? "opens a PR and waits" : "opens a PR" }),
};

function plain(action: PlaybookStepActionDto): Told {
  return { title: cleanLine(action.name, 80) || cleanLine(action.kind, 40) || "Action" };
}

export function sideActions(step: PlaybookMilestoneDto, answer: PlaybookStepAnswer, changed: ProposedFlow["actions"] | null): SideAction[] {
  const side = (action: PlaybookStepActionDto, mark: ChangeMark | null): SideAction => ({
    effect: "", tools: [], ...(KINDS[action.kind] ?? plain)(action), kind: action.kind, answer, mark,
  });
  const known = changed?.filter((value) => value.stepId === step.id && value.answer === answer) ?? [];
  return [
    ...stepActions(step, answer).map((action) => side(action, known.find((value) => value.kind === action.kind)?.mark ?? null)),
    ...known.flatMap((value) => value.removed ? [side(value.removed, "removed")] : []),
  ];
}
