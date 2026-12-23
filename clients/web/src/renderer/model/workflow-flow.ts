import type { FlowLane, FlowStop } from "./flow-path.js";

/** Where everything on the flow goes: one line per lane, top to bottom, and
    the steps left to right in the order they happen. What follows an answer
    stands right of the point where it is given. Every step has columns of its
    own, so nothing on one lane is ever above or below something it could
    touch. All numbers are units of 1/14 rem, so the drawing grows with the
    text in it. */

export const FLOW_UNITS_PER_REM = 14;

export type FlowBox = Readonly<{ x: number; y: number; width: number; height: number }>;
export type FlowPoint = Readonly<{ x: number; y: number }>;

/** Something done beside the way: it hangs from the line, which runs on. */
export type FlowSide = Readonly<{ title: string; detail: string; marked: boolean }>;

/** What a step needs room for. Its texts are set in the lines counted here. */
export type FlowContent = Readonly<{
  title: string;
  /** How many changes stand here, in words, and the single lines below. */
  counts: readonly string[];
  rows: number;
  no: Readonly<{ label: string; /** The question is asked again after it. */ back: boolean }> | null;
  yesActions: readonly FlowSide[];
  noActions: readonly FlowSide[];
  /** Where a yes leads that does not simply go on. */
  jump: string | null;
  /** The pull requests that bring changes over a merge together. */
  releases: readonly Readonly<{ title: string; detail: string }>[];
  /** On the later pull request a merge passes: whether it is the same change. */
  check: string | null;
  /** A proposal's word above the title. */
  marked: boolean;
}>;

export type FlowItem = Pick<FlowStop, "id" | "kind" | "lane" | "from" | "via"> & FlowContent;

export type FlowHung = Readonly<{ box: FlowBox; titleLines: number; detailLines: number }>;
/** What hangs from the line, one below the other on one stem. */
export type FlowHang = Readonly<{ stem: number; from: number; to: number; sides: readonly FlowHung[]; jump: Readonly<{ box: FlowBox; lines: number }> | null }>;
/** The way of a no: a loop back up at `up`, or a turn to its label. */
export type FlowNo = Readonly<{ box: FlowBox; lines: number; down: number; from: number; up: number | null; bottom: number; hang: FlowHang | null }>;

export type FlowCard = Readonly<{
  kind: "card"; id: string; box: FlowBox;
  /** Too narrow for the mark beside the title. */
  compact: boolean;
  titleLines: number;
  no: FlowNo | null;
  yes: FlowHang | null;
}>;
/** A station: the point where a change comes onto its lane, and its name. */
export type FlowMerge = Readonly<{ kind: "merge"; id: string; node: FlowPoint; label: FlowBox; titleLines: number; /** Beside the way to it. */ wait: FlowBox | null; check: FlowCard | null; no: FlowNo | null; yes: FlowHang | null }>;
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

const NAMES_WIDTH = 106;
/** What gives way, all at once, where there is little room: from the least
    to the most each takes. */
const SIZES = {
  lead: [10, 20], card: [144, 216], check: [144, 176], gap: [32, 40], curve: [42, 88],
  /** The text of what hangs from the line, a station's name, and what stands
      beside a curve. */
  side: [98, 168], label: [150, 180], wait: [110, 176],
} as const;
/** Where the least does not fit either, the flow scrolls at this size. */
const SCROLLING = .35;
const COMPACT_BELOW = 184;

export const DONE_RADIUS = 13;
const DONE_BELOW = 54;
export const NODE_RADIUS = 7;
const PLUS = 12;

const CARD_ABOVE = 28;
const CARD_SMALLEST = 56;
const PADDING = 11;
const FOOT = 13;
const LINE = 18;
const COUNT_GAP = 10;

const TILE = 26;
const TILE_TOP = 5;
const SIDE_TEXT = TILE / 2 + 8;
const SIDE_SMALLEST = 36;
const SIDE_GAP = 6;
const STEM = 12;
const TURN_TEXT = 16;
const NO_INSET = 16;
const NO_TOP = 7;
const LOOP_FOOT = 5;

