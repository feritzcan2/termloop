import { textLines, textWidth } from "./flow-text.js";

/** Where everything on the flow goes. The steps stand left to right on one
    line. What a step does after a yes stands above it, what its agent can use
    hangs below it, and what follows a no stands under that. Between two steps
    is always room that only lines use, so a line never runs through a box:
    a jump leaves its step there, travels on a lane above or below everything,
    and comes to its step from the left. All numbers are units of 1/14 rem. */

export const FLOW_UNITS_PER_REM = 14;

export type FlowBox = Readonly<{ x: number; y: number; width: number; height: number }>;
export type FlowPoint = Readonly<{ x: number; y: number }>;

/** Something a step does after an answer, or the agent that fixes. */
export type LayItem = Readonly<{
  form: "agent" | "own"; title: string; lines: readonly string[]; tools: readonly string[];
  /** After it the step is asked again. */
  returns: boolean;
  /** Said on a dashed line back to the start. */
  back: string | null;
  marked: boolean;
}>;

/** Where an answer leads: a place among the steps (their count is the end),
    or nowhere further. */
export type LayExit = Readonly<{ to: number; /** Said on its way. */ word: string }>;

export type LayStep = Readonly<{
  shape: "wide" | "small";
  title: string;
  lines: readonly string[];
  marked: boolean;
  /** By name, three at the most. */
  tools: readonly string[];
  waiting: string | null;
  /** Null where no line leads out. */
  yes: LayExit | null;
  no: Readonly<{ word: string; end: LayExit | Readonly<{ stub: "again" | "stop"; label: string }> }> | null;
  above: readonly LayItem[];
  below: readonly LayItem[];
}>;

export type LayInput = Readonly<{
  start: Readonly<{ title: string; lines: readonly string[]; /** The step it leads to; null without steps. */ to: LayExit | null }>;
  steps: readonly LayStep[];
  done: Readonly<{ title: string; lines: readonly string[] }>;
  /** The first step of each zone; the first zone begins at -1. */
  zones: readonly number[];
}>;

/** A text in as many lines as the layout counted. */
export type FlowLabel = Readonly<{ box: FlowBox; titleLines: number; lineLines: readonly number[] }>;
export type LaidTool = Readonly<{ circle: FlowBox; name: FlowBox }>;
export type LaidItem = Readonly<{ box: FlowBox; label: FlowLabel | null; titleLines: number; tools: readonly LaidTool[] }>;

export type LaidStep = Readonly<{
  box: FlowBox;
  titleLines: number;
  /** Below a small node. */
  label: FlowLabel | null;
  yesPort: FlowPoint | null;
  noPort: FlowPoint | null;
  noWord: FlowBox | null;
  /** Where a no ends beside its step, or under everything it does. */
  end: Readonly<{ kind: "again" | "stop"; box: FlowBox; label: FlowBox | null }> | null;
  waiting: FlowBox | null;
  tools: readonly LaidTool[];
  above: readonly LaidItem[];
  below: readonly LaidItem[];
}>;

export type LayItemPlace = Readonly<{ answer: "yes" | "no"; index: number }>;

export type FlowLine = Readonly<{
  /** `return`: back to its own step. `back`: to the start. */
  kind: "yes" | "no" | "tool" | "acts" | "return" | "back";
  /** The step it leads out of; -1 for the start. */
  step: number;
  /** Which of the things the step does it belongs to. */
  item: LayItemPlace | null;
  /** Corners, or the four points of one curve. */
  points: readonly FlowPoint[];
  curved: boolean;
  tip: boolean;
}>;

export type FlowWord = Readonly<{ box: FlowBox; text: string; kind: "yes" | "no" | "back"; step: number }>;

export type FlowLayout = Readonly<{
  width: number;
  height: number;
  zones: readonly FlowBox[];
  start: Readonly<{ box: FlowBox; label: FlowLabel; port: FlowPoint | null }>;
  steps: readonly LaidStep[];
  done: Readonly<{ box: FlowBox; label: FlowLabel }>;
  lines: readonly FlowLine[];
  words: readonly FlowWord[];
}>;

/** What gives way where there is little room: from the least to the most. */
const SIZES = { gap: [58, 96], wide: [188, 208] } as const;

