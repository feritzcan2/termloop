import type { PlaybookMilestoneDto, PlaybookRuntimeResult, PlaybookStepAnswer } from "@termloop/contract/current";
import { noTarget, yesTarget, type ExitTarget } from "./workflow-exits.js";

/** The workflow drawn left to right: Start, the steps and Done on one rail,
    every other exit as a line that leaves the rail. All numbers are units of
    1/14 rem, so the drawing grows with the text in it. */

export const FLOW_UNITS_PER_REM = 14;

export type FlowPoint = Readonly<{ x: number; y: number }>;
export type FlowBox = Readonly<{ x: number; y: number; width: number; height: number }>;

/** `next` is the rail itself; `again` leads from an Action back to its step. */
export type FlowLineKind = "next" | PlaybookStepAnswer | "again";

export type FlowLine = Readonly<{
  kind: FlowLineKind;
  /** The step it is a way out of; null for the line from Start. */
  step: number | null;
  /** Its corners in order. The last one touches what it leads to. */
  points: readonly FlowPoint[];
  /** From its third corner on it runs along a line drawn from further away. */
  joins: boolean;
  /** Centred on its x and y. */
  label: Readonly<{ text: string } & FlowBox> | null;
}>;

export type FlowStep = FlowBox & Readonly<{
  yes: ExitTarget;
  no: ExitTarget;
  /** Below the step: the agent that acts on a no. */
  action: FlowBox | null;
}>;

export type FlowLayout = Readonly<{
  width: number;
  height: number;
  start: FlowBox;
  steps: readonly FlowStep[];
  done: FlowBox;
  /** Only when a step can lead there or a change is there. */
  stopped: FlowBox | null;
  lines: readonly FlowLine[];
  /** The middle of every gap on the rail: a step put at `[n]` becomes step n. */
  gaps: readonly FlowPoint[];
}>;

const EDGE = 4;
const START_WIDTH = 100;
const END_WIDTH = 84;
const END_HEIGHT = 44;
const STEP_HEIGHT = 88;
/** Smallest and largest; in between they take the room there is. */
const STEP_WIDTH = [140, 208] as const;
const GAP = [36, 56] as const;
/** Where the smallest does not fit either, the flow scrolls at this size. */
const SCROLLING = 0.6;

const LANE = 24;
const LANE_CLEARANCE = 28;
const ACTION_INSET = 28;
const ACTION_HEIGHT = 40;
const ACTION_GAP = 46;
const ACTION_CLEARANCE = 38;
const LABEL_HEIGHT = 16;
const LABEL_WIDTHS = { yes: 26, no: 24, "asks again": 62, "not fixed": 54 } as const;

/** One or more exits with the same answer to the same place: one line that
    the others join. `left` and `right` are in columns, a quarter column off
    the middle where the line leaves or arrives. */
type Route = Readonly<{ to: number; answer: PlaybookStepAnswer; from: readonly number[]; left: number; right: number }>;
type Laned = Route & Readonly<{ lane: number }>;

/** Lines that would overlap get lanes of their own, the shortest closest to
    the rail. */
function assignLanes(routes: readonly Route[]): Laned[] {
  const taken: Route[][] = [];
  return [...routes].sort((a, b) => (a.right - a.left) - (b.right - b.left) || a.left - b.left).map((route) => {
    const free = taken.findIndex((lane) => lane.every((other) => other.right < route.left || other.left > route.right));
    const lane = free >= 0 ? free : taken.length;
    (taken[lane] ??= []).push(route);
    return { ...route, lane };
  });
}

function grow(range: readonly [number, number], by: number): number {
  return range[0] + (range[1] - range[0]) * by;
}

