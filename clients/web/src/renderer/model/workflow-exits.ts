import type { PlaybookExitProblemDto, PlaybookMilestoneDto, PlaybookStepAnswer } from "@termloop/contract/current";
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

/** "2 · PR review", as steps are named everywhere on this screen. */
export function stepLabel(steps: Steps, index: number): string {
  return `${index + 1} · ${stepName(steps[index]!)}`;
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

/** Why these steps cannot be walked, by the daemon's own rules: what every
    exit names first, then steps nothing leads to, then steps that never reach
    Done. The daemon reports the first of these; here every step at fault is
    listed, so each can be marked. */
export function exitProblems(steps: Steps): PlaybookExitProblemDto[] {
  const exits = steps.flatMap((step) => [step.onYes?.kind ?? "next", step.onNo?.kind ?? "stay"]);
  if (exits.every((kind) => kind === "next" || kind === "stay")) return [];
  const problems: PlaybookExitProblemDto[] = [];
  const done = steps.length;
  const leadsTo = steps.map((step, index) => {
    const targets: number[] = [];
    const follow = (target: ExitTarget, answer: PlaybookStepAnswer) => {
      if (target.kind === "missing") problems.push({ problem: "unknownStep", milestoneId: step.id, answer });
      else if (target.kind === "done") targets.push(done);
      else if (target.kind === "step") {
        if (target.index === index) problems.push({ problem: "sameStep", milestoneId: step.id, answer });
        else targets.push(target.index);
      }
    };
    follow(yesTarget(steps, index), "yes");
    follow(noTarget(steps, index), "no");
    // A send-back rule is one more way to an earlier step.
    const back = steps.findIndex((other) => other.id === step.rewind?.toMilestoneId);
    if (back >= 0) targets.push(back);
    return targets;
  });
  if (problems.length) return problems;

  const reached = new Set<number>();
  const open = [0];
  for (let index = open.pop(); index !== undefined; index = open.pop()) {
    if (reached.has(index)) continue;
    reached.add(index);
    open.push(...leadsTo[index] ?? []);
  }
  const unreachable = steps.filter((_, index) => !reached.has(index));
  if (unreachable.length) return unreachable.map((step) => ({ problem: "unreachable", milestoneId: step.id }));

  const finishes = new Set([done]);
  for (let before = -1; before !== finishes.size;) {
    before = finishes.size;
    leadsTo.forEach((targets, index) => { if (targets.some((target) => finishes.has(target))) finishes.add(index); });
  }
  return steps.filter((_, index) => !finishes.has(index)).map((step) => ({ problem: "neverDone", milestoneId: step.id }));
}

export function exitProblemLabel(problem: PlaybookExitProblemDto): string {
  const answer = problem.answer === "no" ? "\"If no\"" : "\"If yes\"";
  switch (problem.problem) {
    case "unknownStep": return `${answer} leads to a step that is not in this workflow. Choose another.`;
    case "sameStep": return `${answer} leads back to this same step. Choose another.`;
    case "unreachable": return "No answer of another step leads here, so no change would reach this step.";
    case "neverDone": return "No path from this step reaches Done.";
  }
}
