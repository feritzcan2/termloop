import type { PlaybookMilestoneDto } from "@termloop/contract/current";
import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";
import { awaitedBranch } from "./change-model.js";
import type { ChangePath } from "./change-path.js";
import { cleanLine } from "./untrusted.js";
import { trackedBranches } from "./work-model.js";

/** One line of a workflow: what starts it, and the steps that follow until
    the next branch. This is the only place that says where a line begins.
    With independent lines each starts by itself; otherwise they are parts of
    one chain. */
export type WorkflowLine = Readonly<{
  key: string;
  /** The step that starts it; null for the pull request being opened. */
  start: string | null;
  branch: string | null;
  /** Its steps in the workflow, from `first` up to but not including `end`.
      The one that starts it is the first of them. */
  first: number;
  end: number;
  name: string;
  detail: string;
  /** In a list, beside the others. */
  short: string;
  tone: "pull" | "first" | "next";
}>;

type Steps = readonly PlaybookMilestoneDto[];

export function startsLine(step: Pick<PlaybookMilestoneDto, "deterministicCheck">): boolean {
  return step.deterministicCheck?.kind === "changeReachedBranch";
}

/** `removed` are steps a proposal takes away: they start nothing. */
export function workflowLines(steps: Steps, path: Pick<ChangePath, "kind" | "tracked">, removed: ReadonlySet<string> = new Set()): readonly WorkflowLine[] {
  const starts = steps.flatMap((step, index) => startsLine(step) && !removed.has(step.id) ? [index] : []);
  const branches = starts.map((index) => cleanLine(steps[index]!.deterministicCheck?.baseBranch, 300) || "the branch");
  const [awaited] = steps.flatMap((step) => removed.has(step.id) ? [] : awaitedBranch(step) ?? []);
  const target = awaited !== undefined && path.tracked.includes(awaited) ? awaited : path.tracked[0] ?? awaited;
  const lines: WorkflowLine[] = [];
  if (starts[0] !== 0 && steps.length) {
    lines.push({ key: "pull", start: null, branch: null, first: 0, end: starts[0] ?? steps.length, name: "PR opened", detail: target ? `to ${target}` : "", short: "PR", tone: "pull" });
  }
  starts.forEach((index, at) => {
    const branch = branches[at]!;
    const later = path.tracked.indexOf(branch) > 0 || path.tracked.length === 0 && at > 0;
    lines.push({
      key: steps[index]!.id, start: steps[index]!.id, branch, first: index, end: starts[at + 1] ?? steps.length, short: branch, tone: at % 2 ? "next" : "first",
      ...later ? { name: `On ${branch}`, detail: arrival(branch, path) } : { name: "Merged", detail: `to ${branch}` },
    });
  });
  return lines;
}

/** How a change gets to a branch after the first. */
function arrival(branch: string, { kind, tracked }: Pick<ChangePath, "kind" | "tracked">): string {
  if (kind === "pullRequestPerChange") return tracked.indexOf(branch) > 1 ? "in a later PR" : "in a second PR";
  return kind === "releasePullRequest" ? "in a release PR" : "merged or picked";
}

/** The line's name inside a sentence. */
export function lineEvent(line: WorkflowLine): string {
  return line.branch === null ? "the pull request is opened" : line.name === "Merged" ? `a change is merged to ${line.branch}` : `a change is on ${line.branch}`;
}

/** The start of a request about a line that has no steps yet. */
export function lineRequest(line: WorkflowLine): string {
  return `Once ${lineEvent(line)}, `;
}

/** The steps of a line without the one that starts it. */
export function firstStep(line: WorkflowLine): number {
  return line.start === null ? line.first : line.first + 1;
}

const known = new WeakMap<TeamsProjectSnapshot, readonly WorkflowLine[]>();

/** The lines of a Project's workflow as it is now. */
export function projectLines(project: TeamsProjectSnapshot): readonly WorkflowLine[] {
  const found = known.get(project);
  if (found) return found;
  const { playbook } = project;
  const lines = workflowLines(playbook?.milestones ?? [], { kind: playbook?.changePath ?? null, tracked: trackedBranches(project).map((branch) => cleanLine(branch, 300)) });
  known.set(project, lines);
  return lines;
}
