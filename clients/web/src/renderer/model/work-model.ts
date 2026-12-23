import type { AgentWorkDto, AgentWorkFailure, AgentWorkSource, AgentWorkState, AgentWorkWaitReason } from "@termloop/contract/current";
import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";
import type { StatusTone } from "../ui/icons.js";
import { actorLabel } from "./change-model.js";
import { commandsLabel, type ChangeRepository } from "./fixer-model.js";
import { cleanLine, cleanText, githubPullRequestUrl, shortCommit } from "./untrusted.js";

/** One piece of work somebody asked an agent for. All texts are cleaned. */
export type WorkView = Readonly<{
  id: string;
  projectId: string;
  projectName: string;
  title: string;
  instructions: string;
  /** Who asked, and through what. */
  askedBy: string;
  agentName: string;
  baseBranch: string;
  label: string;
  tone: StatusTone;
  /** Why it waits, what the agent says it did, or why it ended. */
  detail: string;
  commands: string;
  branch: string | null;
  pushedCommit: string | null;
  pullRequest: Readonly<{ label: string; url: string | null }> | null;
  /** The change it became, once the Project imported the pull request. */
  taskId: string | null;
  createdAtEpochMs: number;
  /** The state a cancel would apply to; null when there is nothing to cancel. */
  cancellable: AgentWorkState | null;
}>;

const STATES: Record<AgentWorkState, Readonly<{ label: string; tone: StatusTone }>> = {
  queued: { label: "Queued", tone: "waiting" },
  preparing: { label: "Preparing", tone: "evaluating" },
  working: { label: "Working", tone: "evaluating" },
  pushedAndOpened: { label: "Opened a pull request", tone: "passed" },
  nothingToSubmit: { label: "Submitted nothing", tone: "notRecorded" },
  failed: { label: "Failed", tone: "blocked" },
  cancelled: { label: "Cancelled", tone: "notRecorded" },
};

const SOURCES: Record<AgentWorkSource, string> = { dashboard: "the dashboard", cli: "the command line", workflow: "the workflow" };

const WAITS: Record<AgentWorkWaitReason, string> = {
  projectLimit: "Other requests of this Project are being worked on. It starts when one ends.",
  evaluationCapacity: "Every agent place on this server is in use. It starts when one is free.",
  baseBranchNotTracked: "The Project no longer tracks the branch it starts from.",
  teamAgentMissing: "Its agent is not on this server any more.",
  teamAgentUnavailable: "Its agent's engine cannot run on this server. See Runtimes.",
  teamAgentCannotWrite: "Its agent may no longer write code.",
  githubAppMissing: "This server has no GitHub App and no access token for this repository, and nothing is pushed with the server's own login. An admin adds one on the GitHub page.",
  githubAppNotInstalled: "The server's GitHub App is not installed on this repository. Install it, or add an access token, from the GitHub page.",
  githubAppSuspended: "The server's GitHub App is suspended on this repository. Unsuspend it on GitHub.",
  githubAppContentsRead: "The server's GitHub App may only read this repository. Raise Contents to \"Read and write\" and accept it on the installation.",
  githubAppPullRequestsRead: "The server's GitHub App may not open pull requests here. Raise Pull requests to \"Read and write\" and accept it on the installation.",
  githubTokenRejected: "GitHub does not accept the access token stored for this repository's owner. An admin replaces it on the GitHub page.",
  githubTokenContentsRead: "The stored access token may not push to this repository. Set Contents to \"Read and write\" on GitHub, then check the token again on the GitHub page.",
  githubTokenPullRequestsRead: "The stored access token may not open pull requests here. Set Pull requests to \"Read and write\" on GitHub, then check the token again on the GitHub page.",
  githubUnavailable: "GitHub did not answer. The server tries again.",
  repositoryUnavailable: "The server cannot tell which GitHub repository this Project is.",
  workspaceFailed: "The code of the branch could not be prepared on the server.",
  runEnvironmentMissing: "This Project has no run environment turned on. An admin sets it up in the Project's settings.",
  containerRuntimeUnavailable: "The server cannot run containers now.",
  runImageMissing: "The run environment's image is not on the server.",
  runContainerFailed: "The container it works in could not be started.",
  runDiskLimit: "Its container needs more disk than the run environment allows.",
  runCacheMissing: "The dependency cache is gone from the server's container engine. An admin must warm it again.",
  runNetworkUnavailable: "The server's container engine cannot limit it to the allowed hosts. It needs Docker 28 or newer.",
  runProxyImageMissing: "The proxy image its allowed hosts need is not on the server. An admin must pull it.",
  runProxyFailed: "The proxy for its allowed hosts could not be started.",
};

