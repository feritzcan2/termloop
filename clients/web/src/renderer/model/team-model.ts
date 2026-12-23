import type { PlaybookEvaluationRecordDto, TeamAgentDto } from "@termloop/contract/current";
import { routeHref } from "../state/route.js";
import type { TeamsSnapshot } from "../state/teams-snapshot.js";
import { TEAM_AGENT_PERMISSIONS } from "../state/team.js";
import type { StatusTone } from "../ui/icons.js";
import { commandsLabel, fixerRunView } from "./fixer-model.js";
import { cleanLine, cleanText, pullRequestRef } from "./untrusted.js";

const PROVIDER_LABELS: Record<string, string> = { claude: "Claude", codex: "Codex" };

export function providerLabel(provider: string): string {
  return PROVIDER_LABELS[provider] ?? cleanLine(provider, 60);
}

/** "Claude · opus · high reasoning"; what is not chosen is the default. */
export function engineLabel(agent: Pick<TeamAgentDto, "provider" | "model" | "reasoning">): string {
  return [
    providerLabel(agent.provider),
    agent.model ? cleanLine(agent.model, 80) : "default model",
    ...(agent.reasoning ? [`${cleanLine(agent.reasoning, 20)} reasoning`] : []),
  ].join(" · ");
}

export function permissionLabel(permission: string): string {
  return TEAM_AGENT_PERMISSIONS.find((level) => level.id === permission)?.label ?? cleanLine(permission, 40);
}

const OUTCOMES: Record<PlaybookEvaluationRecordDto["outcome"], Readonly<{ label: string; tone: StatusTone }>> = {
  inProgress: { label: "Running", tone: "evaluating" },
  passed: { label: "Passed", tone: "passed" },
  waiting: { label: "Waiting", tone: "waiting" },
  blocked: { label: "Blocked", tone: "blocked" },
  failed: { label: "Did not finish", tone: "blocked" },
  interrupted: { label: "Interrupted", tone: "notRecorded" },
  rewound: { label: "Sent back", tone: "waiting" },
};

/** Its Project had no run environment turned on. */
const READ_ONLY_RUN = "Only read, ran no commands: no run environment";

/** One decision an agent made (or is making) about a change. */
export type AgentRunView = Readonly<{
  key: string;
  projectId: string;
  projectName: string;
  taskId: string;
  changeTitle: string;
  /** False once the change left the server: there is no page to open. */
  changeExists: boolean;
  stepTitle: string;
  label: string;
  tone: StatusTone;
  evidence: string;
  /** What its commands did; empty when unknown or it could run none. */
  commands: string;
  pullRequest: string | null;
  atEpochMs: number;
}>;

function changeFacts(snapshot: TeamsSnapshot, projectId: string, taskId: string) {
  const project = snapshot.projects.find((value) => value.project.id === projectId);
  const task = project?.tasks.find((value) => value.id === taskId);
  const candidate = project?.pullRequestCandidates.find((value) => value.taskId === taskId);
  return {
    projectName: cleanLine(project?.project.name, 120) || "Unnamed Project",
    title: task ? cleanLine(task.title, 200) : null,
    pullRequest: candidate ? pullRequestRef(candidate.repositoryOwner, candidate.repositoryName, candidate.number) : null,
  };
}