/** `room` is the width to fit into, or null while it is not known. */
export function flowLayout(steps: readonly PlaybookMilestoneDto[], room: number | null, stoppedChanges = 0): FlowLayout {
  const count = steps.length;
  const done = count;
  const stop = count + 1;
  const ends = 2 * EDGE + START_WIDTH + END_WIDTH;
  const smallest = ends + count * STEP_WIDTH[0] + (count + 1) * GAP[0];
  const largest = ends + count * STEP_WIDTH[1] + (count + 1) * GAP[1];
  const size = room === null || room < smallest ? SCROLLING : Math.min(1, (room - smallest) / (largest - smallest));
  const stepWidth = grow(STEP_WIDTH, size);
  const gap = grow(GAP, size);

  const exits = steps.map((step, index) => ({
    yes: yesTarget(steps, index),
    no: noTarget(steps, index),
    acts: step.deterministicCheck === null && Boolean(step.fixerTeamAgentId),
  }));
  const above = new Map<string, Route>();
  const below = new Map<string, Route>();
  exits.forEach((exit, from) => {
    for (const answer of ["yes", "no"] as const) {
      const target = exit[answer];
      const to = target.kind === "step" ? target.index : target.kind === "done" ? done : target.kind === "stopped" ? stop : from;
      if (to === from || (answer === "yes" && to === from + 1)) continue;
      const side = to > from && to !== stop ? above : below;
      const key = `${answer}:${to}`;
      const known = side.get(key);
      const span = to > from ? [from + .25, to === stop ? to : to - .25] as const : [to - .25, from + .25] as const;
      side.set(key, {
        to, answer, from: [...known?.from ?? [], from],
        left: Math.min(known?.left ?? Infinity, span[0]), right: Math.max(known?.right ?? -Infinity, span[1]),
      });
    }
  });
  const upper = assignLanes([...above.values()]);
  const lower = assignLanes([...below.values()]);
  const lanes = (routes: readonly Laned[]) => Math.max(0, ...routes.map((route) => route.lane + 1));

  const top = EDGE + (upper.length ? LANE_CLEARANCE + (lanes(upper) - 1) * LANE + LABEL_HEIGHT / 2 : 0);
  const bottom = top + STEP_HEIGHT;
  const rail = top + STEP_HEIGHT / 2;
  const anyAction = exits.some((exit) => exit.acts);
  const firstLower = bottom + (anyAction ? ACTION_GAP + ACTION_HEIGHT + ACTION_CLEARANCE : LANE_CLEARANCE);
  const upperY = (lane: number) => top - LANE_CLEARANCE - lane * LANE;
  const lowerY = (lane: number) => firstLower + lane * LANE;

  const start: FlowBox = { x: EDGE, y: rail - 30, width: START_WIDTH, height: 60 };
  const firstX = EDGE + START_WIDTH + gap;
  const placed = exits.map(({ yes, no, acts }, index): FlowStep => {
    const x = firstX + index * (stepWidth + gap);
    return {
      yes, no, x, y: top, width: stepWidth, height: STEP_HEIGHT,
      action: acts ? { x: x + ACTION_INSET, y: bottom + ACTION_GAP, width: stepWidth - 2 * ACTION_INSET, height: ACTION_HEIGHT } : null,
    };
  });
  const endX = firstX + count * (stepWidth + gap);
  const doneBox: FlowBox = { x: endX, y: rail - END_HEIGHT / 2, width: END_WIDTH, height: END_HEIGHT };
  const stopRoute = lower.find((route) => route.to === stop);
  const stopped: FlowBox | null = stopRoute || stoppedChanges > 0
    ? { x: endX, y: lowerY(stopRoute?.lane ?? 0) - END_HEIGHT / 2, width: END_WIDTH, height: END_HEIGHT } : null;

  /** Where lines meet the top or bottom of a step: arrivals on its left,
      departures on its right, an Action's own lines between them. */
  const port = (step: FlowStep, side: "in" | "out", at: number, of: number, narrow: boolean) => {
    const slots = narrow ? (of > 1 ? [10, 20] : [14]) : (of > 1 ? [step.width * .2, step.width * .34] : [step.width * .25]);
    return step.x + (side === "in" ? slots[at]! : step.width - slots[of - 1 - at]!);
  };
  /** Lines that nest do not cross: above, the outer one leaves first and
      arrives last; below it is the other way round, and a stop leaves last. */
  const departure = (routes: readonly Laned[], route: Laned, from: number) => {
    const outer = routes === upper;
    const order = routes.filter((other) => other.from.includes(from) && !(other.answer === "no" && !outer && placed[from]!.action))
      .sort((a, b) => outer ? b.lane - a.lane : Number(a.to === stop) - Number(b.to === stop) || a.lane - b.lane);
    return port(placed[from]!, "out", order.indexOf(route), order.length, !outer && placed[from]!.action !== null);
  };
  const arrival = (routes: readonly Laned[], route: Laned) => {
    const outer = routes === upper;
    const order = routes.filter((other) => other.to === route.to).sort((a, b) => outer ? a.lane - b.lane : b.lane - a.lane);
    return port(placed[route.to]!, "in", order.indexOf(route), order.length, !outer && placed[route.to]!.action !== null);
  };
  const label = (text: keyof typeof LABEL_WIDTHS, x: number, y: number) => ({ text, x, y, width: LABEL_WIDTHS[text], height: LABEL_HEIGHT });

  const lines: FlowLine[] = [];
  const next = (step: number | null, left: FlowBox, right: FlowBox) =>
    lines.push({ kind: "next", step, points: [{ x: left.x + left.width, y: rail }, { x: right.x, y: rail }], joins: false, label: null });
  next(null, start, placed[0] ?? doneBox);
  exits.forEach(({ yes }, index) => {
    if (yes.kind === "done" ? index === count - 1 : yes.kind === "step" && yes.index === index + 1) next(index, placed[index]!, placed[index + 1] ?? doneBox);
  });
  for (const step of placed) {
    if (!step.action) continue;
    const middle = step.x + step.width / 2;
    const labelY = bottom + ACTION_GAP / 2 - 1;
    const index = placed.indexOf(step);
    lines.push({ kind: "no", step: index, points: [{ x: middle - 32, y: bottom }, { x: middle - 32, y: step.action.y }], joins: false, label: label("no", middle - 32, labelY - 2) });
    lines.push({ kind: "again", step: index, points: [{ x: middle + 14, y: step.action.y }, { x: middle + 14, y: bottom }], joins: false, label: label("asks again", middle + 14, labelY + 2) });
  }
  for (const route of upper) {
    const y = upperY(route.lane);
    const target = placed[route.to];
    const end = target ? { x: arrival(upper, route), y: top } : { x: doneBox.x + doneBox.width / 2, y: doneBox.y };
    for (const from of route.from) {
      const x = departure(upper, route, from);
      lines.push({ kind: route.answer, step: from, points: [{ x, y: top }, { x, y }, { x: end.x, y }, end], joins: from !== Math.min(...route.from), label: label(route.answer, x + 12 + LABEL_WIDTHS[route.answer] / 2, y) });
    }
  }
  for (const route of lower) {
    const y = lowerY(route.lane);
    const tail = route.to === stop ? [{ x: endX, y }] : [{ x: arrival(lower, route), y }, { x: arrival(lower, route), y: bottom }];
    for (const from of route.from) {
      // What an Action could not fix leaves from the Action.
      const action = route.answer === "no" ? placed[from]!.action : null;
      const x = action ? action.x + action.width / 2 : departure(lower, route, from);
      const y0 = action ? action.y + action.height : bottom;
      const away = 12 + LABEL_WIDTHS[route.answer] / 2;
      lines.push({
        kind: route.answer, step: from, points: [{ x, y: y0 }, { x, y }, ...tail],
        joins: from !== (route.to === stop ? Math.min(...route.from) : Math.max(...route.from)),
        label: action ? label("not fixed", x, y0 + 15) : label(route.answer, route.to === stop ? x + away : x - away, y),
      });
    }
  }

  const lowest = Math.max(
    bottom,
    anyAction ? bottom + ACTION_GAP + ACTION_HEIGHT : 0,
    lower.length ? lowerY(lanes(lower) - 1) + LABEL_HEIGHT / 2 : 0,
    stopped ? stopped.y + stopped.height : 0,
  );
  return {
    width: endX + END_WIDTH + EDGE, height: lowest + EDGE, start, steps: placed, done: doneBox, stopped, lines,
    gaps: [...placed, doneBox].map((box) => ({ x: box.x - gap / 2, y: rail })),
  };
}

