import type { PlaybookMilestoneDto } from "@termloop/contract/current";
import { cleanLine } from "./untrusted.js";
import { startsLine } from "./workflow-lines.js";

/** Where one answer of a step leads. `missing` is a step the workflow does
    not have (any more). */
export type ExitTarget =
  | Readonly<{ kind: "step"; index: number }>
  | Readonly<{ kind: "missing" }>
  | Readonly<{ kind: "done" }>
  /** Its line ends; the others are not its business. */
  | Readonly<{ kind: "lineDone" }>
  | Readonly<{ kind: "stopped" }>
  /** A no that only waits: the step is asked again. */
  | Readonly<{ kind: "stay" }>;

type Steps = readonly PlaybookMilestoneDto[];

function namedStep(steps: Steps, id: string | undefined): ExitTarget {
  const index = steps.findIndex((step) => step.id === id);
  return index >= 0 ? { kind: "step", index } : { kind: "missing" };
}

/** `independent`: the workflow's lines start by themselves, so what follows
    the last step of one is its end. */
export function yesTarget(steps: Steps, index: number, independent = false): ExitTarget {
  const exit = steps[index]!.onYes;
  const end: ExitTarget = { kind: independent ? "lineDone" : "done" };
  if (exit?.kind === "done") return end;
  if (exit?.kind === "goTo") return namedStep(steps, exit.milestoneId);
  const next = steps[index + 1];
  return next && !(independent && startsLine(next)) ? { kind: "step", index: index + 1 } : end;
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
    case "lineDone": return "Finished";
    case "stopped": return "Stopped, needs a person";
    case "stay": return "wait, ask again";
  }
}
