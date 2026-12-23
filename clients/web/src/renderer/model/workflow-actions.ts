import type { PlaybookMilestoneDraftDto, PlaybookStepAnswer } from "@termloop/contract/current";

/** The comment the step posts on an answer, or null for none. */
export function stepComment(step: Pick<PlaybookMilestoneDraftDto, "onYesActions" | "onNoActions">, answer: PlaybookStepAnswer): string | null {
  const action = (answer === "yes" ? step.onYesActions : step.onNoActions)?.find((value) => value.kind === "comment");
  return action ? action.text ?? "" : null;
}
