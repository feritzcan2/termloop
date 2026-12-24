import { lightTheme } from "../src/theme/tokens";
import { build } from "esbuild";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import { isValidElement, type ReactNode } from "react";
import { afterEach, expect, it, vi } from "vitest";

import { emptyTerminalBuffer } from "../src/presentation/terminal-buffer";
import { TerminalSessionState } from "../src/features/terminal/terminal-session-state";
import { terminalGeometry } from "../src/theme/tokens";
import { scrollSequence, supportsTerminalWheel, terminalLiveSequence } from "../src/presentation/terminal-scroll";

const require = createRequire(import.meta.url);
type Props = Record<string, any>;

afterEach(() => vi.unstubAllGlobals());

it("keeps scrolling older output after Codex pins a prompt header above the transcript", async () => {
  const state = new TerminalSessionState("mac", "pinned-header");
  const encoder = new TextEncoder();
  const height = terminalGeometry.lineHeights[1]!;
  let olderRows = 0;
  state.begin();
  state.push({ type: "replay", mouseModes: 0x104,
    bytes: encoder.encode("\x1b[?1049h\x1b[1;1HLatest answer\x1b[24;1HComposer") });
  state.push({ type: "state", state: "connected" });
  state.push({ type: "ready" });
  await state.whenIdle();
  const props = {
    buffer: state.buffer, fontSizeIndex: 1, capNotice: undefined, programScroll: true,
    onReturnToLive: vi.fn(() => {
      const sequence = terminalLiveSequence("codex", state.projection.mouseTracking, state.projection.sgrMouseEncoding);
      if (sequence === "\x1b[1;5F") olderRows = 0;
    }),
    onScrollBack: (lines: number) => {
      const sequence = scrollSequence(lines, state.projection.mouseTracking, state.projection.sgrMouseEncoding);
      // Codex 0.160.0 transcript_view.rs reserves its first row for a prompt
      // header. input.rs ignores wheel events outside the remaining body.
      for (const report of sequence.matchAll(/\x1b\[<(64|65);(\d+);(\d+)M/g)) {
        const row = Number(report[3]) - 1;
        const bodyTop = olderRows === 0 ? 0 : 1;
        if (row < bodyTop || row >= 20) continue;
        olderRows += report[1] === "64" ? 3 : -3;
        state.push({ type: "live", bytes: encoder.encode(
          `\x1b[1;1HPinned prompt\x1b[K\x1b[2;1HEarlier row ${olderRows}\x1b[K`,
        ) });
      }
    },
  };
  const harness = await terminalHarness(props);
  try {
    harness.render().onContentSizeChange();
    harness.frames();
    for (let attempt = 1; attempt <= 4; attempt += 1) {
      harness.render();
      const gesture = harness.gesture();
      gesture.onPanResponderGrant({}, finger(0));
      gesture.onPanResponderMove({}, finger(3 * height));
      gesture.onPanResponderRelease();
      await state.whenIdle();
      props.buffer = state.buffer;
      expect(olderRows).toBe(attempt * 3);
    }
    // The local frame fits the phone, but Codex is still reading its own history.
    const view = harness.render();
    view.onScroll(scrollEvent(0, 24 * height));
    harness.render();
    expect(harness.liveButton()).toBeDefined();
    harness.liveButton()!.props.onPress();
    harness.render();
    expect(props.onReturnToLive).toHaveBeenCalledTimes(1);
    expect(olderRows).toBe(0);
    expect(harness.liveButton()).toBeUndefined();
  } finally {
    state.dispose();
  }
});

it.each(["startup", "late attach"])("scrolls a mouse-tracking TUI directly after %s without native overscroll", async (attach) => {
  const state = new TerminalSessionState("mac", "touch-scroll");
  state.begin();
  const frame = "\x1b[?1049h\x1b[1;1HFirst visible answer\x1b[24;1HComposer";
  state.push({ type: "replay", bytes: new TextEncoder().encode(
    (attach === "startup" ? "\x1b[?1003;1006h" : "") + frame,
  ), ...(attach === "late attach" ? { mouseModes: 0x104 } : {}) });
  state.push({ type: "state", state: "connected" });
  state.push({ type: "ready" });
  await state.whenIdle();
  const projection = state.projection;
  const onScrollBack = vi.fn((lines: number) => scrollSequence(lines, projection.mouseTracking, projection.sgrMouseEncoding));
  const harness = await terminalHarness({
    buffer: state.buffer, fontSizeIndex: 1, capNotice: undefined, onScrollBack,
    programScroll: supportsTerminalWheel(projection.mouseTracking, projection.sgrMouseEncoding),
  });
  const height = terminalGeometry.lineHeights[1]!;
  try {
    let view = harness.render();
    expect(harness.gesture().onMoveShouldSetPanResponderCapture({}, finger(2 * height))).toBe(false);
    view.onContentSizeChange();
    harness.frames();
    view = harness.render();
    const gesture = harness.gesture();
    expect(view.scrollEnabled).toBe(false);
    expect(gesture.onMoveShouldSetPanResponderCapture({}, finger(2 * height))).toBe(true);
    expect(gesture.onMoveShouldSetPanResponderCapture({}, finger(0, 50))).toBe(false);
    expect(gesture.onMoveShouldSetPanResponderCapture({}, { ...finger(50), numberActiveTouches: 2 })).toBe(false);

    gesture.onPanResponderGrant({}, finger(0));
    gesture.onPanResponderMove({}, finger(height));
    gesture.onPanResponderMove({}, finger(height * 1.5));
    gesture.onPanResponderMove({}, finger(height * 2));
    expect(onScrollBack).not.toHaveBeenCalled();
    gesture.onPanResponderMove({}, finger(height * 3));
    gesture.onPanResponderMove({}, finger(height * 4.5));
    gesture.onPanResponderMove({}, finger(height * 6));
    gesture.onPanResponderMove({}, finger(height * 3));
    expect(onScrollBack.mock.calls).toEqual([[-1], [-1], [1]]);
    expect(onScrollBack.mock.results.map((result) => result.value)).toEqual([
      "\x1b[<64;1;2M", "\x1b[<64;1;2M", "\x1b[<65;1;2M",
    ]);
    // A native bounce must not duplicate the input already sent by the drag.
    view.onScrollBeginDrag();
    view.onScroll(scrollEvent(-3 * height, 24 * height));
    expect(onScrollBack).toHaveBeenCalledTimes(3);
    gesture.onPanResponderRelease();
    gesture.onPanResponderGrant({}, finger(0));
    gesture.onPanResponderMove({}, finger(-3 * height));
    expect(onScrollBack).toHaveBeenLastCalledWith(1);
    gesture.onPanResponderTerminate();
    gesture.onPanResponderGrant({}, finger(0));
    gesture.onPanResponderMove({}, finger(3 * height));
    expect(onScrollBack).toHaveBeenLastCalledWith(-1);
  } finally {
    state.dispose();
  }
});

it("keeps program scrolling active when Codex inserts older rows into its frame, including after returning live", async () => {
  const state = new TerminalSessionState("mac", "scrolling-frame");
  const encoder = new TextEncoder();
  const height = terminalGeometry.lineHeights[1]!;
  state.begin();
  state.push({ type: "replay", mouseModes: 0x104, bytes: encoder.encode(
    "\x1b[?1049h\x1b[1;1H" + Array.from({ length: 24 }, (_, i) => `Answer ${i}`).join("\r\n"),
  ) });
  state.push({ type: "state", state: "connected" });
  state.push({ type: "ready" });
  await state.whenIdle();
  const onScrollBack = vi.fn();
  const props = { buffer: state.buffer, fontSizeIndex: 1, capNotice: undefined, programScroll: true, onScrollBack };
  const harness = await terminalHarness(props);
  try {
    harness.render().onContentSizeChange();
    harness.frames();
    for (let attempt = 0; attempt < 4; attempt += 1) {
      harness.render();
      const gesture = harness.gesture();
      expect(gesture.onMoveShouldSetPanResponderCapture({}, finger(3 * height))).toBe(true);
      gesture.onPanResponderGrant({}, finger(0));
      gesture.onPanResponderMove({}, finger(3 * height));
      gesture.onPanResponderRelease();
      expect(onScrollBack).toHaveBeenLastCalledWith(-1);
      // Terminal scroll-down preserves old row identities below newly inserted
      // history. Those identities are screen cells, not local reading anchors.
      state.push({ type: "live", bytes: encoder.encode(
        `\x1b[3T\x1b[1;1HEarlier ${attempt}\r\nEarlier\r\nEarlier`,
      ) });
      await state.whenIdle();
      props.buffer = state.buffer;
      harness.scrollTo.mockClear();
      const view = harness.render();
      expect(view.scrollEnabled).toBe(false);
      expect(harness.renderedKeys()).toContain(String(state.buffer.screen![0]!.id));
      expect(harness.scrollTo).not.toHaveBeenCalled();
      expect(harness.liveButton()).toBeDefined();
      if (attempt === 1) {
        harness.liveButton()!.props.onPress();
        harness.render();
        expect(harness.liveButton()).toBeUndefined();
      }
    }
    expect(onScrollBack).toHaveBeenCalledTimes(4);
  } finally {
    state.dispose();
  }
});

it("pans a tall terminal frame and scrolls the program at its edge in the same drag", async () => {
  const height = terminalGeometry.lineHeights[1]!;
  const screen = Array.from({ length: 80 }, (_, index) => ({ id: index + 1, spans: [] }));
  const onScrollBack = vi.fn();
  const harness = await terminalHarness({
    buffer: { ...emptyTerminalBuffer(), screen, ready: true, stream: "live" },
    fontSizeIndex: 1, capNotice: undefined, onScrollBack, programScroll: true,
  });
  let view = harness.render();
  view.onContentSizeChange();
  harness.frames();
  view = harness.render();
  const contentHeight = 80 * height + 2 * terminalGeometry.contentPadding;
  const bottom = contentHeight - 600;
  view.onScroll(scrollEvent(bottom, contentHeight));
  view = harness.render();
  const gesture = harness.gesture();
  gesture.onPanResponderGrant({}, finger(0));
  gesture.onPanResponderMove({}, finger(height));
  expect(harness.scrollTo).toHaveBeenLastCalledWith({ y: bottom - height, animated: false });
  expect(onScrollBack).not.toHaveBeenCalled();
  // Delayed native callbacks must not undo the position owned by the gesture.
  view.onScroll(scrollEvent(bottom, contentHeight));
  harness.render();
  gesture.onPanResponderMove({}, finger(bottom + 6 * height));
  expect(harness.scrollTo).toHaveBeenLastCalledWith({ y: 0, animated: false });
  expect(onScrollBack.mock.calls).toEqual([[-2]]);
  harness.render();
  gesture.onPanResponderMove({}, finger(-3 * height));
  expect(harness.scrollTo).toHaveBeenLastCalledWith({ y: bottom, animated: false });
  expect(onScrollBack.mock.calls).toEqual([[-2], [3]]);
});

it("leaves native history scrolling enabled when no program requested wheel input", async () => {
  const harness = await terminalHarness({
    buffer: { ...emptyTerminalBuffer(), screen: [{ id: 1, spans: [] }], ready: true, stream: "live" },
    fontSizeIndex: 1, capNotice: undefined, onScrollBack: vi.fn(), programScroll: false,
  });
  harness.render().onContentSizeChange();
  harness.frames();
  expect(harness.render().scrollEnabled).toBe(true);
  expect(harness.gesture().onMoveShouldSetPanResponderCapture({}, finger(50))).toBe(false);
});

it("lets a connected reader scroll back through output received during live composer redraws", async () => {
  const encoder = new TextEncoder();
  const state = new TerminalSessionState("mac", "live-history");
  state.begin();
  state.push({ type: "replay", bytes: encoder.encode("\x1b[40;1H\x1b[37;1HComposer") });
  state.push({ type: "state", state: "connected" });
  state.push({ type: "ready" });
  await state.whenIdle();
  const props = { buffer: state.buffer, fontSizeIndex: 1, capNotice: undefined, onScrollBack: vi.fn() };
  const harness = await terminalHarness(props);
  const height = terminalGeometry.lineHeights[1]!;
  try {
    let view = harness.render();
    view.onContentSizeChange();
    harness.frames();
    const history = Array.from({ length: 510 }, (_, index) => `Live answer ${index + 1}`);
    for (let start = 0; start < history.length; start += 170) {
      state.push({ type: "live", bytes: encoder.encode(
        `\x1b[37;1H\x1b[J${history.slice(start, start + 170).join("\r\n")}${"\r\n".repeat(4)}\x1b[37;1H\x1b[JComposer`,
      ) });
      await state.whenIdle();
      props.buffer = state.buffer;
      view = harness.render();
      view.onContentSizeChange();
    }
    const screen = state.buffer.screen!;
    expect(screen.map((row) => row.spans.map((span) => span.text).join("")))
      .toEqual([...history, "Composer"]);

    view.onScroll(scrollEvent(200 * height - 600, 200 * height));
    view = harness.render();
    view.onScrollBeginDrag();
    view.onScroll(scrollEvent(40, 200 * height));
    view = harness.render();
    view.onContentSizeChange();
    view.onScroll(scrollEvent(20, 400 * height));
    view = harness.render();
    view.onContentSizeChange();
    view.onScroll(scrollEvent(0, screen.length * height));
    harness.render();
    expect(harness.renderedKeys()).toContain(String(screen[0]!.id));
    expect(props.onScrollBack).not.toHaveBeenCalled();

    // A further live redraw must leave the reader on the oldest retained answer.
    harness.scrollTo.mockClear();
    harness.scrollToEnd.mockClear();
    state.push({ type: "live", bytes: encoder.encode(
      "\x1b[37;1H\x1b[JLatest answer\r\n\r\n\r\n\r\n\x1b[37;1H\x1b[JComposer",
    ) });
    await state.whenIdle();
    props.buffer = state.buffer;
    view = harness.render();
    view.onContentSizeChange();
    expect(harness.renderedKeys()).toContain(String(screen[0]!.id));
    expect(harness.scrollTo).not.toHaveBeenCalled();
    expect(harness.scrollToEnd).not.toHaveBeenCalled();
  } finally {
    state.dispose();
  }
});

it.each([false, true])("returns to the latest rows after reading history (expanded page: %s)", async (expanded) => {
  const screen = Array.from({ length: 510 }, (_, index) => ({ id: index + 1, spans: [] }));
  const buffer = { ...emptyTerminalBuffer(), screen, ready: true, stream: "live" as const };
  const harness = await terminalHarness({ buffer, fontSizeIndex: 1, capNotice: undefined });
  const height = terminalGeometry.lineHeights[1]!;
  const recentHeight = 200 * height + 2 * terminalGeometry.contentPadding;
  let view = harness.render();
  view.onContentSizeChange();
  harness.frames();
  view = harness.render();
  view.onScroll(scrollEvent(recentHeight - 600, recentHeight));
  view = harness.render();
  view.onScrollBeginDrag();
  view.onScroll(scrollEvent(expanded ? 20 : 1000, recentHeight));
  view = harness.render();
  view.onContentSizeChange();
  harness.scrollToEnd.mockClear();
  harness.liveButton()!.props.onPress();
  view = harness.render();
  // No new measurement is needed for a same-height page; render the latest rows
  // immediately, and ignore an in-flight callback from the old reading position.
  expect(harness.renderedKeys()).toContain("510");
  expect(harness.scrollToEnd).toHaveBeenCalledWith({ animated: false });
  view.onScroll(scrollEvent(1000, expanded ? 400 * height : recentHeight));
  view = harness.render();
  expect(harness.liveButton()).toBeUndefined();
  expect(harness.renderedKeys()).toContain("510");
  view.onContentSizeChange();
  view.onScroll(scrollEvent(recentHeight - 600, recentHeight));
  view = harness.render();
  expect(harness.liveButton()).toBeUndefined();
  // A new intentional drag still leaves live mode.
  view.onScrollBeginDrag();
  view.onScroll(scrollEvent(1000, recentHeight));
  harness.render();
  expect(harness.liveButton()).toBeDefined();
});

function scrollEvent(y: number, contentHeight: number) {
  return { nativeEvent: { contentOffset: { y }, contentSize: { height: contentHeight }, layoutMeasurement: { height: 600 } } };
}

function finger(dy: number, dx = 0) {
  return { dy, dx, numberActiveTouches: 1 };
}

it("keeps following live through delayed native scroll events and a later viewport resize", async () => {
  const screen = Array.from({ length: 180 }, (_, index) => ({ id: index + 1, spans: [] }));
  const buffer = { ...emptyTerminalBuffer(), screen, ready: true, stream: "live" as const };
  const harness = await terminalHarness({ buffer, fontSizeIndex: 1, capNotice: undefined });
  const contentHeight = 180 * terminalGeometry.lineHeights[1]! + 2 * terminalGeometry.contentPadding;
  let view = harness.render();
  view.onContentSizeChange();
  harness.frames();
  view = harness.render();
  view.onScrollBeginDrag();
  view.onScroll(scrollEvent(1000, contentHeight));
  view.onScrollEndDrag();
  harness.render();
  harness.liveButton()!.props.onPress();
  view = harness.render();
  // Native acknowledges the jump, then delivers an older momentum event.
  view.onScroll(scrollEvent(contentHeight - 600, contentHeight));
  view = harness.render();
  harness.scrollToEnd.mockClear();
  view.onScroll(scrollEvent(1000, contentHeight));
  view = harness.render();
  harness.frames();
  expect(harness.liveButton()).toBeUndefined();
  expect(harness.renderedKeys()).toContain("180");
  expect(harness.scrollToEnd).toHaveBeenCalled();
  // Keyboard/layout changes do not resize the content, but change its live edge.
  harness.scrollToEnd.mockClear();
  view.onLayout({ nativeEvent: { layout: { height: 350 } } });
  view = harness.render();
  expect(harness.scrollToEnd).toHaveBeenCalled();
  expect(harness.renderedKeys()).toContain("180");
  // Only a new user drag may leave live-follow mode.
  view.onScrollBeginDrag();
  view.onScroll(scrollEvent(1000, contentHeight));
  harness.render();
  expect(harness.liveButton()).toBeDefined();
});

it("retries a jump clamped by native layout even when there is no content-size event", async () => {
  const screen = Array.from({ length: 180 }, (_, index) => ({ id: index + 1, spans: [] }));
  const onReturnToLive = vi.fn();
  const harness = await terminalHarness({
    buffer: { ...emptyTerminalBuffer(), screen, ready: true, stream: "live" },
    fontSizeIndex: 1, capNotice: undefined, onReturnToLive,
  });
  const contentHeight = 180 * terminalGeometry.lineHeights[1]! + 2 * terminalGeometry.contentPadding;
  let view = harness.render();
  view.onContentSizeChange();
  harness.frames();
  view = harness.render();
  // Only a user drag leaves live-follow; a bare offset report is native noise.
  view.onScrollBeginDrag();
  view.onScroll(scrollEvent(1000, contentHeight));
  view.onScrollEndDrag();
  harness.render();
  let nativeOffset = 1000;
  let nativeLayoutReady = false;
  harness.scrollToEnd.mockImplementation(() => {
    if (nativeLayoutReady) nativeOffset = contentHeight - 600;
  });
  harness.liveButton()!.props.onPress();
  harness.render();
  expect(nativeOffset).toBe(1000);
  nativeLayoutReady = true;
  harness.frames();
  expect(nativeOffset).toBe(contentHeight - 600);
  expect(onReturnToLive).toHaveBeenCalledTimes(1);
});

it.each([false, true])("cancels queued live positioning when a new drag starts (program: %s)", async (programScroll) => {
  const screen = Array.from({ length: 80 }, (_, index) => ({ id: index + 1, spans: [] }));
  const harness = await terminalHarness({
    buffer: { ...emptyTerminalBuffer(), screen, ready: true, stream: "live" },
    fontSizeIndex: 1, capNotice: undefined, onScrollBack: vi.fn(), programScroll,
  });
  const contentHeight = 80 * terminalGeometry.lineHeights[1]! + 2 * terminalGeometry.contentPadding;
  let view = harness.render();
  view.onContentSizeChange();
  harness.frames();
  view = harness.render();
  view.onScrollBeginDrag();
  view.onScroll(scrollEvent(100, contentHeight));
  view.onScrollEndDrag();
  harness.render();
  harness.liveButton()!.props.onPress();
  view = harness.render();
  if (programScroll) harness.gesture().onPanResponderGrant({}, finger(0));
  else view.onScrollBeginDrag();
  harness.scrollToEnd.mockClear();
  harness.frames();
  expect(harness.scrollToEnd).not.toHaveBeenCalled();
});

it("holds frozen rows in place while live output evicts, appends, and repaints", async () => {
  const rows = (count: number, start: number, text = "") => Array.from({ length: count }, (_, i) => ({
    id: start + i, spans: text ? [{ text, style: { foreground: "x", background: undefined, bold: false, italic: false, underline: false } }] : [],
  }));
  const buffer = { ...emptyTerminalBuffer(), screen: rows(300, 1), ready: true, stream: "live" as const };
  const height = terminalGeometry.lineHeights[1]!;
  const harness = await terminalHarness({ buffer, fontSizeIndex: 1, capNotice: undefined });
  let view = harness.render();
  view.onContentSizeChange();
  harness.frames();
  view = harness.render();
  view.onScrollBeginDrag();
  view.onScroll(scrollEvent(1000, 300 * height));
  view = harness.render();
  const before = harness.renderedKeys();
  harness.scrollTo.mockClear();
  harness.scrollToEnd.mockClear();
  // Live evicts 20 rows from the front, repaints row 300, and appends 5 rows.
  buffer.screen = [...rows(279, 21), ...rows(1, 300, "painted"), ...rows(5, 301)];
  view = harness.render();
  view.onContentSizeChange();
  expect(harness.renderedKeys()).toEqual(before);
  expect(harness.scrollTo).not.toHaveBeenCalled();
  expect(harness.scrollToEnd).not.toHaveBeenCalled();
  expect(harness.liveButton()).toBeDefined();
  // The frozen row that the program is still painting shows its live content.
  view.onScroll(scrollEvent(290 * height, 305 * height));
  harness.render();
  const painted = nodes(harness.tree()).find((node) => node.key === "300")!;
  expect(painted.props.spans[0].text).toBe("painted");
  expect(harness.renderedKeys()).toContain("305");
  // Reaching the bottom by hand resumes following, and the rows go live again.
  buffer.screen = [...rows(279, 21), ...rows(1, 300, "painted"), ...rows(6, 301)];
  view.onScroll(scrollEvent(305 * height + 2 * terminalGeometry.contentPadding - 600, 305 * height + 2 * terminalGeometry.contentPadding));
  view = harness.render();
  expect(harness.liveButton()).toBeUndefined();
  expect(harness.renderedKeys()).not.toContain("1");
  expect(harness.renderedKeys()).toContain("306");
});

async function terminalHarness(props: Props) {
  const slots: any[] = [];
  let cursor = 0;
  let updates: Array<() => void> = [];
  let layouts: Array<() => void> = [];
  const frames: Array<() => void> = [];
  const scrollTo = vi.fn();
  const scrollToEnd = vi.fn();
  let tree: ReactNode;
  vi.stubGlobal("requestAnimationFrame", (callback: () => void) => { frames.push(callback); return frames.length; });
  const react = {
    ...require("react"), useContext: () => lightTheme,
    useCallback: (callback: unknown) => callback,
    useEffect: () => {},
    useLayoutEffect: (callback: () => void) => { layouts.push(callback); },
    useMemo: (factory: () => unknown, deps: unknown[]) => {
      const index = cursor++;
      if (!slots[index] || !deps.every((dep, i) => Object.is(dep, slots[index].deps[i]))) {
        slots[index] = { value: factory(), deps };
      }
      return slots[index].value;
    },
    useRef: (initial: unknown) => {
      const index = cursor++;
      return slots[index] ??= { current: initial };
    },
    useState: (initial: unknown) => {
      const index = cursor++;
      if (!(index in slots)) slots[index] = typeof initial === "function" ? initial() : initial;
      return [slots[index], (update: unknown) => {
        updates.push(() => { slots[index] = typeof update === "function" ? update(slots[index]) : update; });
      }];
    },
  };
  const native = {
    ActivityIndicator: "ActivityIndicator", Pressable: "Pressable", ScrollView: "ScrollView", Text: "Text", View: "View",
    PanResponder: { create: (panHandlers: unknown) => ({ panHandlers }) },
    StyleSheet: { create: (styles: unknown) => styles },
    Platform: { OS: "ios", select: (values: { ios: string }) => values.ios },
  };
  const bundle = await build({
    entryPoints: [fileURLToPath(new URL("../src/components/terminal-view.tsx", import.meta.url))],
    bundle: true, write: false, platform: "node", format: "cjs", jsx: "automatic",
    external: ["react", "react-native", "react/jsx-runtime"],
  });
  const module = { exports: {} as { TerminalView: (props: Props) => ReactNode } };
  new Function("require", "module", "exports", bundle.outputFiles[0]!.text)(
    (name: string) => name === "react" ? react : name === "react-native" ? native : require(name), module, module.exports,
  );
  return {
    scrollTo,
    scrollToEnd,
    tree: () => tree,
    gesture: () => nodes(tree)[0]!.props,
    liveButton: () => nodes(tree).find((node) => node.props.accessibilityLabel === "Return to live output"),
    frames: () => { while (frames.length) frames.shift()!(); },
    renderedKeys: () => nodes(tree).filter((node) => node.props.spans).map((node) => node.key),
    render: () => {
      for (let pass = 0; pass < 20; pass += 1) {
        const pending = updates;
        updates = [];
        pending.forEach((update) => update());
        cursor = 0;
        layouts = [];
        tree = module.exports.TerminalView(props);
        if (updates.length) continue;
        const scroll = nodes(tree).find((node) => node.props.onScroll)!;
        scroll.props.ref.current = { scrollTo, scrollToEnd };
        layouts.forEach((layout) => layout());
        if (updates.length) continue;
        return scroll.props;
      }
      throw new Error("Terminal view did not settle");
    },
  };
}

function nodes(node: ReactNode): Array<React.ReactElement<Props>> {
  if (!isValidElement<Props>(node)) return [];
  const children = Array.isArray(node.props.children) ? node.props.children.flat() : [node.props.children];
  return [node, ...children.flatMap((child: ReactNode) => nodes(child))];
}

it("keeps following live when a burst of rows lands the clamped scroll short of the new end", async () => {
  const rows = (count: number) => Array.from({ length: count }, (_, index) => ({ id: index + 1, spans: [] }));
  const props: Props = { buffer: { ...emptyTerminalBuffer(), screen: rows(100), ready: true, stream: "live" }, fontSizeIndex: 1, capNotice: undefined };
  const harness = await terminalHarness(props);
  const height = terminalGeometry.lineHeights[1]!;
  const contentHeight = (count: number) => count * height + 2 * terminalGeometry.contentPadding;
  let view = harness.render();
  view.onContentSizeChange();
  harness.frames();
  view = harness.render();
  view.onScroll(scrollEvent(contentHeight(100) - 600, contentHeight(100)));
  harness.render();
  expect(harness.liveButton()).toBeUndefined();
  // A tool result appends forty rows at once. Native clamps the first scroll-to-end
  // to the previous layout and reports an offset forty rows short of the new edge.
  props.buffer = { ...props.buffer, screen: rows(140), outputRevision: 2 };
  view = harness.render();
  harness.scrollToEnd.mockClear();
  view.onContentSizeChange();
  view.onScroll(scrollEvent(contentHeight(100) - 600, contentHeight(140)));
  view = harness.render();
  harness.frames();
  expect(harness.liveButton()).toBeUndefined();
  expect(harness.scrollToEnd).toHaveBeenCalled();
  expect(harness.renderedKeys()).toContain("140");
});

it("copies a long-pressed row through the owner and never marks rows selectable", async () => {
  const onCopyLine = vi.fn();
  const screen = [{ id: 1, spans: [{ text: "pnpm ", style: { foreground: "x", background: undefined, bold: true, italic: false, underline: false } }, { text: "test   ", style: { foreground: "x", background: undefined, bold: false, italic: false, underline: false } }] }];
  const harness = await terminalHarness({ buffer: { ...emptyTerminalBuffer(), screen, ready: true, stream: "live" }, fontSizeIndex: 1, capNotice: undefined, onCopyLine });
  harness.render();
  const row = nodes(harness.tree()).find((node) => node.props.spans)!;
  const text = (row.type as unknown as { type: (props: Props) => React.ReactElement<Props> }).type(row.props);
  expect(text.props.selectable).toBeUndefined();
  text.props.onLongPress();
  expect(onCopyLine).toHaveBeenCalledWith("pnpm test");
});

it("extends a long-press into a row selection and copies the range", async () => {
  const onCopyLine = vi.fn();
  const style = { foreground: "x", background: undefined, bold: false, italic: false, underline: false };
  const screen = ["$ pnpm test   ", "  ok 12 tests", "", "$ "].map((text, index) => ({ id: index + 1, spans: text.length === 0 ? [] : [{ text, style }] }));
  const harness = await terminalHarness({ buffer: { ...emptyTerminalBuffer(), screen, ready: true, stream: "live" }, fontSizeIndex: 1, capNotice: undefined, onCopyLine });
  harness.render();
  const row = (id: number) => nodes(harness.tree()).find((node) => node.props.spans && node.props.id === id)!;
  expect(row(1).props.onPressRow).toBeUndefined();
  row(1).props.onLongPressRow(1, "$ pnpm test   ");
  expect(onCopyLine).toHaveBeenLastCalledWith("$ pnpm test");
  harness.render();
  expect(row(1).props.selected).toBe(true);
  row(3).props.onPressRow(3);
  harness.render();
  expect([1, 2, 3, 4].map((id) => row(id).props.selected)).toEqual([true, true, true, false]);
  const copy = nodes(harness.tree()).find((node) => node.props.accessibilityLabel === "Copy selected lines")!;
  copy.props.onPress();
  expect(onCopyLine).toHaveBeenLastCalledWith("$ pnpm test\n  ok 12 tests");
  harness.render();
  expect(nodes(harness.tree()).find((node) => node.props.accessibilityLabel === "Copy selected lines")).toBeUndefined();
  expect(row(1).props.selected).toBe(false);
});

it("confirms a copy only once the clipboard accepted it", async () => {
  const style = { foreground: "x", background: undefined, bold: false, italic: false, underline: false };
  const screen = [{ id: 1, spans: [{ text: "pnpm test", style }] }];
  const notice = () => nodes(harness.tree()).some((node) => node.props.children === "Couldn't copy");
  const harness = await terminalHarness({
    buffer: { ...emptyTerminalBuffer(), screen, ready: true, stream: "live" }, fontSizeIndex: 1, capNotice: undefined,
    onCopyLine: () => Promise.reject(new Error("refused")),
  });
  harness.render();
  nodes(harness.tree()).find((node) => node.props.spans && node.props.id === 1)!.props.onLongPressRow(1, "pnpm test");
  await new Promise((resolve) => setTimeout(resolve, 0));
  harness.render();
  expect(notice()).toBe(true);
});

it("steps text size from a two-finger pinch without scrolling the program", async () => {
  const onTextSizeStep = vi.fn();
  const onScrollBack = vi.fn();
  const screen = Array.from({ length: 40 }, (_, index) => ({ id: index + 1, spans: [] }));
  const harness = await terminalHarness({
    buffer: { ...emptyTerminalBuffer(), screen, ready: true, stream: "live" },
    fontSizeIndex: 1, capNotice: undefined, onTextSizeStep, onScrollBack, programScroll: true,
  });
  harness.render();
  const touches = (distance: number) => ({ nativeEvent: { touches: [{ pageX: 0, pageY: 0 }, { pageX: distance, pageY: 0 }] } });
  const gesture = harness.gesture();
  expect(gesture.onStartShouldSetPanResponderCapture(touches(100))).toBe(true);
  gesture.onPanResponderGrant(touches(100));
  gesture.onPanResponderMove(touches(110), { dy: 40 });
  expect(onTextSizeStep).not.toHaveBeenCalled();
  gesture.onPanResponderMove(touches(125), { dy: 80 });
  expect(onTextSizeStep).toHaveBeenLastCalledWith(1);
  expect(gesture.onPanResponderTerminationRequest()).toBe(false);
  gesture.onPanResponderMove(touches(90), { dy: 80 });
  expect(onTextSizeStep).toHaveBeenLastCalledWith(-1);
  gesture.onPanResponderRelease();
  expect(onScrollBack).not.toHaveBeenCalled();
  expect(gesture.onPanResponderTerminationRequest()).toBe(true);
});

it("shows current output when a resume rebuilds the screen under a reader's frozen rows", async () => {
  const encoder = new TextEncoder();
  const transcript = (label: string, count: number) => encoder.encode(
    `\x1b[2J\x1b[H${Array.from({ length: count }, (_, index) => `${label} ${index}`).join("\r\n")}`,
  );
  const state = new TerminalSessionState("mac", "resume-rebuild");
  const attach = async (bytes: Uint8Array) => {
    state.begin();
    state.push({ type: "replay", bytes });
    state.push({ type: "state", state: "connected" });
    state.push({ type: "ready" });
    await state.whenIdle();
  };
  await attach(transcript("before", 400));
  const props: Props = { buffer: state.buffer, fontSizeIndex: 1, capNotice: undefined };
  const harness = await terminalHarness(props);
  const height = terminalGeometry.lineHeights[1]!;
  const texts = () => nodes(harness.tree()).filter((node) => node.props.spans)
    .map((node) => node.props.spans.map((span: { text: string }) => span.text).join(""));
  try {
    let view = harness.render();
    view.onContentSizeChange();
    harness.frames();
    view = harness.render();
    view.onScrollBeginDrag();
    view.onScroll(scrollEvent(1000, 400 * height));
    view = harness.render();
    view.onScrollEndDrag();
    expect(harness.liveButton()).toBeDefined();
    // More output than the daemon retains was written while the phone was suspended.
    state.detach();
    await attach(transcript("after", 200));
    props.buffer = state.buffer;
    harness.render();
    expect(texts()).toContain("after 199");
    expect(texts().some((text) => text.startsWith("before"))).toBe(false);
    expect(harness.liveButton()).toBeUndefined();
  } finally {
    state.dispose();
  }
});

it.each(["still finger", "momentum"])("resumes following when a drag ends at the live edge (%s)", async (ending) => {
  const rows = (count: number) => Array.from({ length: count }, (_, index) => ({ id: index + 1, spans: [] }));
  const props: Props = { buffer: { ...emptyTerminalBuffer(), screen: rows(100), ready: true, stream: "live" }, fontSizeIndex: 1, capNotice: undefined };
  const harness = await terminalHarness(props);
  const height = terminalGeometry.lineHeights[1]!;
  const contentHeight = (count: number) => count * height + 2 * terminalGeometry.contentPadding;
  let view = harness.render();
  view.onContentSizeChange();
  harness.frames();
  view = harness.render();
  // A nudge too small to leave the edge shows no Live button, so it must not stop following.
  view.onScrollBeginDrag();
  view.onScroll(scrollEvent(contentHeight(100) - 605, contentHeight(100)));
  view = harness.render();
  view.onScrollEndDrag({ nativeEvent: { velocity: { x: 0, y: ending === "momentum" ? 0.5 : 0 } } });
  if (ending === "momentum") {
    view.onMomentumScrollBegin();
    view.onMomentumScrollEnd();
  }
  view = harness.render();
  expect(harness.liveButton()).toBeUndefined();
  props.buffer = { ...props.buffer, screen: rows(400), outputRevision: 2 };
  view = harness.render();
  view.onScroll(scrollEvent(contentHeight(100) - 600, contentHeight(400)));
  harness.render();
  expect(harness.liveButton()).toBeUndefined();
  expect(harness.renderedKeys()).toContain("400");
});
