import { cleanLine } from "./untrusted.js";
import type { PlaybookMilestoneDraftDto, PlaybookStepActionDto, PlaybookStepAnswer } from "@termloop/contract/current";

type Acting = Pick<PlaybookMilestoneDraftDto, "onYesActions" | "onNoActions">;

/** Everything a step does on an answer; at most one of each kind. */
export function stepActions(step: Acting, answer: PlaybookStepAnswer): readonly PlaybookStepActionDto[] {
  return (answer === "yes" ? step.onYesActions : step.onNoActions) ?? [];
}

/** The comment the step posts on an answer, or null for none. */
export function stepComment(step: Acting, answer: PlaybookStepAnswer): string | null {
  const action = stepActions(step, answer).find((value) => value.kind === "comment");
  return action ? action.text ?? "" : null;
}

/** What an agent does outside TermLoop on an answer, or null for nothing. */
export function stepAgentAction(step: Acting, answer: PlaybookStepAnswer): PlaybookStepActionDto | null {
  return stepActions(step, answer).find((value) => value.kind === "agent") ?? null;
}

/** The pull request an agent opens on an answer, or null for none. */
export function stepPullRequest(step: Acting, answer: PlaybookStepAnswer): PlaybookStepActionDto | null {
  return stepActions(step, answer).find((value) => value.kind === "pullRequest") ?? null;
}

export function actionName(action: Pick<PlaybookStepActionDto, "name">): string {
  return cleanLine(action.name, 80) || "Unnamed action";
}

/** What the agent that fixes after a no is there for. */
export function fixerTitle(step: Pick<PlaybookMilestoneDraftDto, "fixerJob">): string {
  return cleanLine(step.fixerJob?.name, 80) || "Fix it";
}
