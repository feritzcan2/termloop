import type { PlaybookMilestoneDto } from "@termloop/contract/current";
import { awaitedBranch } from "./change-model.js";
import { laterBranch, laterName, type ChangePath } from "./change-path.js";

/** The workflow told as branches: which lanes there are, and on which one a
    change is at each step. */

export type FlowLane = Readonly<{
  key: string;
  /** `pull`: the change's pull request. `second`: its pull request to a later
      branch. `branch`: a tracked branch. */
  kind: "pull" | "second" | "branch";
  name: string;
  detail: string;
  /** Which of the three branch colours it has. */
  tone: "pull" | "first" | "next";
}>;

export type FlowStop = Readonly<{
  id: string;
  /** A `merge` is the way onto its lane, everything else a card on it. */
  kind: "card" | "merge";
  lane: number;
  /** The lane the change comes from. */
  from: number;
  /** The later pull request it passes on the way. No step stands there:
      whether it is the same change is a part of this one. */
  via: number | null;
  /** The branch a merge leads to. */
  branch: string | null;
}>;

export type FlowPath = Readonly<{ lanes: readonly FlowLane[]; stops: readonly FlowStop[]; branches: readonly string[] }>;

const PULL = "pull";
const branchKey = (branch: string) => `branch:${branch}`;
const secondKey = (branch: string) => `second:${branch}`;

/** A step in `removed` keeps its place but moves nothing to another lane. */
export function flowPath(steps: readonly PlaybookMilestoneDto[], path: ChangePath, removed: ReadonlySet<string>): FlowPath {
  const merges = steps.map((step) => removed.has(step.id) ? null : awaitedBranch(step));
  const branches = [...new Set(merges.filter((branch) => branch !== null))];
  const seconds = new Set<string>();
  let at = PULL;
  const walked = steps.map((step, index) => {
    const from = at;
    const branch = merges[index]!;
    let via: string | null = null;
    if (branch !== null) {
      // A change goes on in a pull request of its own.
      if (laterBranch(step, path) !== null && at !== branchKey(branch)) seconds.add(via = secondKey(branch));
      at = branchKey(branch);
    }
    return { id: step.id, kind: awaitedBranch(step) === null ? "card" as const : "merge" as const, lane: at, from, via, branch: awaitedBranch(step) };
  });
  const target = branches[0] !== undefined && path.tracked.includes(branches[0]) ? branches[0] : path.tracked[0] ?? branches[0];
  const lanes: FlowLane[] = [
    { key: PULL, kind: "pull", name: "Pull request", detail: target ? `to ${target}` : "open", tone: "pull" },
    ...branches.flatMap((branch, index): FlowLane[] => [
      ...seconds.has(secondKey(branch)) ? [{ key: secondKey(branch), kind: "second" as const, name: laterName(branch, path.tracked), detail: `to ${branch}`, tone: "pull" as const }] : [],
      { key: branchKey(branch), kind: "branch", name: branch, detail: "", tone: index % 2 ? "next" : "first" },
    ]),
  ];
  const place = (key: string) => lanes.findIndex((lane) => lane.key === key);
  return { lanes, branches, stops: walked.map((stop) => ({ ...stop, lane: place(stop.lane), from: place(stop.from), via: stop.via === null ? null : place(stop.via) })) };
}
