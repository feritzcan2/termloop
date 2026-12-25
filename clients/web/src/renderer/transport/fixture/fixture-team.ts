import type { OutsideToolListResult, TeamAgentDto, TeamAgentListResult } from "@termloop/contract/current";
import type { TeamsProjectSnapshot } from "../../state/teams-snapshot.js";
import type { TeamPort, TeamResult } from "../../state/team.js";
import { fixtureAgentSetup, type FixtureAgentSetup } from "./fixture-agent-setup.js";

export type StoredAgent = Omit<TeamAgentDto, "attachments">;

export const FIXTURE_TEAM_AGENTS: readonly StoredAgent[] = [
  {
    id: "pr-reviewer", builtIn: true, name: "PR Reviewer", description: "Reviews a pull request's change before it is merged.",
    instructions: "Review the pull request's change at its current head commit.\n\n- Check that it does what its title and description say.\n- Look for a defect that should block merging.",
    provider: "claude", model: null, reasoning: null, permission: "run",
  },
  {
    id: "environment-verifier", builtIn: true, name: "Environment Verifier", description: "Checks that a merged change works where its branch is deployed.",
    instructions: "Verify the change in the environment the step names. Name the evidence you checked.",
    provider: "claude", model: "opus", reasoning: "high", permission: "read", outsideTools: ["mcp__claude_ai_Logs__query_logs"],
  },
  {
    id: "agent-release-notes", builtIn: false, name: "Release Notes Checker", description: "Checks that a user-visible change has a release note.",
    instructions: "Look for a release note under docs/releases that describes this change.",
    provider: "codex", model: null, reasoning: null, permission: "read",
  },
  {
    id: "agent-code-fixer", builtIn: false, name: "Code Fixer", description: "Fixes what a step's deciding agent blocked.",
    instructions: "Fix only what the finding names, and keep the change as small as it can be.",
    provider: "claude", model: null, reasoning: null, permission: "write",
  },
];

/** The agents as the server lists them: with the steps that name each. */
export function fixtureTeamAgents(projects: readonly TeamsProjectSnapshot[], agents: readonly StoredAgent[] = FIXTURE_TEAM_AGENTS, revision = 1): TeamAgentListResult {
  return {
    revision,
    agents: agents.map((agent) => ({
      ...agent,
      attachments: projects.flatMap(({ project, playbook }) => (playbook?.milestones ?? []).filter((milestone) => milestone.teamAgentId === agent.id || milestone.fixerTeamAgentId === agent.id).map((milestone) => ({
        projectId: project.id, projectName: project.name, milestoneId: milestone.id, milestoneTitle: milestone.title,
        pipelineName: playbook!.activePipelineName, active: true, role: milestone.teamAgentId === agent.id ? "decides" as const : "fixes" as const,
      }))),
    })),
  };
}

const chat = (tool: string) => `mcp__claude_ai_Chat__${tool}`;
export const FIXTURE_SEND = chat("send_message");
export const FIXTURE_FIND = chat("find_person");
export const FIXTURE_LOGS = "mcp__claude_ai_Logs__query_logs";

/** An invented account: services to use, and two that are not ready. */
export const FIXTURE_OUTSIDE_TOOLS: OutsideToolListResult = {
  revision: 2, allowed: [FIXTURE_FIND, FIXTURE_SEND, FIXTURE_LOGS], allowedServices: ["New Relic"], accountName: "Agents account", checkedAtEpochMs: Date.UTC(2026, 11, 22, 11, 40),
  services: [
    { name: "claude.ai Chat", status: "connected", tools: ["add_reaction", "create_channel", "find_person", "read_channel", "search_messages", "send_message"].map(chat) },
    { name: "claude.ai Logs", status: "connected", tools: ["mcp__claude_ai_Logs__list_services", FIXTURE_LOGS] },
    { name: "claude.ai Tickets", status: "connected", tools: ["mcp__claude_ai_Tickets__add_comment", "mcp__claude_ai_Tickets__read_ticket", "mcp__claude_ai_Tickets__set_status"] },
    { name: "claude.ai Calendar", status: "needsSignIn", tools: [] },
    { name: "claude.ai Drawings", status: "failed", tools: [] },
  ],
  skills: [
    { name: "release-notes", description: "Writes release notes from merged pull requests." },
    { name: "incident-report", description: "Turns a timeline into an incident report with causes and follow-ups." },
  ],
};

/** The agent and server pages against nothing; a viewer is refused as the server would
    refuse it. */
export function fixtureTeam(options: Readonly<{ admin: boolean; now: () => number; agentSetup?: FixtureAgentSetup; actAgain?: (projectId: string, runId: string) => void; checkAgain?: (projectId: string, taskId: string, milestoneId: string) => void; tryStep?: (projectId: string, taskId: string, milestoneId: string) => void; tryAction?: (...at: Parameters<TeamPort["tryAction"]>) => void; setStepTrial?: (...at: Parameters<TeamPort["setStepTrial"]>) => void }>): TeamPort {
  let tools = FIXTURE_OUTSIDE_TOOLS;
  const agentSetup = options.agentSetup ?? fixtureAgentSetup(options);
  const refused = { ok: false, message: "This device can only view." } as const;
  const settle = <T>(value: TeamResult<T>) => new Promise<TeamResult<T>>((resolve) => setTimeout(() => resolve(value), 200));
  return {
    runtimes: () => settle({ ok: true, value: { agents: agentSetup.agents(), signInKnown: options.admin } }),
    agentSetup: agentSetup.port,
    outsideTools: (refresh) => {
      if (refresh) tools = { ...tools, checkedAtEpochMs: options.now() };
      return settle(options.admin ? { ok: true, value: tools } : refused);
    },
    allowOutsideTools: (allowed, _revision, allowedServices) => {
      if (!options.admin) return settle(refused);
      tools = { ...tools, allowed: [...allowed].sort(), ...(allowedServices ? { allowedServices: [...allowedServices] } : {}), revision: tools.revision + 1 };
      return settle({ ok: true, value: { allowed: tools.allowed, revision: tools.revision } });
    },
    checkAgain: (projectId, taskId, milestoneId) => {
      if (options.admin) options.checkAgain?.(projectId, taskId, milestoneId);
      return settle(options.admin ? { ok: true, value: null } : refused);
    },
    tryStep: (projectId, taskId, milestoneId) => {
      if (options.admin) options.tryStep?.(projectId, taskId, milestoneId);
      return settle(options.admin ? { ok: true, value: null } : refused);
    },
    tryAction: (...at) => {
      if (options.admin) options.tryAction?.(...at);
      return settle(options.admin ? { ok: true, value: null } : refused);
    },
    setStepTrial: (...at) => {
      if (options.admin) options.setStepTrial?.(...at);
      return settle(options.admin ? { ok: true, value: null } : refused);
    },
    actAgain: (projectId, runId) => {
      if (options.admin) options.actAgain?.(projectId, runId);
      return settle(options.admin ? { ok: true, value: null } : refused);
    },
  };
}
