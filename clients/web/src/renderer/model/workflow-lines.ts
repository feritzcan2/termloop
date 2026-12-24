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
  /** How a change gets there, where the name does not say it. */
  detail: string;
  /** What starts it, inside a sentence. */
  event: string;
  /** In a list, beside the others. */
  short: string;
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
    lines.push({ key: "pull", start: null, branch: null, first: 0, end: starts[0] ?? steps.length, name: "PR opened", detail: target ? `to ${target}` : "", short: "PR", event: "the pull request is opened" });
  }
  starts.forEach((index, at) => {
    const branch = branches[at]!;
    const later = path.tracked.indexOf(branch) > 0 || path.tracked.length === 0 && at > 0;
    lines.push({
      key: steps[index]!.id, start: steps[index]!.id, branch, first: index, end: starts[at + 1] ?? steps.length, short: branch,
      ...later ? { name: `On ${branch}`, detail: arrival(branch, path), event: `a change is on ${branch}` } : { name: `Merged to ${branch}`, detail: "", event: `a change is merged to ${branch}` },
    });
  });
  return lines;
}

/** How a change gets to a branch after the first. */
function arrival(branch: string, { kind, tracked }: Pick<ChangePath, "kind" | "tracked">): string {
  if (kind === "pullRequestPerChange") return tracked.indexOf(branch) > 1 ? "in a later PR" : "in a second PR";
  if (kind === "directMerge") return "merged directly";
  return kind === "releasePullRequest" ? "in a release PR" : "merged or picked";
}

/** The start of a request about a line that has no steps yet. */
export function lineRequest(line: WorkflowLine): string {
  return `Once ${line.event}, `;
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
