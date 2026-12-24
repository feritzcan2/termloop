import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";
import { byUrgency } from "./board-model.js";
import type { Standing } from "./change-lines.js";
import { awaitedBranch, projectChanges, type Attention, type ChangeView } from "./change-model.js";
import { laterBranch, ticketKey, type ChangePath } from "./change-path.js";
import { WAITS_ALONE } from "./fixer-model.js";
import { OFF_WORDS } from "./off-change.js";
import { decidingPullRequest } from "./later-pull-request.js";
import { capitalized } from "./workflow-facts.js";

/** One change at a step it stands at. */
export type FlowChange = Readonly<{
  taskId: string;
  /** Its ticket or its pull request's number. */
  label: string;
  title: string;
  text: string;
  /** `needs`: nothing moves until a person does something. */
  tone: "busy" | "idle" | "needs";
  /** Its step answered no, and that is why it stands here. */
  no: boolean;
  /** Its pull request at GitHub. */
  pull: Readonly<{ number: number; url: string }> | null;
  /** What was said about it at this step last, in the agent's own words. */
  reason: string;
}>;

export type FlowRelease = Readonly<{
  number: number;
  title: string;
  url: string | null;
  draft: boolean;
  /** False while some changes could not be checked yet. */
  complete: boolean;
  carries: readonly Readonly<{ taskId: string; label: string; title: string; ready: boolean }>[];
  /** Changes it carries that this Project no longer lists. */
  unlisted: number;
}>;

/** A pull request that could be several changes. */
export type FlowUnmatched = Readonly<{ number: number; url: string | null; ownTaskId: string | null; changes: readonly Readonly<{ taskId: string; label: string; title: string }>[] }>;

/** The changes in the workflow. Null when the server's view could not be read. */
export type FlowChanges = Readonly<{
  at: ReadonlyMap<string, readonly FlowChange[]>;
  /** By the branch each leads to. */
  releases: ReadonlyMap<string, readonly FlowRelease[]>;
  moving: number;
  needs: number;
  done: number;
  /** Stopped at a step the workflow no longer has. */
  astray: number;
  unmatched: readonly FlowUnmatched[];
}>;

export function ordinal(count: number): string {
  const tens = count % 100;
  const suffix = tens > 10 && tens < 14 ? "th" : ["th", "st", "nd", "rd"][count % 10] ?? "th";
  return `${count}${suffix}`;
}

function until(atEpochMs: number, now: number): string {
  const minutes = Math.ceil((atEpochMs - now) / 60_000);
  if (minutes < 1) return "soon";
  if (minutes < 60) return `in ${minutes} min`;
  const hours = Math.round(minutes / 60);
  return hours < 48 ? `in ${hours} h` : `in ${Math.round(hours / 24)} days`;
}

const NEEDS: Record<Exclude<Attention["kind"], "blocked" | "cannotEvaluate">, string> = {
  closedUnmerged: "closed", stopped: "stopped here", noEvaluator: "no agent can answer", humanGate: "to approve", reverted: "taken back",
};

function standing(change: ChangeView, { milestoneId: stepId, attention, verdict }: Standing, project: TeamsProjectSnapshot, later: string | null, now: number): Pick<FlowChange, "text" | "tone"> {
  const deciding = later === null ? null : decidingPullRequest(change.later, later);
  const found = deciding?.comparison?.result;
  const differs = found === "missing" ? `#${deciding!.number} misses work` : found === "unclear" ? `compare #${deciding!.number}` : null;
  const step = change.steps.find((value) => value.milestoneId === stepId);
  const here = (value: Readonly<{ taskId: string; milestoneId: string }>) => value.taskId === change.taskId && value.milestoneId === stepId;
  const runs = (project.runtime?.fixerRuns ?? []).filter(here).sort((left, right) => right.startedAtEpochMs - left.startedAtEpochMs);
  if (attention?.kind === "blocked") {
    if (runs[0]?.outcome === "inProgress") return { text: `Fixing, ${ordinal(runs[0].attempt)} try`, tone: "busy" };
    const wait = project.runtime?.fixerWaits?.find(here);
    if (wait && WAITS_ALONE.has(wait.reason)) return { text: "Waits for its fixer", tone: "idle" };
  }
  if (attention?.kind === "cannotEvaluate") return { text: "Technical error", tone: "needs" };
  if (attention) {
    const tries = runs[0]?.attempt;
    const why = attention.kind === "blocked" || attention.kind === "stopped"
      ? differs ?? (tries ? `after ${tries} ${tries === 1 ? "try" : "tries"}` : attention.kind === "blocked" ? "answered no" : NEEDS.stopped)
      : attention.kind === "reverted" && deciding ? `#${deciding.number} was taken back` : NEEDS[attention.kind];
    return { text: `Needs you, ${why}`, tone: "needs" };
  }
  if (later !== null) {
    const closed = change.later.find((pull) => pull.branch === later);
    const own = change.pullRequest;
    if (!deciding && own?.baseBranch === later) return { text: `#${own.number} is not merged yet`, tone: "idle" };
    if (!deciding) return closed ? { text: `#${closed.number} was closed, no other yet`, tone: "idle" } : { text: `No pull request to ${later} found yet`, tone: "idle" };
    if (deciding.proven) return deciding.state === "merged" ? { text: "Its first pull request is not merged", tone: "idle" } : { text: `#${deciding.number} is not merged yet`, tone: "idle" };
    return verdict === "evaluating" ? { text: `An agent compares #${deciding.number}`, tone: "busy" } : { text: `#${deciding.number} is not compared yet`, tone: "idle" };
  }
  if (verdict === "evaluating") return { text: step?.gate === "automatic" && !change.landings.length ? "Reviewing" : "Checking", tone: "busy" };
  if (step?.nextAttemptAtEpochMs != null) return { text: `Not yet, looks again ${until(step.nextAttemptAtEpochMs, now)}`, tone: "idle" };
  return { text: verdict === "pending" ? "Not checked yet" : verdict === "passed" ? "Answered yes" : "Not yet", tone: "idle" };
}

