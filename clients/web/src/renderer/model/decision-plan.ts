import type { DecisionKind, PositionDecision } from "../state/decision.js";
import type { ChangeView } from "./change-model.js";
import { firstStep, type WorkflowLine } from "./workflow-lines.js";

/** One hand-given decision, spelled out before it is sent: which change,
    where it is, where it goes, and what the server will do. Every string is
    built from cleaned view text. */
export type DecisionPlan = Readonly<{
  kind: DecisionKind;
  /** The button and dialog title, e.g. "Pass 2. Review". */
  title: string;
  changeTitle: string;
  from: string;
  to: string;
  /** What will happen, one sentence per line. */
  effects: readonly string[];
  confirmLabel: string;
  tone: "primary" | "danger";
  fromPassedMilestoneCount: number;
  toPassedMilestoneCount: number;
  playbookRevision: number;
}>;

export type SendBackTarget = Readonly<{ passedMilestoneCount: number; label: string }>;

/** What a person may do by hand with this change right now. Nothing for a
    closed change or one the Playbook does not place. */
export type DecisionChoices = Readonly<{
  pass: boolean;
  recheck: boolean;
  sendBackTargets: readonly SendBackTarget[];
}>;

const NONE: DecisionChoices = { pass: false, recheck: false, sendBackTargets: [] };

function stepLabel(change: ChangeView, passed: number): string {
  const step = change.steps[passed];
  return step ? `${passed + 1}. ${step.title || "Untitled step"}` : "Done";
}

/** The line of the step a decision is about. */
function ownLine(change: ChangeView, passed: number): WorkflowLine | undefined {
  return change.lines.find(({ line }) => passed < line.end)?.line ?? change.lines.at(-1)?.line;
}

export function decisionChoices(change: ChangeView): DecisionChoices {
  const basis = change.decisionBasis;
  if (!basis || change.closed || change.steps.length === 0) return NONE;
  const atStep = basis.passedMilestoneCount < change.steps.length;
  const line = ownLine(change, basis.passedMilestoneCount);
  // Nobody says by hand that a merge happened, and no decision crosses a line.
  if (change.independent && line?.start === change.steps[basis.passedMilestoneCount]?.milestoneId) return NONE;
  const first = change.independent && line ? firstStep(line) : 0;
  return {
    pass: atStep,
    recheck: atStep,
    sendBackTargets: Array.from({ length: basis.passedMilestoneCount - first }, (_, at) => ({
      passedMilestoneCount: first + at,
      label: stepLabel(change, first + at),
    })),
  };
}

/** Spells out a decision, or null when it is not available for this change.
    `sendBackTo` is the number of steps the change keeps as passed. */
export function planDecision(change: ChangeView, kind: DecisionKind, sendBackTo?: number): DecisionPlan | null {
  const basis = change.decisionBasis;
  const choices = decisionChoices(change);
  if (!basis) return null;
  const from = basis.passedMilestoneCount;
  const here = stepLabel(change, from);
  const common = { kind, changeTitle: change.title, fromPassedMilestoneCount: from, playbookRevision: basis.playbookRevision };
  switch (kind) {
    case "pass": {
      if (!choices.pass) return null;
      const ends = change.independent && ownLine(change, from)?.end === from + 1;
      const next = ends ? "Finished" : stepLabel(change, from + 1);
      return {
        ...common,
        title: `Pass ${here}`,
        from: here,
        to: next,
        effects: [
          `Step ${here} is recorded as passed, by you, with your reason.`,
          ends ? "This line is then finished. The others go on by themselves." : from + 1 >= change.steps.length ? "The change is then done with its Playbook." : `The change moves on to ${next}, which is checked as usual.`,
        ],
        confirmLabel: `Pass ${here}`,
        tone: "primary",
        toPassedMilestoneCount: from + 1,
      };
    }
    case "sendBack": {
      const target = choices.sendBackTargets.find((value) => value.passedMilestoneCount === sendBackTo);
      if (!target) return null;
      return {
        ...common,
        title: `Send back to ${target.label}`,
        from: here,
        to: target.label,
        effects: [
          `The change goes back from ${here} to ${target.label}.`,
          `${target.label} and every step after it${change.independent ? " in this line" : ""} lose their answers and are checked again.`,
        ],
        confirmLabel: `Send back to ${target.label}`,
        tone: "danger",
        toPassedMilestoneCount: target.passedMilestoneCount,
      };
    }
    case "recheck":
      if (!choices.recheck) return null;
      return {
        ...common,
        title: `Re-check ${here}`,
        from: here,
        to: here,
        effects: [
          `The change stays at ${here}. Its current answer (waiting or blocked) is cleared and the step is checked again now.`,
          "TermLoop has no hand-given \"blocked\" verdict: only the step's own check can block it. This is the nearest thing, and it is recorded as a move by you with your reason.",
        ],
        confirmLabel: `Re-check ${here}`,
        tone: "primary",
        toPassedMilestoneCount: from,
      };
  }
}

/** The decision as the transport sends it. */
export function decisionFor(change: ChangeView, plan: DecisionPlan, reason: string): PositionDecision {
  return {
    projectId: change.projectId,
    taskId: change.taskId,
    kind: plan.kind,
    fromPassedMilestoneCount: plan.fromPassedMilestoneCount,
    toPassedMilestoneCount: plan.toPassedMilestoneCount,
    expectedPlaybookRevision: plan.playbookRevision,
    reason,
  };
}