const NODE = 88;
const HALF = NODE / 2;
const DONE = 44;
/** The exits, and where a line comes in from above or below. */
const YES = -16;
const NO = 24;
const PORT = 7;

const LABEL = 124;
const LABEL_OFF = 8;
const TITLE = 18;
const LINE = 17;
const LINE_SIZE = 13;
/** A proposal's word above a text. */
const MARK = 18;

const TOOL = 60;
const TOOL_OFF = 130;
const TOOL_STEPS = [0, 0, 120, 88] as const;
const SMALL_TOOL = 40;

const ITEM = 188;
const OWN = 56;
const OWN_LABEL = 132;
const ROW_GAP = 28;
const STEM = 42;
const RAIL = 20;
/** Between two lanes there is room for a word. */
const LANE = 28;
const CHANNEL = 16;

const STUB = 28;
const PLUS = 24;
const STOP = 32;

const APART = 16;
const ZONE_PAD = 14;
const ZONE_GAP = 12;
const ZONE_HEAD = 38;
const MARGIN = 16;

/** Bands that are filled independently: above the line, on it, the tools, and
    what follows a no. The first three are inside a zone. */
type Band = "above" | "line" | "tools" | "deck";
const BANDS: readonly Band[] = ["above", "line", "tools", "deck"];
const ZONED: readonly Band[] = ["above", "line", "tools"];
type Reach = Record<Band, number>;

const STEPS = 12;

/** `room` is the width to fit into, or null while it is not known. Where the
    least does not fit either, the flow is a little wider and scrolls. */
export function flowLayout(input: LayInput, room: number | null): FlowLayout {
  if (room !== null) {
    for (let step = STEPS; step >= 0; step -= 1) {
      const fits = arrange(input, step / STEPS);
      if (fits.width <= room) return fits;
    }
  }
  return arrange(input, .3);
}

type SizedText = Readonly<{ titleLines: number; lineLines: readonly number[]; height: number }>;

function sizeText(title: string, lines: readonly string[], width: number, marked: boolean, most = 3): SizedText {
  const titleLines = textLines(title, width, 14, most);
  const lineLines = lines.map((line) => textLines(line, width, LINE_SIZE, 2));
  return { titleLines, lineLines, height: (marked ? MARK : 0) + titleLines * TITLE + lineLines.reduce((sum, count) => sum + count, 0) * LINE };
}

type SizedItem = Readonly<{ item: LayItem; text: SizedText; width: number; height: number; /** With the tools below it. */ full: number }>;

function sizeItem(item: LayItem): SizedItem {
  if (item.form === "own") {
    const text = sizeText(item.title, item.lines, OWN_LABEL, item.marked, 2);
    const height = Math.max(OWN, text.height);
    return { item, text, width: OWN, height, full: height };
  }
  const text = sizeText(item.title, item.lines, ITEM - 70, false, 2);
  const height = Math.max(68, text.height + 16);
  return { item, text, width: ITEM, height, full: height + (item.tools.length ? 16 + SMALL_TOOL + 2 + LINE : 0) };
}

const smallToolWidth = (name: string) => Math.min(96, Math.max(60, Math.ceil(textWidth(name, LINE_SIZE)) + 8));

