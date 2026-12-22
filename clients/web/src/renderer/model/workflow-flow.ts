import type { PlaybookDto, PlaybookRuntimeResult, PlaybookStepAnswer } from "@termloop/contract/current";
import { noTarget, yesTarget, type ExitTarget } from "./workflow-exits.js";

/** One exit drawn beside the steps. The nodes are the steps in order, then
    Done, then Stopped; `lane` counts outward from the steps. */
export type FlowLane = Readonly<{ from: number; to: number; answer: PlaybookStepAnswer; lane: number }>;

export type FlowStep = Readonly<{
  yes: ExitTarget;
  no: ExitTarget;
  /** The yes exit is the arrow down to the next node. */
  arrowDown: boolean;
}>;

export type Flow = Readonly<{ steps: readonly FlowStep[]; lanes: readonly FlowLane[] }>;

type Edge = Omit<FlowLane, "lane">;

/** Exits with the same answer and target share one lane, so many steps that
    stop at the same place draw one line; lanes that would overlap are kept
    apart, the shortest closest to the steps. */
function assignLanes(edges: readonly Edge[]): FlowLane[] {
  const groups = new Map<string, Edge[]>();
  for (const edge of edges) {
    const key = `${edge.answer}:${edge.to}`;
    groups.set(key, [...groups.get(key) ?? [], edge]);
  }
  const spans = [...groups.values()].map((members) => {
    const nodes = members.flatMap((edge) => [edge.from, edge.to]);
    return { members, top: Math.min(...nodes), bottom: Math.max(...nodes) };
  }).sort((left, right) => (left.bottom - left.top) - (right.bottom - right.top) || left.top - right.top);
  const taken: { top: number; bottom: number }[][] = [];
  return spans.flatMap(({ members, top, bottom }) => {
    const free = taken.findIndex((lane) => lane.every((other) => other.bottom < top || other.top > bottom));
    const lane = free >= 0 ? free : taken.length;
    (taken[lane] ??= []).push({ top, bottom });
    return members.map((edge) => ({ ...edge, lane }));
  });
}

export function workflowFlow(playbook: PlaybookDto): Flow {
  const steps = playbook.milestones;
  const done = steps.length;
  const edges: Edge[] = [];
  const views = steps.map((_, from): FlowStep => {
    const yes = yesTarget(steps, from);
    const no = noTarget(steps, from);
    const node = (target: ExitTarget) => target.kind === "step" ? target.index : target.kind === "done" ? done : target.kind === "stopped" ? done + 1 : null;
    const yesNode = node(yes);
    const noNode = node(no);
    const arrowDown = yesNode === from + 1;
    if (yesNode !== null && yesNode !== from && !arrowDown) edges.push({ from, to: yesNode, answer: "yes" });
    if (noNode !== null && noNode !== from) edges.push({ from, to: noNode, answer: "no" });
    return { yes, no, arrowDown };
  });
  return { steps: views, lanes: assignLanes(edges) };
}

/** How many open changes stand at each step, are done, and are stopped. Null
    when the server's view of the Project could not be read. */
export type FlowCounts = Readonly<{ steps: ReadonlyMap<string, number>; done: number; stopped: number }>;

export function flowCounts(runtime: PlaybookRuntimeResult | null): FlowCounts | null {
  return runtime && {
    steps: new Map(runtime.steps.map((step) => [step.milestoneId, step.waitingTaskIds.length])),
    done: runtime.doneTaskIds.length,
    stopped: runtime.stoppedTasks?.length ?? 0,
  };
}