const LABEL_OFF = 10;
/** A station's name ends a little right of its mark. */
const LABEL_PAST = 5;
const WAIT_OFF = 8;
const RELEASE_GAP = 4;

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

/** The lines that words side by side take. */
function countLines(counts: readonly string[], width: number): number {
  let lines = counts.length ? 1 : 0;
  let taken = 0;
  for (const count of counts) {
    // Some of them are set a little heavier.
    const needs = textWidth(count, 12) * 1.08;
    if (taken && taken + COUNT_GAP + needs > width) { lines += 1; taken = needs; } else taken += (taken ? COUNT_GAP : 0) + needs;
  }
  return lines;
}

type SizedCard = Readonly<{ width: number; compact: boolean; titleLines: number; height: number }>;

function sizeCard(item: Pick<FlowItem, "title" | "counts" | "rows" | "marked">, width: number): SizedCard {
  const inner = width - 2 * PADDING - 2;
  const compact = width < COMPACT_BELOW;
  const titleLines = textLines(item.title, compact ? inner : inner - 40, 13, 3);
  const height = Math.max(CARD_SMALLEST, 2 * PADDING - 2 + (item.marked ? LINE : 0) + (titleLines + 1) * LINE)
    + (item.counts.length ? FOOT + (countLines(item.counts, inner) + item.rows) * LINE : 0);
  return { width, compact, titleLines, height };
}

type SizedHang = Readonly<{ width: number; sides: readonly Readonly<{ titleLines: number; detailLines: number; height: number }>[]; jump: Readonly<{ text: number; lines: number }> | null; height: number }>;

/** `most` is the room for the text of each. */
function sizeHang(items: readonly FlowSide[], jump: string | null, most: number): SizedHang | null {
  if (!items.length && jump === null) return null;
  const text = Math.min(most, Math.ceil(Math.max(jump === null ? 0 : textWidth(jump, 12), ...items.flatMap(({ title, detail }) => [textWidth(title, 12), textWidth(detail, 12)]))) + 4);
  const sides = items.map((side) => {
    const [titleLines, detailLines] = [textLines(side.title, text, 12, 3), textLines(side.detail, text, 12, 3)];
    return { titleLines, detailLines, height: Math.max(SIDE_SMALLEST, (titleLines + detailLines + (side.marked ? 1 : 0)) * LINE) };
  });
  const turn = jump === null ? null : { text, lines: textLines(jump, text, 12, 3) };
  const heights = [...sides.map((side) => side.height), ...turn ? [turn.lines * LINE] : []];
  return { width: SIDE_TEXT + text, sides, jump: turn, height: sum(heights) + (heights.length - 1) * SIDE_GAP };
}

type SizedNo = Readonly<{ lines: number; width: number; back: boolean; /** Down to its end, without what hangs from it. */ height: number; hang: SizedHang | null; full: number }>;

/** What the label of a no is set after. */
const NO_WORD = "no ";

