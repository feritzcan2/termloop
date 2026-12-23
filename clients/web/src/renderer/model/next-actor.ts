import type { ChangeView } from "./change-model.js";

/** Who a change waits for now, in a few words for a list. Null once nobody
    acts on it any more. */
export type NextActor = Readonly<{ kind: "person" | "agent" | "branch" | "server"; label: string }>;

export function nextActor(change: ChangeView): NextActor | null {
  if (change.closed || change.off) return null;
  if (change.attention) return { kind: "person", label: change.attention.label };
  if (change.position.kind === "done") return null;
  const step = change.steps.find((value) => value.isCurrent);
  if (!step) return null;
  if (step.kind === "human") return { kind: "person", label: step.approver ?? "Any person" };
  if (step.kind === "branch") return { kind: "branch", label: "Waits for a merge" };
  if (step.kind === "deterministic") return { kind: "server", label: "TermLoop checks" };
  return { kind: "agent", label: change.verdict === "evaluating" ? "Agent at work" : "Agent" };
}
