import { cleanLine } from "./untrusted.js";
import type { PlaybookMilestoneDraftDto, PlaybookStepActionDto, PlaybookStepAnswer } from "@termloop/contract/current";

type Acting = Pick<PlaybookMilestoneDraftDto, "onYesActions" | "onNoActions">;

/** The comment the step posts on an answer, or null for none. */
export function stepComment(step: Acting, answer: PlaybookStepAnswer): string | null {
  const action = (answer === "yes" ? step.onYesActions : step.onNoActions)?.find((value) => value.kind === "comment");
  return action ? action.text ?? "" : null;
}

/** What an agent does outside TermLoop on an answer, or null for nothing. */
export function stepAgentAction(step: Acting, answer: PlaybookStepAnswer): PlaybookStepActionDto | null {
  return (answer === "yes" ? step.onYesActions : step.onNoActions)?.find((value) => value.kind === "agent") ?? null;
}

export function actionName(action: Pick<PlaybookStepActionDto, "name">): string {
  return cleanLine(action.name, 80) || "Unnamed action";
}

/** Tells such a line from the others of a card. */
export const ACTS = /^(?:Yes|No): an agent does "/;

/** The line the flow draws as an agent's chip. */
export function actsLine(step: Acting, answer: PlaybookStepAnswer): string | null {
  const action = stepAgentAction(step, answer);
  return action ? `${answer === "yes" ? "Yes" : "No"}: an agent does "${actionName(action)}"` : null;
}
