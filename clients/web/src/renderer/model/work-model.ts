import type { AgentWorkFailure, AgentWorkSource, RequestBuildWaitReason } from "@termloop/contract/current";
import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";
import type { ChangeRepository } from "./fixer-model.js";
import { cleanLine } from "./untrusted.js";
import { ENGINE_MEMORY_WAIT } from "./wait-remedy.js";

const SOURCES: Record<AgentWorkSource, string> = { dashboard: "the dashboard", cli: "the command line", workflow: "the workflow", request: "an approved request" };

const WAITS: Record<RequestBuildWaitReason, string> = {
  tooManyOpen: "This Project has too much work waiting already. It is queued once there is room.",
  projectLimit: "Other requests of this Project are being worked on. It starts when one ends.",
  evaluationCapacity: "Every agent place on this server is in use. It starts when one is free.",
  engineMemory: ENGINE_MEMORY_WAIT,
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

/** Waits that end by themselves. Any other needs a person. */
const PASSING: readonly RequestBuildWaitReason[] = ["tooManyOpen", "projectLimit", "evaluationCapacity", "engineMemory", "githubUnavailable"];

export function waitNeedsPerson(reason: RequestBuildWaitReason | undefined): boolean {
  return reason !== undefined && !PASSING.includes(reason);
}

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

export function workSourceLabel(source: AgentWorkSource | undefined): string {
  return (source && SOURCES[source]) ?? (cleanLine(source, 40) || "the server");
}

export function workFailureLabel(failure: AgentWorkFailure): string {
  return FAILURES[failure] ?? `It failed: ${cleanLine(failure, 60)}.`;
}

export function workWaitLabel(reason: RequestBuildWaitReason | undefined): string {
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
