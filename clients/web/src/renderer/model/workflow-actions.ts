import type { PlaybookDto, PlaybookMilestoneDto, PlaybookStepAnswer } from "@termloop/contract/current";
import { changeStep } from "./workflow-draft.js";

/** What a step does once it is answered, beside its fixer: one comment on the
    pull request for each answer. The rules are the server's
    (`playbook_action.rs`), which checks them again. */

export const COMMENT_MAX_BYTES = 2_048;

const FIELDS = { yes: "onYesActions", no: "onNoActions" } as const;

/** The comment the step posts on an answer, or null for none. */
export function stepComment(step: PlaybookMilestoneDto, answer: PlaybookStepAnswer): string | null {
  const action = step[FIELDS[answer]]?.find((value) => value.kind === "comment");
  return action ? action.text ?? "" : null;
}

/** Null takes the comment away. */
export function writeComment(draft: PlaybookDto, id: string, answer: PlaybookStepAnswer, text: string | null): PlaybookDto {
  return changeStep(draft, id, { [FIELDS[answer]]: text === null ? undefined : [{ kind: "comment", text }] });
}

export function commentProblem(text: string | null): string | null {
  if (text === null) return null;
  if (!text.trim()) return "Write the comment.";
  if (new TextEncoder().encode(text).length > COMMENT_MAX_BYTES) return `The comment is longer than ${COMMENT_MAX_BYTES} bytes.`;
  const rest = text.replace(/\{\{(?:step|answer)\}\}/g, "");
  return rest.includes("{{") ? "The comment can only fill in {{step}} and {{answer}}." : null;
}

/** To the server a step without the field keeps its actions, so taking them
    away must be said. */
export function namingRemovedActions(stored: readonly PlaybookMilestoneDto[], steps: readonly PlaybookMilestoneDto[]): PlaybookMilestoneDto[] {
  return steps.map((step) => {
    const before = stored.find((value) => value.id === step.id);
    const removed = Object.values(FIELDS).filter((field) => before?.[field]?.length && !step[field]);
    return removed.length ? { ...step, ...Object.fromEntries(removed.map((field) => [field, []])) } : step;
  });
}
