import type { PlaybookEvaluationRecordDto, TeamAgentDto, TeamAgentListResult } from "@termloop/contract/current";
import type { TeamsProjectSnapshot, TeamsSnapshot } from "../../state/teams-snapshot.js";
import type { TeamPort, TeamResult } from "../../state/team.js";
import { fixtureAgents } from "./fixture-setup.js";

type StoredAgent = Omit<TeamAgentDto, "attachments">;

export const FIXTURE_TEAM_AGENTS: readonly StoredAgent[] = [
  {
    id: "pr-reviewer", builtIn: true, name: "PR Reviewer", description: "Reviews a pull request's change before it is merged.",
    instructions: "Review the pull request's change at its current head commit.\n\n- Check that it does what its title and description say.\n- Look for a defect that should block merging.",
    provider: "claude", model: null, reasoning: null, permission: "read",
  },
  {
    id: "environment-verifier", builtIn: true, name: "Environment Verifier", description: "Checks that a merged change works where its branch is deployed.",
    instructions: "Verify the change in the environment the step names. Name the evidence you checked.",
    provider: "claude", model: "opus", reasoning: "high", permission: "read",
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

/** One recorded run for each verdict and each check in progress at a step
    that names an agent. */
export function fixtureRuns(projects: readonly TeamsProjectSnapshot[], agents: readonly StoredAgent[], now: number): PlaybookEvaluationRecordDto[] {
  return projects.flatMap(({ project, playbook, runtime, tasks }) => (playbook?.milestones ?? []).flatMap((milestone) => {
    const agent = agents.find((value) => value.id === milestone.teamAgentId);
    const step = runtime?.steps.find((value) => value.milestoneId === milestone.id);
    if (!agent || !step) return [];
    const record = (taskId: string, startedAtEpochMs: number, rest: Pick<PlaybookEvaluationRecordDto, "outcome" | "evidence" | "finishedAtEpochMs">): PlaybookEvaluationRecordDto => ({
      id: `run-${milestone.id}-${taskId}-${rest.outcome}`, projectId: project.id, taskId, taskTitle: tasks.find((task) => task.id === taskId)?.title ?? "Change",
      milestoneId: milestone.id, milestoneTitle: milestone.title, sourceSessionId: null, sourceName: null, sessionId: `session-${taskId}`,
      agentId: agent.provider, teamAgentId: agent.id, model: agent.model ?? "default", permission: "plan", startedAtEpochMs, ...rest,
    });
    return [
      ...step.progress.map((progress) => record(progress.taskId, progress.decidedAtEpochMs - 4 * 60_000, { outcome: progress.verdict, evidence: progress.evidence, finishedAtEpochMs: progress.decidedAtEpochMs })),
      ...(runtime?.evaluations ?? []).filter((evaluation) => evaluation.routineId === milestone.routineId && evaluation.sessionId).map((evaluation) => record(evaluation.taskId, now - 2 * 60_000, { outcome: "inProgress", evidence: "", finishedAtEpochMs: null })),
    ];
  })).sort((left, right) => right.startedAtEpochMs - left.startedAtEpochMs);
}

/** The Team pages against nothing: edits apply in memory for the admin
    scenario, and a viewer is refused as the server would refuse it. */
export function fixtureTeam(options: Readonly<{ admin: boolean; snapshot: () => TeamsSnapshot | null; publish: (agents: TeamAgentListResult) => void; now: () => number }>): TeamPort {
  let agents: readonly StoredAgent[] = FIXTURE_TEAM_AGENTS;
  let revision = 1;
  let next = 1;
  const settle = <T>(value: TeamResult<T>) => new Promise<TeamResult<T>>((resolve) => setTimeout(() => resolve(value), 200));
  const refused = { ok: false, message: "This device can only view." } as const;
  const projects = () => options.snapshot()?.projects ?? [];
  const list = () => fixtureTeamAgents(projects(), agents, revision);
  const guard = (expectedRevision: number) => !options.admin ? refused
    : expectedRevision !== revision ? { ok: false, conflict: true, message: "Someone changed the agents meanwhile. Nothing was saved." } as const : null;
  return {
    runtimes: () => settle({ ok: true, value: { agents: fixtureAgents(options.admin), signInKnown: options.admin } }),
    runs: () => settle(options.admin ? { ok: true, value: fixtureRuns(projects(), agents, options.now()) } : refused),
    save: (id, draft, expectedRevision) => {
      const problem = guard(expectedRevision);
      if (problem) return settle(problem);
      if (agents.some((agent) => agent.id !== id && agent.name.toLowerCase() === draft.name.trim().toLowerCase())) {
        return settle({ ok: false, message: `Saving the agent failed: name: another agent is already named "${draft.name.trim()}"` });
      }
      const existing = agents.find((agent) => agent.id === id);
      const saved: StoredAgent = { ...draft, id: existing?.id ?? `agent-added-${next++}`, builtIn: existing?.builtIn ?? false };
      agents = existing ? agents.map((agent) => agent === existing ? saved : agent) : [...agents, saved];
      revision += 1;
      const current = list();
      options.publish(current);
      return settle({ ok: true, value: { revision, agent: current.agents.find((agent) => agent.id === saved.id)! } });
    },
    remove: (id, expectedRevision) => {
      const problem = guard(expectedRevision);
      if (problem) return settle(problem);
      if (list().agents.find((agent) => agent.id === id)?.attachments.length) return settle({ ok: false, message: "Deleting the agent failed: a Playbook step still names it." });
      agents = agents.filter((agent) => agent.id !== id);
      revision += 1;
      options.publish(list());
      return settle({ ok: true, value: null });
    },
  };
}
