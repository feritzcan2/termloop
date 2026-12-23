import type { FlowLane, FlowStop } from "./flow-path.js";

/** Where everything on the flow goes: one line per lane, top to bottom, and
    the steps left to right. Every step has columns of its own, so nothing on
    one lane is ever above or below something it could touch. All numbers are
    units of 1/14 rem, so the drawing grows with the text in it. */

export const FLOW_UNITS_PER_REM = 14;

export type FlowBox = Readonly<{ x: number; y: number; width: number; height: number }>;
export type FlowPoint = Readonly<{ x: number; y: number }>;

/** What a step needs room for. Its texts are set in the lines counted here. */
export type FlowContent = Readonly<{
  title: string;
  /** Said in the card's lower half; for a merge, beside its curve. */
  notes: readonly string[];
  /** Below a card: what happens on a no. */
  no: Readonly<{ lines: readonly string[]; back: boolean }> | null;
  /** The changes under it, and whether a link to more follows. */
  rows: readonly Readonly<{ label: string; text: string }>[];
  more: boolean;
  /** A row of plain numbers beside a curve. */
  chips: boolean;
  /** The lines each release pull request beside a curve carries. */
  releases: readonly number[];
  /** A proposal's word above the title. */
  marked: boolean;
}>;

export type FlowItem = Pick<FlowStop, "id" | "kind" | "lane" | "from" | "via"> & FlowContent;

export type FlowCard = Readonly<{
  kind: "card"; id: string; box: FlowBox;
  /** Too narrow for the mark beside the title. */
  compact: boolean;
  titleLines: number;
  noteLines: readonly number[];
  rowLines: readonly number[];
  no: Readonly<{ box: FlowBox; lineCounts: readonly number[]; down: number; up: number | null }> | null;
  rows: FlowBox | null;
}>;
export type FlowMerge = Readonly<{ kind: "merge"; id: string; node: FlowPoint; beside: FlowBox; titleLines: number; noteLines: readonly number[]; rowLines: readonly number[] }>;
export type FlowPlace = FlowCard | FlowMerge;

/** A stretch of the way, coloured as the lane it leaves. */
export type FlowLine = Readonly<{
  /** The step it leads out of; -1 for the start. */
  after: number;
  lane: number;
  dotted: boolean;
  from: FlowPoint;
  to: FlowPoint;
}>;

export type FlowLayout = Readonly<{
  width: number;
  height: number;
  /** `x` is where a lane's name starts, `line` where its line does. */
  lanes: readonly Readonly<{ y: number; x: number; line: number }>[];
  places: readonly FlowPlace[];
  lines: readonly FlowLine[];
  /** Behind each step: where the next one could be added. */
  gaps: readonly FlowPoint[];
  done: FlowPoint;
}>;

const NAMES_WIDTH = 112;
const LEAD = 18;
/** What gives way, all at once, where there is little room: from the least
    to the most that a card, the way between two steps, a curve and the words
    beside it take. */
const CARD = [144, 220] as const;
const GAP = [36, 40] as const;
const CURVE = [58, 84] as const;
const BESIDE = [156, 208] as const;
/** Where the least does not fit either, the flow scrolls at this size. */
const SCROLLING = .7;
const NODE_RADIUS = 6;
export const DONE_RADIUS = 18;
const DONE_ROOM = 58;
/** A curve bends away before anything beside it starts. */
const BESIDE_INSET = 14;
const BESIDE_TOP = 14;
const COMPACT_BELOW = 184;

const CARD_ABOVE = 28;
const CARD_SMALLEST = 56;
const PADDING = 11;
const LINE = 18;
const NO_ARROW = 34;
const BOX_PADDING = 8;
const ROW_HEIGHT = 28;
/** What a row takes beside its text: its edges and the dot. */
const ROW_FRAME = 33;
const ROW_GAP = 6;
const LANE_ABOVE = 40;
const SECOND_ABOVE = 26;
const LANE_BELOW = 22;
const LANE_SMALLEST = 34;
const RELEASE = { head: 42, foot: 10 } as const;

const NARROW = new Set("iljtfrI.,:;'|!()[] ");
const WIDE = new Set("mwMW@%&");

/** A cautious guess, never less than what a system font takes. */
function textWidth(text: string, size: number): number {
  let width = 0;
  for (const char of text) {
    width += NARROW.has(char) ? .34 : WIDE.has(char) ? .93 : char >= "A" && char <= "Z" ? .69 : char <= "\u024f" ? .57 : 1.05;
  }
  return width * size;
}

