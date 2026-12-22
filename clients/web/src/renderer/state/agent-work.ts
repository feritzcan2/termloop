import type { AgentWorkCancelRefusal, AgentWorkDto, AgentWorkStartRefusal, AgentWorkState } from "@termloop/contract/current";

/** The fields of the "New work" form. */
export type WorkDraft = Readonly<{ projectId: string; baseBranch: string; title: string; instructions: string; teamAgentId: string }>;

export type WorkResult<T> = Readonly<{ ok: true; value: T }> | Readonly<{ ok: false; message: string }>;

/** Everyone reads the list; the daemon refuses the rest for a read-only device. */
export interface AgentWorkPort {
  list(projectId: string): Promise<WorkResult<readonly AgentWorkDto[]>>;
  /** `requestId` names the attempt: sent twice, it still asks only once. */
  start(requestId: string, draft: WorkDraft): Promise<WorkResult<AgentWorkDto>>;
  /** Cancels it, unless it is no longer in the state the person saw. */
  cancel(projectId: string, id: string, expectedState: AgentWorkState): Promise<WorkResult<AgentWorkDto>>;
}

/** The server's bounds, repeated so the form can say them. */
export const WORK_LIMITS = { titleCharacters: 120, instructionsBytes: 8_192 } as const;

/** What keeps the draft from being sent. The daemon validates strictly. */
export function workDraftProblem(draft: WorkDraft): string | null {
  if (!draft.projectId) return "Choose a Project.";
  if (!draft.baseBranch) return "Choose the branch to start from.";
  const title = draft.title.trim();
  if (!title) return "Write a short title.";
  if (/[\u0000-\u001F\u007F]/.test(title)) return "The title must be one line.";
  if (Array.from(title).length > WORK_LIMITS.titleCharacters) return `The title can have at most ${WORK_LIMITS.titleCharacters} characters.`;
  if (!draft.instructions.trim()) return "Say what should be done.";
  if (new TextEncoder().encode(draft.instructions.trim()).length > WORK_LIMITS.instructionsBytes) return `The instructions can be at most ${WORK_LIMITS.instructionsBytes / 1_024} KiB.`;
  return draft.teamAgentId ? null : "Choose the agent.";
}

const START_REFUSALS: Readonly<Record<AgentWorkStartRefusal, string>> = {
  baseBranchNotTracked: "The Project does not track that branch. Choose another one.",
  teamAgentMissing: "That agent is not on the server any more. Choose another one.",
  teamAgentCannotWrite: "That agent may not write code. Choose another one, or change its permission.",
  tooManyOpen: "This Project has too many requests waiting already. Try again when one has ended, or cancel one.",
};

const CANCEL_REFUSALS: Readonly<Record<AgentWorkCancelRefusal, string>> = {
  alreadyOver: "It had ended already.",
  alreadySubmitting: "The agent has submitted its work, and it is being pushed now.",
};

export function startRefusal(reason: AgentWorkStartRefusal | undefined): string {
  return (reason && START_REFUSALS[reason]) || "The server did not accept the request.";
}

export function cancelRefusal(reason: AgentWorkCancelRefusal | undefined): string {
  return (reason && CANCEL_REFUSALS[reason]) || "The server did not cancel it.";
}