function arrange(input: LayInput, size: number): FlowLayout {
  const grown = ([least, most]: readonly [number, number]) => Math.round(least + (most - least) * size);
  const [gap, wide] = [grown(SIZES.gap), grown(SIZES.wide)];
  const { steps } = input;
  const end = steps.length;

  // Who is come to from a lane.
  const [fromAbove, fromBelow, returned] = [new Set<number>(), new Set<number>(), new Set<number>()];
  const jumps = (exit: LayExit | null, at: number) => exit !== null && exit.to !== at + 1;
  if (jumps(input.start.to, -1)) fromAbove.add(input.start.to!.to);
  steps.forEach((step, at) => {
    if (jumps(step.yes, at)) fromAbove.add(step.yes!.to);
    if (step.no && "to" in step.no.end) fromBelow.add(step.no.end.to);
    if (step.below.some((item) => item.returns)) returned.add(at);
  });
  const goesBack = steps.some((step) => step.below.some((item) => item.back !== null));

  const sized = steps.map((step, at) => {
    const small = step.shape === "small";
    const width = small ? NODE : wide;
    const text = small ? sizeText(step.title, step.lines, LABEL, step.marked) : sizeText(step.title, step.lines, width - 72, false);
    const label = small ? Math.min(LABEL, Math.ceil(Math.max(textWidth(step.title, 14) * 1.06, step.marked ? 64 : 0, ...step.lines.map((line) => textWidth(line, LINE_SIZE)))) + 4) : 0;
    const above = step.above.map(sizeItem);
    const below = step.below.map(sizeItem);
    const left: Reach = { above: 0, line: 0, tools: 0, deck: 0 };
    const right: Reach = { above: width, line: width + PORT, tools: width, deck: width };
    const claim = (bands: readonly Band[], from: number, to: number) => { for (const band of bands) { left[band] = Math.min(left[band], from); right[band] = Math.max(right[band], to); } };

    if (small) claim(["line", "tools"], (width - label) / 2, (width + label) / 2);
    const toolStep = TOOL_STEPS[step.tools.length] ?? 88;
    const toolName = step.tools.length > 1 ? toolStep - 6 : 130;
    if (step.tools.length) { const half = (step.tools.length - 1) * toolStep / 2 + toolName / 2; claim(["tools"], width / 2 - half, width / 2 + half); }

    // Above: one straight up, more of them beside a stem.
    const stem = above.length > 1 ? 20 : small ? width / 2 : width - HALF;
    const itemLeft = (value: SizedItem) => above.length > 1 ? stem + RAIL + 4 : value.item.form === "own" ? stem - OWN / 2 : 0;
    for (const value of above) claim(["above"], itemLeft(value), itemLeft(value) + value.width + (value.item.form === "own" ? 8 + OWN_LABEL : value.item.tools.reduce((sum, name) => sum + 14 + smallToolWidth(name), 0)));
    const up = jumps(step.yes, at) ? Math.max(width + RAIL, above.length ? right.above + CHANNEL : 0) : null;
    if (up !== null) claim(["above", "line"], 0, up + 10);

    // Below: everything ends at the line that comes down from the no.
    const { no } = step;
    const ends = no && "to" in no.end ? null : no?.end as Readonly<{ stub: "again" | "stop"; label: string }> | undefined ?? null;
    const under = below.length > 0;
    const rail = no && (under || ends === null) ? right.tools + RAIL : null;
    const word = no ? Math.ceil(textWidth(no.word, LINE_SIZE)) + 2 : 0;
    // Past the word above it, and past the line that goes down.
    const stub = Math.max(STUB, word + 11, under && rail !== null ? rail - width + 10 : 0);
    if (no) claim(["line"], 0, width + 10 + word);
    // Asked again is said by the way back of whoever fixes it.
    const asksAgain = ends?.stub === "again" && !below.some((item) => item.item.returns);
    const endLabel = ends?.stub === "stop" ? Math.ceil(textWidth(ends.label, LINE_SIZE)) + 4 : 0;
    const endOff = Math.max(8, (label - width) / 2 + 6);
    if (asksAgain) claim(["line"], 0, width + stub + PLUS);
    if (ends?.stub === "stop" && !under) claim(["line"], 0, width + Math.max(endOff + endLabel, stub + STOP));
    if (rail !== null) claim(["line", "tools", "deck"], 0, rail + 6);
    for (const value of below) claim(["deck"], width - value.width - (value.item.form === "own" ? 8 + OWN_LABEL : 0), width);
    if (ends?.stub === "stop" && under) claim(["deck"], width - STOP - 8 - endLabel, width);
    const backward = below.some((item) => item.item.back !== null) ? left.deck - 12 : null;
    if (backward !== null) claim(["deck"], backward, width);
    const inBelow = Math.min(left.line, left.tools, left.deck) - CHANNEL;
    // Beside the way back of its own fixer.
    const inJump = inBelow - (returned.has(at) ? CHANNEL : 0);
    if (fromBelow.has(at) || returned.has(at)) claim(["line", "tools", "deck"], (fromBelow.has(at) ? inJump : inBelow) - 4, 0);
    const inAbove = fromAbove.has(at) ? -CHANNEL - 4 : null;
    if (inAbove !== null) claim(["above", "line"], inAbove - 4, 0);
    return { step, width, text, label, above, below, left, right, stem, itemLeft, up, ends, under, rail, word, stub, asksAgain, endLabel, endOff, backward, inBelow, inJump, inAbove, toolStep, toolName };
  });

  // Left to right.
  const front: Reach = { above: -Infinity, line: -Infinity, tools: -Infinity, deck: -Infinity };
  const zones: { x: number; right: number }[] = [{ x: MARGIN, right: 0 }];
  const closeZone = () => { const right = Math.max(...ZONED.map((band) => front[band])) + ZONE_PAD; zones.at(-1)!.right = Math.max(right, zones.at(-1)!.x + 96); return zones.at(-1)!.right; };
  const startText = sizeText(input.start.title, input.start.lines, LABEL, false);
  const startBox = { x: MARGIN + ZONE_PAD + 18, width: NODE };
  const startSide = (LABEL - NODE) / 2;
  Object.assign(front, { above: startBox.x + NODE, line: startBox.x + NODE + startSide, tools: startBox.x + NODE + startSide, deck: goesBack ? startBox.x + NODE / 2 + 10 : 0 });
  const waits: (FlowBox | null)[] = [];
  /** Where the next node stands, given how far left it reaches. */
  const next = (left: Reach, lineFrom: number, newZone: boolean): number => {
    let x = lineFrom + gap;
    if (newZone) {
      const edge = closeZone() + ZONE_GAP;
      x = Math.max(x, ...ZONED.map((band) => edge + ZONE_PAD - left[band]));
      zones.push({ x: edge, right: 0 });
      x = Math.max(x, front.deck + APART - left.deck);
    } else x = Math.max(x, ...BANDS.map((band) => front[band] + APART - left[band]));
    return x;
  };
  let lineFrom = startBox.x + NODE;
  let clearFrom = lineFrom + 14;
  const xs = sized.map((column, at) => {
    let wait: { x: number; width: number } | null = null;
    if (column.step.waiting !== null) {
      wait = { x: clearFrom, width: Math.ceil(textWidth(column.step.waiting, LINE_SIZE)) + 2 };
      front.line = Math.max(front.line, wait.x + wait.width - 4);
    }
    const x = next(column.left, lineFrom, input.zones.includes(at));
    waits.push(wait && { ...wait, y: 0, height: 16 });
    for (const band of BANDS) front[band] = Math.max(front[band], x + column.right[band]);
    lineFrom = x + column.width;
    clearFrom = column.up === null ? lineFrom + 14 : x + column.up + 8;
    return x;
  });
  const doneIn = fromAbove.has(end) ? -CHANNEL - 8 : 0;
  const doneText = sizeText(input.done.title, input.done.lines, 84, false);
  const doneX = Math.max(lineFrom + gap - 12, front.line + APART + 14 - doneIn, front.above + APART - doneIn, front.tools + APART + 20);
  for (const band of ZONED) front[band] = Math.max(front[band], doneX + DONE + 20);
  const width = Math.max(closeZone(), front.deck) + MARGIN;

  // Then top to bottom.
  const stack = (items: readonly SizedItem[]) => items.reduce((sum, item) => sum + item.height + ROW_GAP, -ROW_GAP);
  const topLanes = laneBook();
  const bottomLanes = laneBook();
  const targetX = (to: number) => to === end ? doneX : xs[to]!;
  const topJumps: { step: number; from: number; to: number; lane: number; word: string }[] = [];
  const jumpUp = (step: number, from: number, exit: LayExit) => {
    const to = targetX(exit.to) + (exit.to === end ? doneIn : sized[exit.to]!.inAbove!);
    topJumps.push({ step, from, to, lane: topLanes.take(from, to), word: exit.word });
  };
  if (jumps(input.start.to, -1)) jumpUp(-1, startBox.x + NODE + 8, input.start.to!);
  sized.forEach((column, at) => { if (column.up !== null) jumpUp(at, xs[at]! + column.up, column.step.yes!); });
  const rise = Math.max(HALF + 24, ...sized.map((column) => column.above.length ? HALF + STEM + stack(column.above) : 0));
  const zoneTop = MARGIN;
  const y = zoneTop + ZONE_HEAD + (topLanes.count() ? topLanes.count() * LANE + 8 : 0) + rise;
  const topLaneY = (lane: number) => zoneTop + ZONE_HEAD + 16 + lane * LANE;
  const toolLines = sized.map((column) => Math.max(1, ...column.step.tools.map((name) => textLines(name, column.toolName, LINE_SIZE, 2))));
  const zoneBottom = 14 + Math.max(y + HALF + LABEL_OFF + startText.height, y + HALF + 26, y + DONE / 2 + LABEL_OFF + doneText.height, ...sized.flatMap((column, at) => [
    column.label ? y + HALF + LABEL_OFF + column.text.height : 0, column.step.tools.length ? y + TOOL_OFF + TOOL + 6 + toolLines[at]! * LINE : 0,
  ]));
  const deckTop = zoneBottom + 30;

  const lines: FlowLine[] = [];
  const line = (kind: FlowLine["kind"], step: number, points: readonly FlowPoint[], more: Partial<FlowLine> = {}) => { lines.push({ kind, step, item: null, points, curved: false, tip: true, ...more }); };
  /** From a point to the left edge of the next node. */
  const onward = (step: number, from: FlowPoint, x: number) => {
    const middle = (from.x + x) / 2;
    line("yes", step, [from, { x: middle, y: from.y }, { x: middle, y }, { x, y }], { curved: true });
  };
  if (input.start.to && !jumps(input.start.to, -1)) onward(-1, { x: startBox.x + NODE, y }, targetX(0));

  let deckBottom = zoneBottom;
  const bottomJumps: { kind: "no" | "back"; step: number; item: LayItemPlace | null; from: FlowPoint[]; to: number; up: FlowPoint[]; word: string; lane: number }[] = [];
  const laid = sized.map((column, at): LaidStep => {
    const { step } = column;
    const x = xs[at]!;
    const right = x + column.width;
    const box = { x, y: y - HALF, width: column.width, height: NODE };
    const labelOf = (text: SizedText, labelBox: FlowBox): FlowLabel => ({ box: labelBox, titleLines: text.titleLines, lineLines: text.lineLines });
    const yesPort = step.yes ? { x: right, y: y + (step.no ? YES : 0) } : null;
    const noPort = step.no ? { x: right, y: y + NO } : null;
    if (yesPort && column.up === null) onward(at, yesPort, targetX(step.yes!.to));

    const tools = step.tools.map((name, index): LaidTool => {
      const centre = x + column.width / 2 + (index - (step.tools.length - 1) / 2) * column.toolStep;
      const from = x + column.width * (index + 1) / (step.tools.length + 1);
      const top = y + TOOL_OFF;
      line("tool", at, [{ x: from, y: y + HALF }, { x: from, y: y + HALF + 46 }, { x: centre, y: top - 46 }, { x: centre, y: top }], { curved: true, tip: false });
      return { circle: { x: centre - TOOL / 2, y: top, width: TOOL, height: TOOL }, name: { x: centre - column.toolName / 2, y: top + TOOL + 6, width: column.toolName, height: textLines(name, column.toolName, LINE_SIZE, 2) * LINE } };
    });

    // The first stands nearest to its step.
    let foot = y - HALF - STEM;
    const above = column.above.map((value, index): LaidItem => {
      const left = x + column.itemLeft(value);
      const top = foot - value.height;
      const mid = top + value.height / 2;
      foot = top - ROW_GAP;
      const stem = { x: x + column.stem, y: y - HALF };
      const itemBox = { x: left, y: value.item.form === "own" ? mid - OWN / 2 : top, width: value.width, height: value.item.form === "own" ? OWN : value.height };
      if (column.above.length === 1) line("acts", at, [stem, { x: stem.x, y: itemBox.y + itemBox.height }], { item: { answer: "yes", index } });
      else line("acts", at, [stem, { x: stem.x, y: mid }, { x: left, y: mid }], { item: { answer: "yes", index } });
      if (value.item.form === "own") return { box: itemBox, titleLines: value.text.titleLines, tools: [], label: labelOf(value.text, { x: left + OWN + 8, y: mid - value.text.height / 2, width: OWN_LABEL, height: value.text.height }) };
      let edge = left + value.width;
      const beside = value.item.tools.map((name): LaidTool => {
        const room = smallToolWidth(name);
        const circle = { x: edge + 14 + (room - SMALL_TOOL) / 2, y: mid - (SMALL_TOOL + 2 + LINE) / 2, width: SMALL_TOOL, height: SMALL_TOOL };
        return { circle, name: { x: (edge += 14 + room) - room, y: circle.y + SMALL_TOOL + 2, width: room, height: LINE } };
      });
      beside.forEach(({ circle }, tool) => { const before = beside[tool - 1]?.circle; line("tool", at, [{ x: before ? before.x + SMALL_TOOL : left + value.width, y: circle.y + SMALL_TOOL / 2 }, { x: circle.x, y: circle.y + SMALL_TOOL / 2 }], { item: { answer: "yes", index }, tip: false }); });
      return { box: itemBox, titleLines: value.text.titleLines, tools: beside, label: null };
    });

    let top = deckTop;
    const railX = column.rail === null ? 0 : x + column.rail;
    const down = (to: number): FlowPoint[] => [noPort!, { x: railX, y: noPort!.y }, { x: railX, y: to }];
    const below = column.below.map((value, index): LaidItem => {
      const own = value.item.form === "own";
      const mid = top + value.height / 2;
      const itemBox = { x: right - value.width, y: own ? mid - OWN / 2 : top, width: value.width, height: own ? OWN : value.height };
      line("no", at, [...down(mid), { x: right, y: mid }], { item: { answer: "no", index } });
      const names = Math.min(96, (value.width + 8) / Math.max(1, value.item.tools.length));
      const under = value.item.tools.map((_, tool): LaidTool => {
        const centre = itemBox.x + value.width / 2 + (tool - (value.item.tools.length - 1) / 2) * names;
        const circle = { x: centre - SMALL_TOOL / 2, y: top + value.height + 16, width: SMALL_TOOL, height: SMALL_TOOL };
        line("tool", at, [{ x: centre, y: top + value.height }, { x: centre, y: circle.y }], { item: { answer: "no", index }, tip: false });
        return { circle, name: { x: centre - names / 2 + 2, y: circle.y + SMALL_TOOL + 2, width: names - 4, height: LINE } };
      });
      const leftEdge = itemBox.x - (own ? 8 + OWN_LABEL : 0);
      if (value.item.returns) line("return", at, [{ x: leftEdge, y: mid }, { x: x + column.inBelow, y: mid }, { x: x + column.inBelow, y: y + NO }, { x, y: y + NO }], { item: { answer: "no", index } });
      if (value.item.back !== null) {
        const centre = startBox.x + NODE / 2;
        bottomJumps.push({ kind: "back", step: at, item: { answer: "no", index }, from: [{ x: leftEdge, y: mid }, { x: x + column.backward!, y: mid }], to: centre, up: [{ x: centre, y: y + HALF + LABEL_OFF + startText.height + 8 }], word: value.item.back, lane: bottomLanes.take(centre, x + column.backward!) });
      }
      top += value.full + ROW_GAP;
      return { box: itemBox, titleLines: value.text.titleLines, tools: under, label: own ? labelOf(value.text, { x: leftEdge, y: mid - value.text.height / 2, width: OWN_LABEL, height: value.text.height }) : null };
    });
    let ends: LaidStep["end"] = null;
    if (step.no && column.ends) {
      if (column.asksAgain) {
        ends = { kind: "again", box: { x: right + column.stub, y: y + NO - PLUS / 2, width: PLUS, height: PLUS }, label: null };
        line("no", at, [noPort!, { x: right + column.stub, y: y + NO }], { tip: false });
      } else if (column.ends.stub === "stop" && !column.under) {
        ends = { kind: "stop", box: { x: right + column.stub, y: y + NO - STOP / 2, width: STOP, height: STOP }, label: { x: right + column.endOff, y: y + NO + STOP / 2 + 3, width: column.endLabel, height: LINE } };
        line("no", at, [noPort!, { x: right + column.stub, y: y + NO }], { tip: false });
      } else if (column.ends.stub === "stop") {
        const mid = top + STOP / 2;
        ends = { kind: "stop", box: { x: right - STOP, y: top, width: STOP, height: STOP }, label: { x: right - STOP - 8 - column.endLabel, y: mid - LINE / 2, width: column.endLabel, height: LINE } };
        line("no", at, [...down(mid), { x: right, y: mid }]);
        top += STOP + ROW_GAP;
      }
    }
    if (column.below.length) deckBottom = Math.max(deckBottom, top - ROW_GAP);
    if (step.no && "to" in step.no.end) {
      const { to, word } = step.no.end;
      const into = xs[to]! + sized[to]!.inJump;
      bottomJumps.push({ kind: "no", step: at, item: null, from: down(0).slice(0, 2), to: into, up: [{ x: into, y: y + NO }, { x: xs[to]!, y: y + NO }], word, lane: bottomLanes.take(railX, into) });
    }
    const wait = waits[at];
    return {
      box, titleLines: column.text.titleLines, yesPort, noPort, tools, above, below, end: ends,
      label: column.label ? labelOf(column.text, { x: x + (column.width - column.label) / 2, y: y + HALF + LABEL_OFF, width: column.label, height: column.text.height }) : null,
      noWord: step.no ? { x: right + 9, y: y + NO - 19, width: column.word, height: 16 } : null,
      waiting: wait ? { ...wait, y: y - 43 } : null,
    };
  });

  for (const jump of topJumps) {
    const laneY = topLaneY(jump.lane);
    const [target, from] = [jump.step < 0 ? input.start.to!.to : steps[jump.step]!.yes!.to, jump.step < 0 ? { x: startBox.x + NODE, y } : laid[jump.step]!.yesPort!];
    const into = y - (target === end ? 12 : NO);
    line("yes", jump.step, [from, { x: jump.from, y: from.y }, { x: jump.from, y: laneY }, { x: jump.to, y: laneY }, { x: jump.to, y: into }, { x: targetX(target), y: into }]);
  }
  const laneY = (lane: number) => deckBottom + 32 + lane * LANE;
  for (const jump of bottomJumps) {
    const last = jump.from.at(-1)!;
    line(jump.kind, jump.step, [...jump.from, { x: last.x, y: laneY(jump.lane) }, { x: jump.to, y: laneY(jump.lane) }, ...jump.up], { item: jump.item });
  }
  const upright = lines.flatMap(({ points, curved }) => curved ? [] : points.slice(1).flatMap((point, index) => point.x === points[index]!.x ? [{ x: point.x, from: Math.min(point.y, points[index]!.y), to: Math.max(point.y, points[index]!.y) }] : []));
  const words = [
    ...topJumps.map((jump) => ({ kind: "yes" as const, step: jump.step, from: jump.from, to: jump.to, y: topLaneY(jump.lane), text: jump.word })),
    ...bottomJumps.map((jump) => ({ kind: jump.kind, step: jump.step, from: jump.from.at(-1)!.x, to: jump.to, y: laneY(jump.lane), text: jump.word })),
  ].flatMap(({ from, to, y: at, text, kind, step }): FlowWord[] => {
    const box = wordOn(from, to, at, Math.min(220, Math.ceil(textWidth(text, LINE_SIZE)) + 4), upright);
    return box ? [{ box, text, kind, step }] : [];
  });

  return {
    width, height: Math.max(deckBottom, bottomLanes.count() ? laneY(bottomLanes.count() - 1) : 0) + MARGIN + 4,
    zones: zones.map((zone) => ({ x: zone.x, y: zoneTop, width: zone.right - zone.x, height: zoneBottom - zoneTop })),
    start: {
      box: { ...startBox, y: y - HALF, height: NODE }, port: input.start.to ? { x: startBox.x + NODE, y } : null,
      label: { box: { x: startBox.x - startSide, y: y + HALF + LABEL_OFF, width: LABEL, height: startText.height }, titleLines: startText.titleLines, lineLines: startText.lineLines },
    },
    steps: laid,
    done: { box: { x: doneX, y: y - DONE / 2, width: DONE, height: DONE }, label: { box: { x: doneX + DONE / 2 - 42, y: y + DONE / 2 + LABEL_OFF, width: 84, height: doneText.height }, titleLines: doneText.titleLines, lineLines: doneText.lineLines } },
    lines, words,
  };
}

