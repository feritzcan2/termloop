import type { PlaybookMilestoneDto, PlaybookStepActionDto } from "@termloop/contract/current";
import { stepName } from "./workflow-exits.js";
import { workflowLines } from "./workflow-lines.js";

/** The step whose conversation an agent action goes on with, in the same
    words wherever it is told. */
export type ContinuedStep = Readonly<{ id: string; text: string }>;

/** Null where the agent starts fresh. It names the step, for the agent stands
    there already, and the step's line where another step has the same name. */
export function continuedStep({ continuesStep: id }: Pick<PlaybookStepActionDto, "continuesStep">, steps: readonly PlaybookMilestoneDto[], tracked: readonly string[] = []): ContinuedStep | null {
  const index = steps.findIndex((step) => step.id === id);
  if (index < 0) return null;
  const name = stepName(steps[index]!);
  const twice = steps.some((step, at) => at !== index && stepName(step) === name);
  const line = twice ? workflowLines(steps, { kind: null, tracked }).find(({ first, end }) => first <= index && index < end) : undefined;
  return { id: steps[index]!.id, text: `continues from "${name}"${line ? ` (${line.name})` : ""}` };
}
