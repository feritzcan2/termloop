import type { PlaybookChangePath, PlaybookMilestoneDto } from "@termloop/contract/current";
import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";
import { awaitedBranch } from "./change-model.js";
import { cleanLine, githubPullRequestUrl, httpsUrl } from "./untrusted.js";
import { trackedBranches } from "./work-model.js";

/** An open pull request from one tracked branch to another. */
export type ReleasePullRequest = Readonly<{
  number: number; title: string; url: string | null; branch: string; draft: boolean; taskIds: readonly string[];
  /** False while some changes could not be asked about. */
  complete: boolean;
}>;

/** A pull request that could be several changes, so it was joined to none. */
export type UnmatchedPullRequest = Readonly<{ number: number; url: string | null; taskIds: readonly string[]; /** The change it is followed as itself. */ ownTaskId: string | null }>;

/** Everything the server reports about how changes get from one tracked
    branch to the next. */
export type ChangePath = Readonly<{
  /** Null while nobody has chosen it. */
  kind: PlaybookChangePath | null;
  tracked: readonly string[];
  releases: readonly ReleasePullRequest[];
  unmatched: readonly UnmatchedPullRequest[];
}>;

export function changePathOf(project: TeamsProjectSnapshot): ChangePath {
  const candidates = project.pullRequestCandidates;
  return {
    kind: project.playbook?.changePath ?? null,
    tracked: trackedBranches(project).map((branch) => cleanLine(branch, 300)),
    releases: project.pullRequestSources.flatMap((source) => source.releasePullRequests ?? []).map((release) => ({
      number: release.number, title: cleanLine(release.title, 300), url: httpsUrl(release.url), branch: cleanLine(release.toBranch, 300),
      draft: release.draft, taskIds: release.taskIds, complete: release.complete,
    })),
    unmatched: project.pullRequestSources.flatMap((source) => {
      const here = candidates.filter((candidate) => candidate.sourceId === source.id);
      const repository = here[0] ? { owner: here[0].repositoryOwner, name: here[0].repositoryName } : null;
      return (source.unmatchedPullRequests ?? []).map(({ number, taskIds }) => ({
        number, taskIds, url: githubPullRequestUrl(repository, number), ownTaskId: here.find((candidate) => candidate.number === number)?.taskId ?? null,
      }));
    }),
  };
}

/** The branch a step waits for a change to reach in a pull request of its
    own after the first. */
export function laterBranch(step: Pick<PlaybookMilestoneDto, "deterministicCheck">, path: Pick<ChangePath, "kind" | "tracked">): string | null {
  const branch = path.kind === "pullRequestPerChange" && step.deterministicCheck?.kind === "changeReachedBranch" ? awaitedBranch(step) : null;
  return branch !== null && path.tracked.indexOf(branch) > 0 ? branch : null;
}

/** "Second pull request", by the branch it leads to. */
export function laterName(branch: string, tracked: readonly string[]): string {
  return `${{ 1: "Second", 2: "Third" }[tracked.indexOf(branch)] ?? "Later"} pull request`;
}

function listed(names: readonly string[]): string {
  return names.length < 2 ? names.join("") : `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;
}

/** The branches a change has to reach after the first; `branches` are the
    ones the workflow waits for, in its order. */
function laterBranches({ tracked }: ChangePath, branches: readonly string[]): string {
  return listed(branches.filter((branch) => branch !== (tracked[0] ?? branches[0]))) || listed(tracked.slice(1));
}

/** How changes reach the next branch, in one sentence. */
export function pathSentence(path: ChangePath, branches: readonly string[]): string {
  const { kind, tracked } = path;
  if (!tracked.length) return "This Project follows no pull requests yet, so nothing starts here.";
  if (kind === "singleBranch") return `Every change reaches ${tracked[0]} in its own pull request. No other branch follows.`;
  if (tracked.length < 2) return kind === null ? `This Project follows one branch, ${tracked[0]}.` : `Changes go on to a next branch, but this Project follows only ${tracked[0]}. An admin adds the next one in its settings.`;
  const later = laterBranches(path, branches);
  if (kind === null) return `How changes reach ${later} is not chosen yet.`;
  return kind === "pullRequestPerChange"
    ? `Every change goes to ${later} in a second pull request of its own. TermLoop matches the two by commits, code or ticket.`
    : `Changes reach ${later} together, in a release pull request.`;
}

/** What to ask the assistant while no path is chosen; null when there is
    nothing to choose. */
export function pathRequest(path: ChangePath, branches: readonly string[]): Readonly<{ label: string; text: string }> | null {
  if (path.kind !== null || path.tracked.length < 2) return null;
  const later = laterBranches(path, branches);
  return { label: `Tell the assistant how changes reach ${later}`, text: `This is how changes reach ${later}: ` };
}

/** The path in a few words, to set two side by side. */
export function pathWords(kind: PlaybookChangePath | null | undefined): string {
  switch (kind) {
    case "singleBranch": return "A merge is the end";
    case "releasePullRequest": return "Together, in a release pull request";
    case "pullRequestPerChange": return "Each in a second pull request of its own";
    default: return "Not chosen";
  }
}

const TICKET = /(?<![a-z0-9])([a-z]{2,}[a-z0-9]*)[-_](\d+)(?![a-z0-9])/i;

/** The ticket a change is called by. */
export function ticketKey(...texts: readonly string[]): string | null {
  for (const text of texts) {
    const found = TICKET.exec(text);
    if (found) return `${found[1]!.toUpperCase()}-${found[2]}`;
  }
  return null;
}