/** The runs the server recorded as this agent's, newest first. */
export function recordedRuns(snapshot: TeamsSnapshot, agentId: string, records: readonly PlaybookEvaluationRecordDto[]): readonly AgentRunView[] {
  return records.filter((record) => record.teamAgentId === agentId).map((record) => {
    const facts = changeFacts(snapshot, record.projectId, record.taskId);
    const outcome = OUTCOMES[record.outcome] ?? { label: cleanLine(record.outcome, 40), tone: "notRecorded" as const };
    return {
      key: record.id,
      projectId: record.projectId,
      projectName: facts.projectName,
      taskId: record.taskId,
      changeTitle: facts.title ?? (cleanLine(record.taskTitle, 200) || "Untitled change"),
      changeExists: facts.title !== null,
      stepTitle: cleanLine(record.milestoneTitle, 120),
      label: outcome.label,
      tone: outcome.tone,
      evidence: cleanText(record.evidence, 600),
      commands: record.readingOnly ? READ_ONLY_RUN : commandsLabel(record.commands),
      pullRequest: facts.pullRequest ?? (record.pullRequestNumber ? `#${record.pullRequestNumber}` : null),
      atEpochMs: record.finishedAtEpochMs ?? record.startedAtEpochMs,
    };
  });
}

/** What an agent that writes code did, newest first. */
export function fixerRuns(snapshot: TeamsSnapshot, agentId: string): readonly AgentRunView[] {
  return snapshot.projects.flatMap(({ project, runtime }) => (runtime?.fixerRuns ?? []).filter((run) => run.teamAgentId === agentId).map((run): AgentRunView => {
    const facts = changeFacts(snapshot, project.id, run.taskId);
    const view = fixerRunView(run);
    return {
      key: view.key,
      projectId: project.id,
      projectName: facts.projectName,
      taskId: run.taskId,
      changeTitle: facts.title ?? "Untitled change",
      changeExists: facts.title !== null,
      stepTitle: cleanLine(run.milestoneTitle, 120),
      label: view.label,
      tone: view.tone,
      evidence: view.pushedCommit ? [view.pushedCommit, view.detail].filter(Boolean).join(": ") : view.detail,
      commands: view.commands,
      pullRequest: facts.pullRequest,
      atEpochMs: view.atEpochMs,
    };
  })).sort((left, right) => right.atEpochMs - left.atEpochMs);
}

/** What a device without access to the recorded runs can still see: the
    latest verdict each change has at a step that names this agent now. */
export function latestVerdicts(snapshot: TeamsSnapshot, agent: TeamAgentDto): readonly AgentRunView[] {
  return agent.attachments.filter((attachment) => attachment.active && attachment.role !== "fixes" && attachment.role !== "acts").flatMap((attachment) => {
    const step = snapshot.projects.find((value) => value.project.id === attachment.projectId)?.runtime?.steps.find((value) => value.milestoneId === attachment.milestoneId);
    return (step?.progress ?? []).filter((progress) => progress.evaluator === "routine").map((progress): AgentRunView => {
      const facts = changeFacts(snapshot, attachment.projectId, progress.taskId);
      const outcome = OUTCOMES[progress.verdict] ?? OUTCOMES.interrupted;
      return {
        key: `${attachment.projectId}:${attachment.milestoneId}:${progress.taskId}`,
        projectId: attachment.projectId,
        projectName: facts.projectName,
        taskId: progress.taskId,
        changeTitle: facts.title ?? "Untitled change",
        changeExists: facts.title !== null,
        stepTitle: cleanLine(attachment.milestoneTitle, 120),
        label: outcome.label,
        tone: outcome.tone,
        evidence: cleanText(progress.evidence, 600),
        commands: progress.readingOnly ? READ_ONLY_RUN : "",
        pullRequest: facts.pullRequest,
        atEpochMs: progress.decidedAtEpochMs,
      };
    });
  }).sort((left, right) => right.atEpochMs - left.atEpochMs);
}

/** Where an agent is changed, or a new one asked for: the assistant of a
    Project that uses it, or of the first one. Null without a Project. */
export function askAboutAgents(snapshot: TeamsSnapshot, agent: TeamAgentDto | null): string | null {
  const projectId = agent?.attachments.find((attachment) => attachment.active)?.projectId ?? snapshot.projects[0]?.project.id;
  return projectId ? routeHref({ view: "workflow", projectId, ask: agent ? { kind: "teamAgent", id: agent.id } : "new-agent" }) : null;
}