/** Lanes that jumps share where they do not meet. */
function laneBook() {
  const taken: { from: number; to: number }[][] = [];
  return {
    count: () => taken.length,
    take: (a: number, b: number): number => {
      const span = { from: Math.min(a, b) - 12, to: Math.max(a, b) + 12 };
      const free = taken.findIndex((lane) => lane.every((other) => span.to < other.from || other.to < span.from));
      if (free >= 0) { taken[free]!.push(span); return free; }
      taken.push([span]);
      return taken.length - 1;
    },
  };
}

/** Room for a word on a lane, as near to where the way begins as other lines
    let it; null where there is none. */
function wordOn(from: number, to: number, y: number, width: number, upright: readonly Readonly<{ x: number; from: number; to: number }>[]): FlowBox | null {
  const box = { y: y - 20, width, height: 16 };
  const crossing = upright.filter((line) => line.from < box.y + box.height && line.to > box.y).map((line) => line.x);
  const direction = Math.sign(to - from) || 1;
  const fits = (near: number) => {
    const [low, high] = direction > 0 ? [near, near + width] : [near - width, near];
    return low >= Math.min(from, to) + 6 && high <= Math.max(from, to) - 6 && crossing.every((x) => x < low - 5 || x > high + 5) ? { ...box, x: low } : null;
  };
  for (const near of [from, ...crossing.filter((x) => (x - from) * direction > 0).sort((a, b) => (a - b) * direction)]) {
    const found = fits(near + direction * 10);
    if (found) return found;
  }
  return null;
}

