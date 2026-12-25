import type { OutsideToolListResult, OutsideToolUpdateResult, PlaybookStepActionKind, PlaybookStepAnswer } from "@termloop/contract/current";
import type { AgentSetupPort } from "./agent-setup.js";
import type { SetupAgent } from "./server-readiness.js";

/** What the agent, member and runtime pages ask the server for beyond the snapshot. Everyone
    reads the agents and which programs are installed; sign-in states
    need a full-scope connection, and the daemon refuses them for any
    other. Agents are changed through the workflow assistant. */

export type TeamResult<T> = Readonly<{ ok: true; value: T }> | Readonly<{ ok: false; message: string }>;

export type TeamRuntimes = Readonly<{
  agents: readonly SetupAgent[];
  /** False when this device may not read sign-in states. */
  signInKnown: boolean;
}>;

export interface TeamPort {
  runtimes(): Promise<TeamResult<TeamRuntimes>>;
  /** Installs the agent programs and signs them in. */
  agentSetup: AgentSetupPort;
  /** What the server's agent account can do outside TermLoop. The server
      answers from its last look unless `refresh` asks for a new one. */
  outsideTools(refresh: boolean): Promise<TeamResult<OutsideToolListResult>>;
  /** Replaces the tools agent actions and Team agents may use. */
  allowOutsideTools(allowed: readonly string[], expectedRevision: number, /** Absent leaves them as they are. */ allowedServices?: readonly string[]): Promise<TeamResult<OutsideToolUpdateResult>>;
  /** Has a step asked now about one change. */
  checkAgain(projectId: string, taskId: string, milestoneId: string): Promise<TeamResult<null>>;
  /** Has a step's agent look at one change, with nothing following from it. */
  tryStep(projectId: string, taskId: string, milestoneId: string): Promise<TeamResult<null>>;
  /** Carries out one action of a step for one change, for real. */
  tryAction(projectId: string, taskId: string, milestoneId: string, answer: PlaybookStepAnswer, kind: PlaybookStepActionKind): Promise<TeamResult<null>>;
  /** Turns the trial of one of a step's agents off, or has its next run be
      one. Without an action it is the agent that answers. */
  setStepTrial(projectId: string, milestoneId: string, action: Readonly<{ answer: PlaybookStepAnswer; kind: PlaybookStepActionKind }> | null, on: boolean): Promise<TeamResult<null>>;
  /** Has an ended agent action run once more. */
  actAgain(projectId: string, actionRunId: string): Promise<TeamResult<null>>;
}

/** The levels an agent may have. */
export const TEAM_AGENT_PERMISSIONS: readonly Readonly<{ id: string; label: string; description: string }>[] = [
  { id: "read", label: "Read only", description: "Reads the checkout and the pull request. Changes nothing." },
  { id: "run", label: "Run commands", description: "Also builds and tests the change, in a container of its own. Only reads in a Project that is not ready for it." },
  { id: "write", label: "Write code", description: "Changes the pull request after another agent answered no; the server pushes the result with its GitHub App or access token. Never answers a step itself. Needs a prepared Project and an App or token that may write contents." },
];