/** Under something `width` wide. */
function sizeNo(no: FlowItem["no"], actions: readonly FlowSide[], width: number): SizedNo | null {
  if (!no) return null;
  const inner = no.back ? width - 2 * NO_INSET - 20 : width - NO_INSET - TURN_TEXT;
  const lines = textLines(NO_WORD + no.label, inner, 12, 3);
  const height = NO_TOP + lines * LINE + (no.back ? LOOP_FOOT : 0);
  const hang = sizeHang(actions, null, width - NO_INSET - (no.back ? 8 : 0) - SIDE_TEXT);
  return { lines, width: no.back ? inner : Math.min(inner, Math.ceil(textWidth(NO_WORD + no.label, 12)) + 4), back: no.back, height, hang, full: height + (hang ? STEM + hang.height : 0) };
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
  const wide = Object.fromEntries(Object.entries(SIZES).map(([key, range]) => [key, grown(range, size)])) as Record<keyof typeof SIZES, number>;
  const sized = items.map((item) => {
    const merge = item.kind === "merge";
    const via = item.via !== null && item.check !== null;
    // On a later pull request the no is the comparison's.
    const [standing, own] = [via ? { ...item, title: item.check!, marked: false } : item, merge && !via];
    const card = merge && !via ? null : sizeCard(standing, via ? wide.check : wide.card);
    const no = sizeNo(item.no, item.noActions, card?.width ?? wide.side + NO_INSET + TURN_TEXT);
    const label = merge ? Math.min(wide.label, Math.ceil(textWidth(item.title, 13)) + 6) : 0;
    const titleLines = merge ? textLines(item.title, label, 13, 3) : 0;
    const releases = merge && item.via === null ? item.releases.map((release) => LINE * (1 + textLines(release.detail, wide.wait, 12, 2))) : [];
    const waiting = own && item.counts.length ? countLines(item.counts, wide.wait) * LINE : 0;
    const wait = releases.length || waiting ? waiting + sum(releases) + (releases.length - (waiting ? 0 : 1)) * RELEASE_GAP : 0;
    return { card, no, own, label, titleLines, labelHeight: (titleLines + (item.marked ? 1 : 0)) * LINE, wait, yes: sizeHang(item.yesActions, item.jump, wide.side) };
  });

  // Heights first: how far everything on a lane reaches above and below it.
  const above = lanes.map((): number => LINE);
  const below = lanes.map((lane): number => lane.kind === "branch" ? PLUS : LINE);
  const reach = (lane: number, up: number, down: number) => { above[lane] = Math.max(above[lane]!, up); below[lane] = Math.max(below[lane]!, down); };
  reach(items.at(-1)?.lane ?? 0, 0, DONE_BELOW);
  items.forEach((item, index) => {
    const { card, no, own, labelHeight, wait, yes } = sized[index]!;
    if (yes) reach(item.lane, 0, STEM + yes.height);
    if (card) reach(item.kind === "merge" ? item.via! : item.lane, CARD_ABOVE + 4, card.height - CARD_ABOVE + (no?.full ?? 0));
    if (item.kind === "card") return;
    if (own && no) reach(item.lane, 0, NODE_RADIUS + no.full);
    const rises = (item.via ?? item.from) > item.lane;
    reach(item.lane, rises ? LABEL_OFF + labelHeight : 0, rises ? 0 : LABEL_OFF + labelHeight);
    if (wait) { if (item.from === item.lane) reach(item.lane, PLUS + 2 + wait, 0); else reach(item.from, 0, WAIT_OFF + wait); }
  });
  const ys: number[] = [];
  let bottom = 0;
  lanes.forEach((lane, index) => {
    ys.push(bottom + above[index]! + (lane.kind === "second" ? LINE + 6 : 0) + (index ? 12 : 10));
    bottom = ys[index]! + below[index]! + 10;
  });

  // Then left to right. `used` is how far right each lane is taken, `ready`
  // where the next thing may start.
  const used = lanes.map(() => NAMES_WIDTH);
  const starts = lanes.map(() => NAMES_WIDTH);
  const lines: FlowLine[] = [];
  const gaps: FlowPoint[] = [];
  let x = NAMES_WIDTH;
  let ready = x + wide.lead;
  const claim = (lane: number, to: number) => { used[lane] = Math.max(used[lane]!, to); };
  const straight = (after: number, lane: number, to: number) => { lines.push({ after, lane, dotted: false, from: { x, y: ys[lane]! }, to: { x: to, y: ys[lane]! } }); x = to; };
  /** To another lane, right of everything on the lanes it passes, and not
      ending before `least`. */
  const bend = (after: number, from: number, to: number, dotted: boolean, least = 0) => {
    const passed = lanes.flatMap((_, lane) => lane >= Math.min(from, to) && lane <= Math.max(from, to) ? [lane] : []);
    straight(after, from, Math.max(ready, least - wide.curve, ...passed.map((lane) => used[lane]! + 8)));
    lines.push({ after, lane: dotted ? to : from, dotted, from: { x, y: ys[from]! }, to: { x: x + wide.curve, y: ys[to]! } });
    x += wide.curve;
    for (const lane of passed) claim(lane, x);
    if (lanes[to]!.kind === "second") starts[to] = x;
    ready = x + wide.lead;
  };

  const hangAt = (size: SizedHang, stem: number, from: number, top: number): FlowHang => {
    let y = top;
    const sides = size.sides.map((side): FlowHung => {
      const box = { x: stem - TILE / 2, y, width: TILE / 2 + size.width, height: side.height };
      y += side.height + SIDE_GAP;
      return { box, titleLines: side.titleLines, detailLines: side.detailLines };
    });
    const jump = size.jump && { box: { x: stem + TURN_TEXT, y, width: size.jump.text, height: size.jump.lines * LINE }, lines: size.jump.lines };
    return { stem, from: from + 1.5, to: jump ? jump.box.y + LINE / 2 : sides.at(-1)!.box.y + TILE_TOP, sides, jump };
  };
  /** Down from `from`, at `down`. */
  const noAt = (size: SizedNo, down: number, from: number, up: number | null): FlowNo => {
    const box = { x: down + (size.back ? 10 : TURN_TEXT), y: from + NO_TOP, width: size.width, height: size.lines * LINE };
    const end = from + size.height;
    return { box, lines: size.lines, down, from, up, bottom: end, hang: size.hang && hangAt(size.hang, down + (size.back ? 8 : 0), size.back ? end : box.y + LINE / 2, end + STEM) };
  };
  /** What a yes also does, then room for the +. */
  const leave = (lane: number, hang: SizedHang | null, stem: number): FlowHang | null => {
    const placed = hang && hangAt(hang, stem, ys[lane]!, ys[lane]! + STEM);
    if (hang) claim(lane, stem + hang.width);
    const plus = hang ? used[lane]! + 8 + PLUS : Math.max(x + wide.gap / 2, used[lane]! + PLUS + 4);
    gaps.push({ x: plus, y: ys[lane]! });
    claim(lane, plus + PLUS);
    ready = Math.max(x + wide.gap, plus + PLUS + 4);
    return placed;
  };
  const cardAt = (id: string, lane: number, size: SizedCard, no: SizedNo | null): Omit<FlowCard, "yes"> => {
    const box: FlowBox = { x, y: ys[lane]! - CARD_ABOVE, width: size.width, height: size.height };
    x += size.width;
    claim(lane, x);
    ready = x + wide.lead;
    return { kind: "card", id, box, compact: size.compact, titleLines: size.titleLines, no: no && noAt(no, box.x + NO_INSET, box.y + box.height, no.back ? x - NO_INSET : null) };
  };

  const places = items.map((item, index): FlowPlace => {
    const after = index - 1;
    const { card, no, own, label, titleLines, labelHeight, wait, yes } = sized[index]!;
    if (item.kind === "card") {
      if (item.from !== item.lane) bend(after, item.from, item.lane, true);
      straight(after, item.lane, index ? Math.max(ready, used[item.lane]! + 4) : ready);
      const placed = cardAt(item.id, item.lane, card!, no);
      return { ...placed, yes: leave(item.lane, yes, x + 12 + TILE / 2) };
    }
    let from = item.from;
    let check: FlowCard | null = null;
    if (item.via !== null) {
      bend(after, from, item.via, true);
      from = item.via;
      if (card) {
        straight(after, from, ready);
        check = { ...cardAt(item.id, from, card, no), yes: null };
      }
    }
    // Its name ends at its mark, so it needs the lane free before it.
    const rises = from > item.lane;
    const past = own && no && !rises ? -NODE_RADIUS - 9 : LABEL_PAST;
    const named = used[item.lane]! + 8 + label - past;
    if (from !== item.lane) bend(after, from, item.lane, false, named);
    else straight(after, from, Math.max(ready + NODE_RADIUS, named, wait ? used[from]! + 8 + wide.wait + 16 : 0));
    const node = { x, y: ys[item.lane]! };
    const labelBox = { x: x + past - label, y: rises ? node.y - LABEL_OFF - labelHeight : node.y + LABEL_OFF, width: label, height: labelHeight };
    let waitBox: FlowBox | null = null;
    if (wait && item.from === item.lane) waitBox = { x: x - 16 - wide.wait, y: node.y - PLUS - 2 - wait, width: wide.wait, height: wait };
    else if (wait) {
      // Beside the upper half of the curve, where that is long enough.
      const half = (node.y - ys[item.from]!) / 2;
      waitBox = { x: item.via === null && half > WAIT_OFF + wait ? x - wide.curve / 2 + 8 : x - 12, y: ys[item.from]! + WAIT_OFF, width: wide.wait, height: wait };
      claim(item.from, waitBox.x + waitBox.width);
    }
    // Down from the mark, or beside it where the way itself comes from below.
    const ownNo = own && no ? noAt(no, rises ? x + NODE_RADIUS + 9 + TILE / 2 : x, node.y + NODE_RADIUS, null) : null;
    x += NODE_RADIUS;
    claim(item.lane, x);
    if (ownNo) claim(item.lane, Math.max(ownNo.box.x + ownNo.box.width, ...ownNo.hang?.sides.map(({ box }) => box.x + box.width) ?? []));
    return { kind: "merge", id: item.id, node, label: labelBox, titleLines, wait: waitBox, check, no: ownNo, yes: leave(item.lane, yes, used[item.lane]! + 10 + TILE / 2) };
  });

  const last = items.at(-1)?.lane ?? 0;
  straight(items.length - 1, last, items.length ? Math.max(ready, used[last]! + 4) : x + wide.gap);
  const done = { x: x + DONE_RADIUS, y: ys[last]! };
  return {
    width: Math.max(done.x + DONE_RADIUS + 6, ...used) + 4, height: bottom, places, lines, gaps, done,
    lanes: lanes.map((lane, index) => lane.kind === "second" ? { y: ys[index]!, x: starts[index]!, line: starts[index]! } : { y: ys[index]!, x: 0, line: NAMES_WIDTH }),
  };
}