const at = (value: number) => Math.round(value * 10) / 10;
const CORNER = 14;

/** A line as it is drawn, its corners rounded, ending where its tip begins. */
export function linePath(line: Pick<FlowLine, "points" | "curved" | "tip">): string {
  const points = [...line.points];
  const last = points.at(-1)!;
  const before = line.curved && line.tip ? { x: last.x - 1, y: last.y } : points.at(-2)!;
  if (line.tip) points[points.length - 1] = { x: last.x - Math.sign(last.x - before.x) * 9, y: last.y - Math.sign(last.y - before.y) * 9 };
  const [first] = points as [FlowPoint];
  if (line.curved) {
    const [, a, b, end] = points as [FlowPoint, FlowPoint, FlowPoint, FlowPoint];
    return `M${at(first.x)} ${at(first.y)}C${at(a.x)} ${at(a.y)} ${at(b.x)} ${at(b.y)} ${at(end.x)} ${at(end.y)}`;
  }
  let path = `M${at(first.x)} ${at(first.y)}`;
  for (let index = 1; index < points.length; index += 1) {
    const [from, corner, to] = [points[index - 1]!, points[index]!, points[index + 1]];
    if (!to) { path += `L${at(corner.x)} ${at(corner.y)}`; break; }
    const [lengthIn, lengthOut] = [Math.abs(corner.x - from.x) + Math.abs(corner.y - from.y), Math.abs(to.x - corner.x) + Math.abs(to.y - corner.y)];
    const round = Math.min(CORNER, lengthIn / 2, lengthOut / 2);
    const [enter, leave] = [toward(corner, from, round), toward(corner, to, round)];
    path += `L${at(enter.x)} ${at(enter.y)}Q${at(corner.x)} ${at(corner.y)} ${at(leave.x)} ${at(leave.y)}`;
  }
  return path;
}

function toward(from: FlowPoint, to: FlowPoint, by: number): FlowPoint {
  return { x: from.x + Math.sign(to.x - from.x) * by, y: from.y + Math.sign(to.y - from.y) * by };
}

/** The arrow head at a line's end. */
export function tipPath({ points, curved }: Pick<FlowLine, "points" | "curved">): string {
  const end = points.at(-1)!;
  const before = curved ? { x: end.x - 1, y: end.y } : points.at(-2)!;
  const [x, y] = [Math.sign(end.x - before.x), Math.sign(end.y - before.y)];
  return `M${at(end.x - x * 10 - y * 6)} ${at(end.y - y * 10 - x * 6)}L${at(end.x)} ${at(end.y)}L${at(end.x - x * 10 + y * 6)} ${at(end.y - y * 10 + x * 6)}z`;
}
