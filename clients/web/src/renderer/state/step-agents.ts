import type { PlaybookDto, PlaybookMilestoneDraftDto, PlaybookMilestoneDto, PlaybookUpdateParams, TeamAgentDto } from "@termloop/contract/current";
import { fixerWaitLabel } from "../model/fixer-model.js";
import { cleanLine } from "../model/untrusted.js";
import type { GitHubAppStatus } from "./github-app.js";
import type { RunEnvironmentStatus } from "./run-environment.js";

/** Who decides one step and who fixes what was blocked there. Null is the
    Project's default agent, and no fixer. */
export type StepAgents = Readonly<{ decides: string | null; fixes: string | null }>;

/** By step id. A step that is not named keeps its agents. */
export type StepAgentChoices = Readonly<Record<string, StepAgents>>;

export type StepAgentsResult =
  | Readonly<{ ok: true; playbook: PlaybookDto }>
  /** `conflict`: the Playbook is no longer the one the choices were made on. */
  | Readonly<{ ok: false; message: string; conflict?: boolean }>;

export const PLAYBOOK_CHANGED: StepAgentsResult = {
  ok: false, conflict: true, message: "The Playbook changed on the server meanwhile. Nothing was saved. Look at the current steps, then choose again and save.",
};

/** A deterministic check decides its step without any agent. */
export function agentDecides(milestone: PlaybookMilestoneDto): boolean {
  return milestone.deterministicCheck === null;
}

export function stepAgents(milestone: PlaybookMilestoneDto): StepAgents {
  return { decides: milestone.teamAgentId ?? null, fixes: milestone.fixerTeamAgentId ?? null };
}

export function stepAgentChoices(playbook: PlaybookDto): StepAgentChoices {
  return Object.fromEntries(playbook.milestones.filter(agentDecides).map((milestone) => [milestone.id, stepAgents(milestone)]));
}

export function sameChoices(left: StepAgentChoices, right: StepAgentChoices): boolean {
  const ids = Object.keys(left);
  return ids.length === Object.keys(right).length
    && ids.every((id) => left[id]!.decides === right[id]?.decides && left[id]!.fixes === right[id]?.fixes);
}

/** `milestone` with one field naming `agentId`; untouched when it already does. */
function naming(milestone: PlaybookMilestoneDto, field: "teamAgentId" | "fixerTeamAgentId", agentId: string | null): PlaybookMilestoneDto {
  if ((milestone[field] ?? null) === agentId) return milestone;
  const { [field]: _replaced, ...rest } = milestone;
  return agentId === null ? rest : { ...rest, [field]: agentId };
}

/** The Playbook with the chosen agents and nothing else changed. */
export function withStepAgents(playbook: PlaybookDto, choices: StepAgentChoices): PlaybookDto {
  return {
    ...playbook,
    milestones: playbook.milestones.map((milestone) => {
      const chosen = agentDecides(milestone) ? choices[milestone.id] : undefined;
      return chosen ? naming(naming(milestone, "teamAgentId", chosen.decides), "fixerTeamAgentId", chosen.fixes) : milestone;
    }),
  };
}

/** `playbook.update` takes everything the server sent except what it keeps
    itself. Only those fields are dropped, so a field this dashboard does not
    know goes back too, or is refused; it is never lost silently. */
export function playbookUpdateParams(playbook: PlaybookDto, stateRevision: number): PlaybookUpdateParams {
  const { revision, updatedAtEpochMs: _updatedAt, milestones, savedPipelines, ...rest } = playbook;
  return {
    ...rest,
    milestones: milestones.map(milestoneDraft),
    savedPipelines: savedPipelines.map((pipeline) => ({ ...pipeline, milestones: pipeline.milestones.map(milestoneDraft) })),
    expectedPlaybookRevision: revision,
    expectedRevision: stateRevision,
  };
}

function milestoneDraft(milestone: PlaybookMilestoneDto): PlaybookMilestoneDraftDto {
  const { routineId: _routineId, ...draft } = milestone;
  return draft;
}

/** What keeps the choices from being saved, by step id. An agent that is not
    listed is left for the server to judge: this list may be older. */
export function stepAgentProblems(playbook: PlaybookDto, choices: StepAgentChoices, agents: readonly TeamAgentDto[]): Readonly<Record<string, string>> {
  return Object.fromEntries(playbook.milestones.flatMap((milestone) => {
    const chosen = choices[milestone.id];
    const problem = chosen ? choiceProblem(chosen, agents) : null;
    return problem ? [[milestone.id, problem]] : [];
  }));
}

function choiceProblem(chosen: StepAgents, agents: readonly TeamAgentDto[]): string | null {
  if (chosen.fixes !== null && chosen.fixes === chosen.decides) return "the same agent cannot decide the step and fix it.";
  const decides = agents.find((agent) => agent.id === chosen.decides);
  if (decides?.permission === "write") return `${cleanLine(decides.name, 80)} may write code, so it cannot decide a step. Choose it as the fixer instead.`;
  const fixes = agents.find((agent) => agent.id === chosen.fixes);
  return fixes && fixes.permission !== "write" ? `${cleanLine(fixes.name, 80)} may not write code, so it cannot be the fixer.` : null;
}

/** The first of them, naming its step, or null. */
export function stepAgentsProblem(playbook: PlaybookDto, choices: StepAgentChoices, agents: readonly TeamAgentDto[]): string | null {
  const problems = stepAgentProblems(playbook, choices, agents);
  const milestone = playbook.milestones.find((value) => problems[value.id]);
  return milestone ? `${cleanLine(milestone.title, 120) || "Untitled step"}: ${problems[milestone.id]}` : null;
}

/** What the dashboard already reads about the server; null while unknown. */
export type StepAgentsReadiness = Readonly<{ environment: RunEnvironmentStatus | null; github: GitHubAppStatus | null }>;

/** Why an agent that runs commands would wait here, as far as known. */
export function environmentWaits(environment: RunEnvironmentStatus | null): readonly string[] {
  if (!environment) return [];
  if (!environment.configuration.enabled) return [fixerWaitLabel("runEnvironmentMissing")];
  return environment.runtime.state === "available" ? [] : [fixerWaitLabel("containerRuntimeUnavailable")];
}

/** Why the server's GitHub App could not push a fix here, as far as known. */
export function githubWaits(projectId: string, github: GitHubAppStatus | null): readonly string[] {
  if (!github) return [];
  if (github.state === "unusable") return ["The server cannot use its stored GitHub App, so it pushes nothing."];
  if (github.state === "notConfigured") return [fixerWaitLabel("githubAppMissing")];
  const project = github.projects.find((value) => value.projectId === projectId);
  if (project?.installation === "notInstalled") return [fixerWaitLabel("githubAppNotInstalled")];
  if (project?.installation === "suspended") return [fixerWaitLabel("githubAppSuspended")];
  return project?.contentsPermission === "readOnly" ? [fixerWaitLabel("githubAppContentsRead")] : [];
}
