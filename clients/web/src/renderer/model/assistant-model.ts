import type { WorkflowAssistantFailure, WorkflowAssistantMessageDto, WorkflowAssistantTurnDto, WorkflowProposalDto } from "@termloop/contract/current";
import { countFailure } from "./change-history.js";
import { actorLabel } from "./change-model.js";
import { cleanLine } from "./untrusted.js";
import { capitalized } from "./workflow-facts.js";

export const EXAMPLE_REQUESTS: readonly string[] = [
  "Ask whether tests cover the change. If not, have an agent write them.",
  "Wait for green CI before the review.",
  "When the review says yes, keep watching the pull request until it is merged.",
  "When the review says no, comment on the pull request.",
];
export const FIRST_WORKFLOW_REQUESTS: readonly string[] = [
  "Propose a first workflow for this repository.",
  "Look after each pull request until it is merged: CI, conflicts and review comments.",
  "Review each pull request, wait for green CI, then follow it until it is merged.",
];
export const NEW_AGENT_REQUEST = "Add an agent that ";
/** Asked for by a button, and answered with a proposal like anything else. */
export const REDO_REQUEST = "The workflow changed since your last proposal. Make the same proposal again for the workflow as it is now.";

/** A turn that still runs keeps the next message back. */
export function turnRuns(turn: WorkflowAssistantTurnDto | undefined): boolean {
  return turn?.state === "waiting" || turn?.state === "working";
}

const FAILURES: Record<Exclude<WorkflowAssistantFailure, "changesNotCounted">, string> = {
  agentUnavailable: "No agent program on the server can answer.",
  agentCouldNotStart: "The agent could not be started on the server.",
  signInMissing: "The agent program did not start in time. It may not be signed in on the server.",
  agentStopped: "The agent stopped before it answered.",
  noAnswer: "The agent ended without an answer.",
  proposalInvalid: "The assistant could not make a proposal the server accepts.",
  timedOut: "The agent took too long and was stopped.",
  serverRestarted: "The server restarted while the assistant was working.",
};

/** What became of the last message, when it got no answer. */
export function turnFailure(turn: WorkflowAssistantTurnDto): string | null {
  if (turn.state === "cancelled") return "Cancelled.";
  if (turn.state !== "failed") return null;
  if (turn.failure === "changesNotCounted") return countFailure(turn.countFailure);
  const detail = cleanLine(turn.detail, 1_000);
  return `${turn.failure ? FAILURES[turn.failure] ?? "The assistant could not answer." : "The assistant could not answer."}${detail ? ` ${detail}` : ""}`;
}

/** Whether the server's agent programs are the thing to look at. */
export function turnNeedsRuntimes(turn: WorkflowAssistantTurnDto): boolean {
  return turn.state === "failed" && (turn.failure === "agentUnavailable" || turn.failure === "agentCouldNotStart" || turn.failure === "signInMissing");
}

/** Whether the server's access to GitHub is. */
export function turnNeedsGitHub(turn: WorkflowAssistantTurnDto): boolean {
  return turn.state === "failed" && turn.countFailure === "accessRefused";
}

export function messageAuthor(message: Pick<WorkflowAssistantMessageDto, "author" | "actor">): string {
  if (message.author === "assistant") return "Assistant";
  return message.actor ? capitalized(actorLabel(message.actor)) : "An admin";
}

/** For one that is no longer open. */
export const proposalState = (state: WorkflowProposalDto["state"]): string => state === "discarded" ? "Discarded" : "Applied";

export function proposalStanding(proposal: WorkflowProposalDto): string {
  if (proposal.state === "discarded") return proposalState("discarded");
  if (proposal.state === "applied") return proposal.appliedBy ? `Applied by ${actorLabel(proposal.appliedBy)}` : proposalState("applied");
  return proposal.movedOn ? "Open, but the workflow changed since" : "Open, drawn on the flow";
}
