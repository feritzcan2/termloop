import type { PlaybookEvaluationRecordDto, ResultFor, TeamAgentDto } from "@termloop/contract/current";
import type { SetupAgent } from "./server-readiness.js";

/** What the Team pages ask the server for beyond the snapshot. Everyone
    reads the agents and which programs are installed; sign-in states, runs
    and the three agent writes need a full-scope connection, and the daemon
    refuses them for any other. */

export type TeamAgentPermission = TeamAgentDto["permission"];

/** An agent as the form holds it. Null model or reasoning is the
    provider's default. */
export type TeamAgentDraft = Pick<TeamAgentDto, "name" | "description" | "instructions" | "provider" | "model" | "reasoning">;

export type TeamResult<T> = Readonly<{ ok: true; value: T }> | Readonly<{ ok: false; message: string; conflict?: boolean }>;

export type TeamRuntimes = Readonly<{
  agents: readonly SetupAgent[];
  /** False when this device may not read sign-in states. */
  signInKnown: boolean;
}>;

export interface TeamPort {
  runtimes(): Promise<TeamResult<TeamRuntimes>>;
  /** The runs the server still keeps for these Projects, newest first. */
  runs(projectIds: readonly string[]): Promise<TeamResult<readonly PlaybookEvaluationRecordDto[]>>;
  /** Adds an agent (`id` null) or replaces one. */
  save(id: string | null, draft: TeamAgentDraft, expectedRevision: number): Promise<TeamResult<ResultFor<"teamAgent.create">>>;
  remove(id: string, expectedRevision: number): Promise<TeamResult<null>>;
}

/** The levels an agent may have. Only reading exists; the others say what
    is planned and cannot be chosen. */
export const TEAM_AGENT_PERMISSIONS: readonly Readonly<{ id: string; label: string; description: string; available: boolean }>[] = [
  { id: "read", label: "Read only", description: "Reads the checkout and the pull request. Changes nothing.", available: true },
  { id: "run", label: "Run commands", description: "Builds and tests the change.", available: false },
  { id: "write", label: "Write code", description: "Commits changes of its own.", available: false },
];

export const TEAM_AGENT_LIMITS = { name: 80, description: 240, instructionsBytes: 8 * 1024 } as const;

/** What keeps a draft from being saved, or null. A light check before
    anything is sent; the daemon validates strictly. */
export function draftProblem(draft: TeamAgentDraft): string | null {
  if (!draft.name.trim()) return "Give the agent a name.";
  if (!draft.description.trim()) return "Say in a sentence what the agent does.";
  if (!draft.instructions.trim()) return "Write what the agent should do.";
  const bytes = new TextEncoder().encode(draft.instructions.trim()).length;
  if (bytes > TEAM_AGENT_LIMITS.instructionsBytes) return `The instructions are ${bytes} bytes long; at most ${TEAM_AGENT_LIMITS.instructionsBytes} fit.`;
  return null;
}

export function draftOf(agent: TeamAgentDto): TeamAgentDraft {
  const { name, description, instructions, provider, model, reasoning } = agent;
  return { name, description, instructions, provider, model, reasoning };
}

export function sameDraft(left: TeamAgentDraft, right: TeamAgentDraft): boolean {
  return left.name === right.name && left.description === right.description && left.instructions === right.instructions
    && left.provider === right.provider && left.model === right.model && left.reasoning === right.reasoning;
}