const JOINED = 14;

/** The part of a line that is its own: up to just past where it joins. */
export function ownPoints(line: FlowLine): readonly FlowPoint[] {
  const [first, corner, along] = line.points;
  return line.joins ? [first!, corner!, toward(corner!, along!, JOINED)] : line.points;
}

const CORNER = 8;
const ARROW = { length: 7, half: 4 } as const;

function toward(from: FlowPoint, to: FlowPoint, by: number): FlowPoint {
  const length = Math.hypot(to.x - from.x, to.y - from.y) || 1;
  return { x: from.x + (to.x - from.x) * by / length, y: from.y + (to.y - from.y) * by / length };
}

/** A line as SVG paths: its corners rounded, and an arrowhead whose tip is
    its last point. */
export function flowLinePaths(points: readonly FlowPoint[]): Readonly<{ line: string; arrow: string }> {
  const at = (point: FlowPoint) => `${Math.round(point.x * 10) / 10} ${Math.round(point.y * 10) / 10}`;
  const tip = points.at(-1)!;
  const before = points.at(-2)!;
  const base = toward(tip, before, ARROW.length);
  const along = toward({ x: 0, y: 0 }, { x: tip.x - before.x, y: tip.y - before.y }, ARROW.half);
  const drawn = [...points.slice(0, -1), base];
  const line = drawn.map((point, index) => {
    if (index === 0) return `M${at(point)}`;
    if (index === drawn.length - 1) return `L${at(point)}`;
    const [previous, following] = [drawn[index - 1]!, drawn[index + 1]!];
    const radius = Math.min(CORNER, ...[previous, following].map((other) => Math.hypot(other.x - point.x, other.y - point.y) / 2));
    return `L${at(toward(point, previous, radius))}Q${at(point)} ${at(toward(point, following, radius))}`;
  }).join("");
  return { line, arrow: `M${at(tip)}L${at({ x: base.x - along.y, y: base.y + along.x })}L${at({ x: base.x + along.y, y: base.y - along.x })}Z` };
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