/** How many lines a text gets, `most` at the most. */
function textLines(text: string, width: number, size: number, most: number): number {
  let lines = 1;
  let taken = 0;
  for (const word of text.split(" ")) {
    const needs = textWidth(word, size);
    const before = taken ? taken + textWidth(" ", size) : 0;
    if (before + needs <= width) { taken = before + needs; continue; }
    if (taken) lines += 1;
    lines += Math.ceil(needs / width) - 1;
    taken = needs % width;
  }
  return Math.min(lines, most);
}

const sum = (values: readonly number[]) => values.reduce((total, value) => total + value, 0);

type Sized = Readonly<{ rowLines: readonly number[]; rowsHeight: number; titleLines: number; noteLines: readonly number[]; height: number; noLines: readonly number[]; noHeight: number; hangs: number }>;

/** The lines each change's state gets, and what the rows take in all. */
function sizeRows(item: FlowItem, width: number): Pick<Sized, "rowLines" | "rowsHeight"> {
  const rowLines = item.rows.map((row) => textLines(`${row.label}  ${row.text}`, width - ROW_FRAME, 12, 3));
  return { rowLines, rowsHeight: sum(rowLines.map((lines) => ROW_HEIGHT + (lines - 1) * LINE + ROW_GAP)) + (item.more ? ROW_HEIGHT + ROW_GAP : 0) };
}

function sizeCard(item: FlowItem, width: number): Sized {
  const inner = width - 2 * PADDING - 2;
  const titleLines = textLines(item.title, width < COMPACT_BELOW ? inner : inner - 40, 13, 3);
  const noteLines = item.notes.map((note) => textLines(note, inner, 12, 2));
  const height = Math.max(CARD_SMALLEST, 2 * PADDING - 2 + (item.marked ? LINE : 0) + (titleLines + 1) * LINE)
    + (noteLines.length ? 13 + sum(noteLines) * LINE : 0);
  const noLines = item.no?.lines.map((line) => textLines(line, inner, 12, 2)) ?? [];
  const noHeight = item.no ? 2 * BOX_PADDING + sum(noLines) * LINE : 0;
  const rows = sizeRows(item, width);
  return { ...rows, titleLines, noteLines, height, noLines, noHeight, hangs: height - CARD_ABOVE + (item.no ? NO_ARROW + noHeight : 0) + rows.rowsHeight };
}

function sizeBeside(item: FlowItem, width: number): Sized {
  const titleLines = textLines(item.title, width, 13, 3);
  const noteLines = item.notes.map((note) => textLines(note, width, 12, 2));
  const rows = sizeRows(item, width);
  const height = (item.marked ? LINE : 0) + (titleLines + sum(noteLines)) * LINE
    + sum(item.releases.map((lines) => RELEASE.head + lines * LINE + RELEASE.foot + ROW_GAP))
    + (item.chips ? ROW_HEIGHT + ROW_GAP : 0) + rows.rowsHeight;
  return { ...rows, titleLines, noteLines, height, noLines: [], noHeight: 0, hangs: BESIDE_TOP + height };
}

const STEPS = 19;

const grown = ([least, most]: readonly [number, number], by: number) => Math.round(least + (most - least) * by);

/** `room` is the width to fit into, or null while it is not known. */
export function flowLayout(items: readonly FlowItem[], lanes: readonly Pick<FlowLane, "kind">[], room: number | null): FlowLayout {
  if (room !== null) {
    for (let step = STEPS; step >= 0; step -= 1) {
      const fits = arrange(items, lanes, step / STEPS);
      if (fits.width <= room) return fits;
    }
  }
  return arrange(items, lanes, SCROLLING);
}

