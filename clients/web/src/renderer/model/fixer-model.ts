import type { PlaybookFixerRunDto, PlaybookFixerWaitReason, PlaybookMilestoneDto, PlaybookRunCommandsDto, TeamAgentDto } from "@termloop/contract/current";
import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";
import type { StatusTone } from "../ui/icons.js";
import { cleanLine, cleanText, githubCommitUrl, shortCommit } from "./untrusted.js";
import { DOCKER_WAITS, waitRemedy, type WaitRemedy } from "./wait-remedy.js";

/** The repository a change's pull request is in, as its source reported it. */
export type ChangeRepository = Readonly<{ owner: string; name: string }>;

/** What a step's fixer did, or why it has not started, for one change. */
export type FixerRunView = Readonly<{
  key: string;
  agentName: string;
  /** The step's title when the run started. */
  stepTitle: string;
  attempt: number;
  label: string;
  tone: StatusTone;
  /** What the agent says it changed, or why nothing was pushed. */
  detail: string;
  /** The agent's last words, when it pushed nothing. */
  said: string;
  /** What its commands did, as the server recorded it; empty when unknown. */
  commands: string;
  /** The commit the step was blocked at. */
  headCommit: string | null;
  pushedCommit: string | null;
  pushedCommitUrl: string | null;
  atEpochMs: number;
}>;

export type StepFixerView = Readonly<{
  /** Null when the step names a fixer this dashboard cannot name. */
  agentName: string | null;
  runs: readonly FixerRunView[];
  /** The newest run that pushed a commit. */
  fix: FixerRunView | null;
  waiting: string | null;
  /** What it waits for is the Project's environment. */
  remedy: WaitRemedy | null;
}>;

/** What a list of changes says about a change's fixers, in one chip. */
export type ChangeFixView = Readonly<{ label: string; tone: StatusTone }>;

const OUTCOMES: Record<PlaybookFixerRunDto["outcome"], Readonly<{ label: string; tone: StatusTone }>> = {
  inProgress: { label: "Working on a fix", tone: "evaluating" },
  pushed: { label: "Pushed a commit", tone: "passed" },
  nothingPushed: { label: "Pushed nothing", tone: "blocked" },
};

const WAITS: Record<PlaybookFixerWaitReason, string> = {
  evaluationCapacity: "Every agent place on this server is in use. It starts when one is free.",
  ...DOCKER_WAITS,
  teamAgentMissing: "The agent the step names as its fixer is not on this server. Name another in the Playbook.",
  teamAgentUnavailable: "The fixer's engine cannot run on this server. See Runtimes.",
  fixerCannotWrite: "The agent the step names as its fixer may not write code. Change its permission or name another.",
  runEnvironmentMissing: "Agents cannot write or test code in this Project yet.",
  containerRuntimeUnavailable: "The server cannot run containers now.",
  runImageMissing: "The Project's tools are not on the server.",
  runContainerFailed: "The container it works in could not be started.",
  runDiskLimit: "Its container needs more disk than a job may use. An admin can raise that on the Docker page.",
  runCacheMissing: "The Project's packages are gone from the server. An admin prepares it again in the Project's settings.",
  runNetworkUnavailable: "The server's container engine cannot limit it to the allowed hosts. It needs Docker 28 or newer.",
  runProxyImageMissing: "The proxy image its allowed hosts need is not on the server. An admin must pull it.",
  runProxyFailed: "The proxy for its allowed hosts could not be started.",
  workspaceFailed: "The code of this commit could not be prepared on the server.",
  githubAppMissing: "This server has no GitHub App and no access token for this repository, and a fix is never pushed with the server's own login. An admin adds one on the GitHub page.",
  githubAppNotInstalled: "The server's GitHub App is not installed on this repository. Install it, or add an access token, from the GitHub page.",
  githubAppSuspended: "The server's GitHub App is suspended on this repository. Unsuspend it on GitHub.",
  githubAppContentsRead: "The server's GitHub App may only read this repository. Raise Contents to \"Read and write\" and accept it on the installation; the GitHub page says how.",
  githubTokenRejected: "GitHub does not accept the access token stored for this repository's owner. An admin replaces it on the GitHub page.",
  githubTokenContentsRead: "The stored access token may not push to this repository. Set Contents to \"Read and write\" on GitHub, then check the token again on the GitHub page.",
  githubUnavailable: "GitHub did not answer. The server tries again.",
  pullRequestRefused: "Nothing is pushed to this pull request: it is closed or moved on, or its branch is a tracked, default or protected one.",
};

export function fixerWaitLabel(reason: PlaybookFixerWaitReason | undefined): string {
  if (!reason) return "It starts soon.";
  return WAITS[reason] ?? `It waits: ${cleanLine(reason, 60)}.`;
}