const FAILURES: Record<AgentWorkFailure, string> = {
  agentCouldNotStart: "The agent could not start.",
  timedOut: "It ran out of time.",
  runDiskLimit: "It was stopped: it used more disk than allowed.",
  settingsChanged: "The agent or the run environment changed while it worked.",
  submissionRefused: "The server refused what it changed.",
  branchRefused: "The server refused to push to the new branch, for example because it exists already.",
  pushRefused: "GitHub refused the push.",
  pushUnknown: "The push was not confirmed. Look for the branch on GitHub before asking again.",
  pullRequestNotOpened: "The branch was pushed, but its pull request could not be opened. You can open it on GitHub.",
  githubUnavailable: "GitHub did not answer.",
  serverRestarted: "The server restarted while it worked.",
};

export function workWaitLabel(reason: AgentWorkWaitReason | undefined): string {
  if (!reason) return "It starts soon.";
  return WAITS[reason] ?? `It waits: ${cleanLine(reason, 60)}.`;
}

/** The repository new work of this Project goes to, when every pull request
    its sources reported is in the same one. */
export function projectRepository(project: TeamsProjectSnapshot): ChangeRepository | null {
  const [first, ...rest] = project.pullRequestCandidates;
  if (!first || rest.some((other) => other.repositoryOwner !== first.repositoryOwner || other.repositoryName !== first.repositoryName)) return null;
  return { owner: first.repositoryOwner, name: first.repositoryName };
}

/** The branches work can start from. */
export function trackedBranches(project: TeamsProjectSnapshot): readonly string[] {
  return [...new Set(project.pullRequestSources.filter((source) => source.enabled).flatMap((source) => source.trackedBranches))];
}

function detailOf(work: AgentWorkDto): string {
  if (work.state === "queued") return workWaitLabel(work.waitReason);
  if (work.finding) return `${work.finding === "unsure" ? "It could not tell what caused the problem." : "This change did not cause the problem."} ${cleanText(work.detail, 1_000)}`.trim();
  if (work.state !== "failed") return cleanText(work.summary ?? work.detail, 1_000);
  const why = work.failure ? FAILURES[work.failure] ?? `It failed: ${cleanLine(work.failure, 60)}.` : "";
  return [why, cleanText(work.detail, 1_000)].filter(Boolean).join(" ");
}

export function workView(work: AgentWorkDto, project: TeamsProjectSnapshot): WorkView {
  const state = STATES[work.state] ?? { label: cleanLine(work.state, 40), tone: "notRecorded" as const };
  const number = work.pullRequestNumber;
  return {
    id: work.id,
    projectId: project.project.id,
    projectName: cleanLine(project.project.name, 120) || "Unnamed Project",
    title: cleanLine(work.title, 120) || "Untitled work",
    instructions: cleanText(work.instructions, 8_192),
    askedBy: work.workflow ? `the workflow, after "${cleanLine(work.workflow.milestoneTitle, 120)}" was answered ${work.workflow.answer} for #${work.workflow.pullRequestNumber}` : `${actorLabel(work.requestedBy)}, through ${SOURCES[work.source] ?? cleanLine(work.source, 40)}`,
    agentName: cleanLine(work.teamAgentName, 80) || "Unnamed agent",
    baseBranch: cleanLine(work.baseBranch, 255),
    label: state.label,
    tone: state.tone,
    detail: detailOf(work),
    commands: commandsLabel(work.commands),
    branch: work.branch ? cleanLine(work.branch, 255) : null,
    pushedCommit: shortCommit(work.pushedCommit),
    pullRequest: number === undefined ? null : { label: `#${number}`, url: githubPullRequestUrl(projectRepository(project), number) },
    taskId: work.taskId !== undefined && project.tasks.some((task) => task.id === work.taskId) ? work.taskId : null,
    createdAtEpochMs: work.createdAtEpochMs,
    cancellable: work.state === "queued" || work.state === "preparing" || work.state === "working" ? work.state : null,
  };
}