/** What people call a change: its ticket where each has its own, or its pull
    request's number. */
export function changeLabel({ pullRequest: pr, title }: ChangeView, path: Pick<ChangePath, "kind">): string {
  const ticket = path.kind === "pullRequestPerChange" && pr ? ticketKey(pr.headBranch, pr.title) : null;
  return ticket ?? (pr ? `#${pr.number}` : title);
}

export function flowChanges(project: TeamsProjectSnapshot, path: ChangePath, now: number): FlowChanges | null {
  if (!project.runtime) return null;
  const steps = project.playbook?.milestones ?? [];
  const changes = [...projectChanges(project)].sort(byUrgency);
  const labelOf = (change: ChangeView) => changeLabel(change, path);
  const at = new Map<string, FlowChange[]>();
  let astray = 0;
  const needing = new Set<string>();
  for (const change of changes) for (const stands of change.standings) {
    if (stands.index < 0) { if (change.off) continue; astray += 1; needing.add(change.taskId); continue; }
    const list = at.get(stands.milestoneId) ?? [];
    const later = laterBranch(steps[stands.index]!, path);
    const pr = change.pullRequest;
    // A pull request that was closed needs a person wherever it stands.
    const told = change.off ? { text: OFF_WORDS, tone: "idle" as const } : standing(change, change.closedUnmerged && change.attention ? { ...stands, attention: change.attention } : stands, project, later, now);
    if (told.tone === "needs") needing.add(change.taskId);
    list.push({
      taskId: change.taskId, label: labelOf(change), title: change.title, ...told,
      // Work a later pull request misses is for a person to look at.
      no: !change.off && stands.verdict === "blocked" && later === null,
      pull: pr?.url ? { number: pr.number, url: pr.url } : null,
      reason: stands.error ? capitalized(stands.error.message) : change.steps[stands.index]?.evidence ?? "",
    });
    at.set(stands.milestoneId, list.sort((left, right) => Number(right.tone === "needs") - Number(left.tone === "needs")));
  }
  const releases = new Map<string, FlowRelease[]>();
  for (const release of path.releases) {
    const { branch, number, title, url, draft, complete } = release;
    const merge = steps.findIndex((step) => awaitedBranch(step) === branch);
    const carries = release.taskIds.flatMap((taskId) => {
      const change = changes.find((value) => value.taskId === taskId);
      if (!change) return [];
      const ready = change.independent ? change.lines.filter(({ line }) => line.end <= merge).every(({ state }) => state === "done" || state === "notFollowed")
        : change.position.kind === "done" || (change.position.kind === "step" && merge >= 0 && change.position.index >= merge);
      return [{ taskId, label: labelOf(change), title: change.title, ready }];
    });
    releases.set(branch, [...releases.get(branch) ?? [], { number, title, url, draft, complete, carries, unlisted: release.taskIds.length - carries.length }]);
  }
  // One matters until a person has seen its possible changes through.
  const moving = new Map(changes.filter((change) => !change.off && change.position.kind !== "done").map((change) => [change.taskId, change]));
  const unmatched = path.unmatched.flatMap(({ number, url, ownTaskId, taskIds }): FlowUnmatched[] => {
    const possible = taskIds.flatMap((taskId) => { const change = moving.get(taskId); return change ? [{ taskId, label: labelOf(change), title: change.title }] : []; });
    return possible.length && (ownTaskId === null || moving.get(ownTaskId)?.closedUnmerged === false) ? [{ number, url, ownTaskId, changes: possible }] : [];
  });
  return {
    at, releases, astray, unmatched, moving: changes.filter((change) => !change.off && change.standings.length).length, needs: needing.size,
    done: changes.filter((change) => !change.off && change.position.kind === "done").length,
  };
}