/** What the commands of a run did, in a few words; empty when not recorded. */
export function commandsLabel(commands: PlaybookRunCommandsDto | undefined): string {
  if (!commands) return "";
  if (commands.ran === 0) return "Ran no commands";
  const failed = commands.failed > 0 ? `, ${commands.failed} did not exit with 0` : "";
  const last = commands.lastExitCode === undefined ? "last timed out" : `last exit ${commands.lastExitCode}`;
  return `Ran ${commands.ran} ${commands.ran === 1 ? "command" : "commands"}${failed}, ${last}`;
}

export function fixerRunView(run: PlaybookFixerRunDto, repository: ChangeRepository | null = null): FixerRunView {
  const outcome = OUTCOMES[run.outcome] ?? { label: cleanLine(run.outcome, 40), tone: "notRecorded" as const };
  return {
    key: run.id,
    agentName: cleanLine(run.teamAgentName, 80) || "Unnamed agent",
    stepTitle: cleanLine(run.milestoneTitle, 120) || "Untitled step",
    attempt: run.attempt,
    label: outcome.label,
    tone: outcome.tone,
    detail: cleanLine((run.outcome === "pushed" ? run.summary : run.reason) ?? "", 1_000),
    said: run.outcome === "nothingPushed" ? cleanText(run.summary, 1_000) : "",
    commands: commandsLabel(run.commands),
    headCommit: shortCommit(run.headCommit),
    pushedCommit: shortCommit(run.pushedCommit),
    pushedCommitUrl: githubCommitUrl(repository, run.pushedCommit),
    atEpochMs: run.finishedAtEpochMs ?? run.startedAtEpochMs,
  };
}

/** A Task's fixer runs at every step, the newest first. */
function taskRuns(taskId: string, snapshot: TeamsProjectSnapshot): PlaybookFixerRunDto[] {
  return (snapshot.runtime?.fixerRuns ?? [])
    .filter((run) => run.taskId === taskId)
    .sort((left, right) => right.startedAtEpochMs - left.startedAtEpochMs);
}

/** Waits of a fixer that end by themselves. */
export const WAITS_ALONE: ReadonlySet<string | undefined> = new Set([undefined, "evaluationCapacity", "engineMemory", "engineRestarting", "githubUnavailable"]);

/** Whether a step's no is being fixed, or will be without a person. */
export function fixes(taskId: string, milestoneId: string, { runtime }: TeamsProjectSnapshot): boolean {
  const here = (value: Readonly<{ taskId: string; milestoneId: string }>) => value.taskId === taskId && value.milestoneId === milestoneId;
  const wait = runtime?.fixerWaits?.find(here);
  return Boolean(runtime?.fixerRuns?.some((run) => here(run) && run.outcome === "inProgress") || wait && WAITS_ALONE.has(wait.reason));
}

/** A fixer at work now, else the last fix pushed, at whichever step. */
export function changeFix(taskId: string, snapshot: TeamsProjectSnapshot): ChangeFixView | null {
  const runs = taskRuns(taskId, snapshot);
  const run = runs[0]?.outcome === "inProgress" ? runs[0] : runs.find((value) => value.outcome === "pushed");
  if (!run) return null;
  const { agentName, tone } = fixerRunView(run);
  return { label: run.outcome === "pushed" ? `Fixed by ${agentName}` : `${agentName} working`, tone };
}

/** Fixes pushed at steps the Playbook no longer has: no step shows them. */
export function removedStepFixes(milestones: readonly PlaybookMilestoneDto[], taskId: string, snapshot: TeamsProjectSnapshot, repository: ChangeRepository | null): readonly FixerRunView[] {
  const known = new Set(milestones.map((milestone) => milestone.id));
  return taskRuns(taskId, snapshot)
    .filter((run) => run.outcome === "pushed" && !known.has(run.milestoneId))
    .map((run) => fixerRunView(run, repository));
}

/** Null for a step without a fixer that never had one either. */
export function stepFixer(milestone: PlaybookMilestoneDto, taskId: string, snapshot: TeamsProjectSnapshot, agents: readonly TeamAgentDto[], repository: ChangeRepository | null): StepFixerView | null {
  const here = (value: Readonly<{ taskId: string; milestoneId: string }>) => value.taskId === taskId && value.milestoneId === milestone.id;
  const recorded = taskRuns(taskId, snapshot).filter(here);
  const runs = recorded.map((run) => fixerRunView(run, repository));
  if (!milestone.fixerTeamAgentId && !runs.length) return null;
  const wait = snapshot.runtime?.fixerWaits?.find(here);
  const named = agents.find((agent) => agent.id === milestone.fixerTeamAgentId);
  return {
    agentName: named ? cleanLine(named.name, 80) : null,
    runs,
    fix: runs[recorded.findIndex((run) => run.outcome === "pushed")] ?? null,
    waiting: wait ? fixerWaitLabel(wait.reason) : null,
    remedy: waitRemedy(wait?.reason),
  };
}