function arrange(items: readonly FlowItem[], lanes: readonly Pick<FlowLane, "kind">[], size: number): FlowLayout {
  const [cardWidth, step, curve, besideWidth] = [grown(CARD, size), grown(GAP, size), grown(CURVE, size), grown(BESIDE, size)];
  const sizes = items.map((item) => item.kind === "card" ? sizeCard(item, cardWidth) : sizeBeside(item, besideWidth));

  // Heights first: a lane is as high as the most that hangs from it. What
  // waits for a merge stands on the lane it has to leave.
  const below = lanes.map((lane, index) => Math.max(LANE_SMALLEST, index === (items.at(-1)?.lane ?? 0) ? DONE_ROOM : 0,
    ...items.map((item, at) => (item.kind === "card" ? item.lane : item.via ?? item.from) === index ? sizes[at]!.hangs : 0)));
  const ys: number[] = [];
  let bottom = 0;
  lanes.forEach((lane, index) => {
    ys.push(bottom + LANE_ABOVE + (lane.kind === "second" ? SECOND_ABOVE : 0));
    bottom = ys[index]! + below[index]! + LANE_BELOW;
  });

  // Then left to right. `used` is how far right each lane is taken.
  const used = lanes.map(() => NAMES_WIDTH);
  const starts = lanes.map(() => NAMES_WIDTH);
  const lines: FlowLine[] = [];
  const gaps: FlowPoint[] = [];
  let x = NAMES_WIDTH;
  const claim = (lane: number, to: number) => { used[lane] = Math.max(used[lane]!, to); };
  const straight = (after: number, lane: number, to: number) => { lines.push({ after, lane, dotted: false, from: { x, y: ys[lane]! }, to: { x: to, y: ys[lane]! } }); x = to; };
  /** To another lane, right of everything on the lanes it passes. */
  const bend = (after: number, from: number, to: number, dotted: boolean, gap: number) => {
    const passed = used.filter((_, lane) => lane >= Math.min(from, to) && lane <= Math.max(from, to) && lane !== from);
    straight(after, from, Math.max(x + gap, used[from]! + 8, ...passed.map((taken) => taken + 8)));
    lines.push({ after, lane: dotted ? to : from, dotted, from: { x, y: ys[from]! }, to: { x: x + curve, y: ys[to]! } });
    x += curve;
    if (lanes[to]!.kind === "second") {
      starts[to] = x;
      claim(to, x);
    }
  };

  const places = items.map((item, index): FlowPlace => {
    const after = index - 1;
    const gap = index ? step : LEAD;
    if (index) gaps.push({ x: x + step / 2, y: ys[item.from]! });
    const size = sizes[index]!;
    if (item.kind === "merge") {
      let from = item.from;
      if (item.via !== null) {
        bend(after, from, item.via, true, gap);
        from = item.via;
        bend(after, from, item.lane, false, LEAD);
      } else if (from !== item.lane) bend(after, from, item.lane, false, gap);
      else straight(after, from, Math.max(x + gap, used[from]! + 8) + NODE_RADIUS);
      const node = { x, y: ys[item.lane]! };
      const beside: FlowBox = { x: from === item.lane ? x - NODE_RADIUS : x - BESIDE_INSET, y: ys[from]! + BESIDE_TOP, width: besideWidth, height: size.height };
      claim(from, beside.x + beside.width);
      x += NODE_RADIUS;
      claim(item.lane, x);
      return { kind: "merge", id: item.id, node, beside, titleLines: size.titleLines, noteLines: size.noteLines, rowLines: size.rowLines };
    }
    if (item.from !== item.lane) { bend(after, item.from, item.lane, true, gap); straight(after, item.lane, x + LEAD); }
    else straight(after, item.lane, Math.max(x + gap, index ? used[item.lane]! + 8 : 0));
    const box: FlowBox = { x, y: ys[item.lane]! - CARD_ABOVE, width: cardWidth, height: size.height };
    x += cardWidth;
    claim(item.lane, x);
    const edge = box.y + box.height;
    const noBox = item.no ? { x: box.x, y: edge + NO_ARROW, width: cardWidth, height: size.noHeight } : null;
    return {
      kind: "card", id: item.id, box, compact: cardWidth < COMPACT_BELOW, titleLines: size.titleLines, noteLines: size.noteLines, rowLines: size.rowLines,
      no: noBox && { box: noBox, lineCounts: size.noLines, down: box.x + (cardWidth < COMPACT_BELOW ? 18 : 26), up: item.no!.back ? box.x + cardWidth - 20 : null },
      rows: size.rowsHeight ? { x: box.x, y: (noBox ? noBox.y + noBox.height : edge) + ROW_GAP, width: cardWidth, height: size.rowsHeight - ROW_GAP } : null,
    };
  });

  const last = items.at(-1)?.lane ?? 0;
  if (items.length) gaps.push({ x: x + step / 2, y: ys[last]! });
  straight(items.length - 1, last, Math.max(x + step, used[last]! + 8));
  const done = { x: x + DONE_RADIUS, y: ys[last]! };
  return {
    width: Math.max(done.x + DONE_RADIUS, ...used) + 6, height: bottom, places, lines, gaps, done,
    lanes: lanes.map((lane, index) => lane.kind === "second" ? { y: ys[index]!, x: starts[index]!, line: starts[index]! } : { y: ys[index]!, x: 0, line: NAMES_WIDTH }),
  };
}

const at = (value: number) => Math.round(value * 10) / 10;

export function linePath({ from, to }: Pick<FlowLine, "from" | "to">): string {
  if (from.y === to.y) return `M${at(from.x)} ${at(from.y)}H${at(to.x)}`;
  const lean = (to.x - from.x) * .62;
  return `M${at(from.x)} ${at(from.y)}C${at(from.x + lean)} ${at(from.y)} ${at(to.x - lean)} ${at(to.y)} ${at(to.x)} ${at(to.y)}`;
}
