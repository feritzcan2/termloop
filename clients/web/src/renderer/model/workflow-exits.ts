import type { PlaybookMilestoneDto } from "@termloop/contract/current";
import { cleanLine } from "./untrusted.js";

/** Where one answer of a step leads. `missing` is a step the workflow does
    not have (any more). */
export type ExitTarget =
  | Readonly<{ kind: "step"; index: number }>
  | Readonly<{ kind: "missing" }>
  | Readonly<{ kind: "done" }>
  | Readonly<{ kind: "stopped" }>
  /** A no that only waits: the step is asked again. */
  | Readonly<{ kind: "stay" }>;

type Steps = readonly PlaybookMilestoneDto[];

function namedStep(steps: Steps, id: string | undefined): ExitTarget {
  const index = steps.findIndex((step) => step.id === id);
  return index >= 0 ? { kind: "step", index } : { kind: "missing" };
}

export function yesTarget(steps: Steps, index: number): ExitTarget {
  const exit = steps[index]!.onYes;
  if (exit?.kind === "done") return { kind: "done" };
  if (exit?.kind === "goTo") return namedStep(steps, exit.milestoneId);
  return index + 1 < steps.length ? { kind: "step", index: index + 1 } : { kind: "done" };
}

export function noTarget(steps: Steps, index: number): ExitTarget {
  const exit = steps[index]!.onNo;
  if (exit?.kind === "stop") return { kind: "stopped" };
  if (exit?.kind === "goTo") return namedStep(steps, exit.milestoneId);
  return { kind: "stay" };
}

export function stepName(step: Pick<PlaybookMilestoneDto, "title">): string {
  return cleanLine(step.title, 120) || "Untitled step";
}

/** A step among the others: its name, and its place only where another step
    has the same name. */
export function stepLabel(steps: Steps, index: number): string {
  const name = stepName(steps[index]!);
  return steps.some((step, at) => at !== index && stepName(step) === name) ? `${name} (step ${index + 1})` : name;
}

export function targetLabel(steps: Steps, target: ExitTarget): string {
  switch (target.kind) {
    case "step": return stepLabel(steps, target.index);
    case "missing": return "a step that was removed";
    case "done": return "Done";
    case "stopped": return "Stopped, needs a person";
    case "stay": return "wait, ask again";
  }
}