const at = (value: number) => Math.round(value * 10) / 10;

export function linePath({ from, to }: Pick<FlowLine, "from" | "to">): string {
  if (from.y === to.y) return `M${at(from.x)} ${at(from.y)}H${at(to.x)}`;
  const lean = (to.x - from.x) * .62;
  return `M${at(from.x)} ${at(from.y)}C${at(from.x + lean)} ${at(from.y)} ${at(to.x - lean)} ${at(to.y)} ${at(to.x)} ${at(to.y)}`;
}

/** Down and back up, around its label. */
function loopPath(down: number, from: number, up: number, bottom: number): string {
  return `M${at(down)} ${at(from)}V${at(bottom - 6)}Q${at(down)} ${at(bottom)} ${at(down + 6)} ${at(bottom)}H${at(up - 6)}Q${at(up)} ${at(bottom)} ${at(up)} ${at(bottom - 6)}V${at(from + 4)}m-3 3.5l3 -3.5l3 3.5`;
}

/** Down, and to the right at a text. */
function turnPath(x: number, from: number, y: number): string {
  return `M${at(x)} ${at(from)}V${at(y - 5)}Q${at(x)} ${at(y)} ${at(x + 5)} ${at(y)}H${at(x + 11)}m-3.5 -3l3.5 3l-3.5 3`;
}

export function noPath(no: FlowNo): string {
  return no.up === null ? turnPath(no.down, no.from, no.box.y + LINE / 2) : loopPath(no.down, no.from, no.up, no.bottom);
}

export function hangPath({ stem, from, to, jump }: FlowHang): string {
  return jump ? turnPath(stem, from, to) : `M${at(stem)} ${at(from)}V${at(to)}`;
}
