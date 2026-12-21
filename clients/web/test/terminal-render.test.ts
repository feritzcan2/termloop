import { Terminal } from "@xterm/xterm";
import { describe, expect, it } from "vitest";
import type { ScreenDocument, ScreenElement, ViewerState } from "../src/renderer/terminal-watch.js";
import { DomScreen } from "../src/renderer/terminal/dom-screen.js";
import { createTerminalViewers, TerminalViewer } from "../src/renderer/terminal/terminal-viewer.js";
import { paletteColor, SWALLOWED_OSC, WATCH_SCROLLBACK_LINES, WatchEmulator, type ScreenModel } from "../src/renderer/terminal/xterm/watch-emulator.js";
import { fittedFontSize } from "../src/renderer/ui/TerminalPanel.js";
import { createFixtureTerminalSource, FIXTURE_RECORDING } from "../src/renderer/transport/fixture/fixture-terminal.js";
import type { TerminalWatchSource, WatchListener } from "../src/renderer/transport/terminal-source.js";
import { ManualTimers } from "./fake-access-server.js";

const ESC = "\u001b";
const BEL = "\u0007";
const encode = (text: string) => new TextEncoder().encode(text);

function write(emulator: WatchEmulator, text: string): Promise<void> {
  return new Promise((resolve) => emulator.write(encode(text), resolve));
}

function screenText(screen: ScreenModel): string {
  return screen.lines.map((runs) => runs.map((run) => run.text).join("")).join("\n").replace(/\n+$/, "");
}

/** A DOM stand-in that records everything the renderer does to it. */
class FakeElement implements ScreenElement {
  className = "";
  textContent: string | null = null;
  readonly style = { color: "", backgroundColor: "" };
  children: FakeElement[] = [];
  replaced = 0;
  constructor(readonly tag: string) {}
  replaceChildren(...nodes: ScreenElement[]): void {
    this.children = nodes as FakeElement[];
    this.textContent = null;
    this.replaced += 1;
  }
  text(): string {
    return this.children.length ? this.children.map((child) => child.text()).join("") : this.textContent ?? "";
  }
}

const fakeDocument: ScreenDocument & { created: FakeElement[] } = {
  created: [],
  createElement(tag) {
    const element = new FakeElement(tag);
    this.created.push(element);
    return element;
  },
};

describe("the watch emulator", () => {
  it("renders text and colours from the stream at the PTY's grid", async () => {
    const emulator = new WatchEmulator(4, 40);
    await write(emulator, `plain ${ESC}[31mred${ESC}[0m ${ESC}[1;32mbold green${ESC}[0m ${ESC}[38;2;1;2;3mrgb${ESC}[0m ${ESC}[48;5;21mbg${ESC}[0m`);
    const runs = emulator.screen().lines[0]!;
    expect(runs.map((run) => run.text).join("")).toBe("plain red bold green rgb bg");
    expect(runs.find((run) => run.text === "red")!.fg).toBe(paletteColor(1));
    expect(runs.find((run) => run.text === "bold green")).toMatchObject({ bold: true, fg: paletteColor(10) });
    expect(runs.find((run) => run.text === "rgb")!.fg).toBe("#010203");
    expect(runs.find((run) => run.text === "bg")!.bg).toBe(paletteColor(21));
    emulator.dispose();
  });

  it("never produces a reply for the PTY, though a normal xterm answers the same queries", async () => {
    const emulator = new WatchEmulator();
    const control = new Terminal({ allowProposedApi: false });
    let controlReplies = "";
    control.onData((data) => { controlReplies += data; });
    const queries = [
      `${ESC}[c`, `${ESC}[>c`, `${ESC}[=c`, `${ESC}[5n`, `${ESC}[6n`, `${ESC}[?6n`,
      `${ESC}]10;?${BEL}`, `${ESC}]11;?${BEL}`, `${ESC}]4;1;?${BEL}`, `${ESC}[14t`, `${ESC}[18t`, `${ESC}[21t`,
      `${ESC}P$q"p${ESC}\\`, `${ESC}[?2004h${ESC}[200~paste${ESC}[201~`, `${ESC}[?1004h`, `${ESC}[?1000h`, "\u0005",
    ];
    for (const query of queries) {
      await write(emulator, query);
      await new Promise<void>((resolve) => control.write(query, resolve));
    }
    // An ordinary terminal answers device attributes and cursor reports…
    expect(controlReplies).toContain(`${ESC}[?`);
    expect(controlReplies).toMatch(/\u001b\[\d+;\d+R/);
    // …the watch emulator emits nothing at all (stdin disabled), and would
    // drop it if it did.
    expect(emulator.discardedReplyBytes).toBe(0);
    control.dispose();
    emulator.dispose();
  });

  it("treats hyperlinks, clipboard writes, titles, notifications and images as nothing", async () => {
    const emulator = new WatchEmulator(6, 80);
    await write(emulator, [
      `${ESC}]8;;https://evil.example/steal${ESC}\\click me${ESC}]8;;${ESC}\\`,
      `${ESC}]52;c;c2VjcmV0${BEL}`,
      `${ESC}]0;owned title${BEL}${ESC}]2;owned window${BEL}`,
      `${ESC}]9;notify${BEL}${ESC}]777;notify;a;b${BEL}`,
      `${ESC}]1337;File=inline=1:AAAA${BEL}`,
      `${ESC}Pq#0;2;0;0;0#0~~~~${ESC}\\`,
      `${ESC}_Gf=100;AAAA${ESC}\\`,
      `${ESC}]4;1;rgb:ff/00/00${BEL}`,
      BEL,
      " after",
    ].join(""));
    const text = screenText(emulator.screen());
    expect(text).toBe("click me after");
    expect(text).not.toMatch(/evil|c2VjcmV0|owned|notify|AAAA/);
    // The palette change did not take: red is still this dashboard's red.
    await write(emulator, `\r\n${ESC}[31mred${ESC}[0m`);
    expect(emulator.screen().lines[1]![0]!.fg).toBe(paletteColor(1));
    expect(SWALLOWED_OSC).toEqual(expect.arrayContaining([0, 1, 2, 4, 8, 9, 10, 11, 52, 777, 1337]));
    emulator.dispose();
  });

  it("drops bidi overrides and invisible text so output cannot disguise itself", async () => {
    const emulator = new WatchEmulator(2, 40);
    await write(emulator, `safe\u202Eevil\u202C ${ESC}[8mhidden${ESC}[0m end`);
    const text = screenText(emulator.screen());
    expect(text).not.toMatch(/[\u202A-\u202E]/);
    expect(text).not.toContain("hidden");
    expect(text).toContain("safeevil");
    emulator.dispose();
  });

  it("keeps a bounded scrollback and scrolls only locally", async () => {
    const emulator = new WatchEmulator(5, 20);
    let lines = "";
    for (let index = 0; index < WATCH_SCROLLBACK_LINES + 500; index += 1) lines += `line ${index}\r\n`;
    await write(emulator, lines);
    const screen = emulator.screen();
    expect(screen.scrollback).toBeLessThanOrEqual(WATCH_SCROLLBACK_LINES);
    emulator.scrollLines(-3);
    expect(emulator.screen().scrolledBack).toBe(3);
    emulator.scrollToBottom();
    expect(emulator.screen().scrolledBack).toBe(0);
    emulator.dispose();
  });

  it("takes the PTY's grid and ignores absurd sizes", () => {
    const emulator = new WatchEmulator();
    emulator.resize(40, 132);
    expect([emulator.rows, emulator.cols]).toEqual([40, 132]);
    emulator.resize(0, 10);
    emulator.resize(5000, 10);
    expect([emulator.rows, emulator.cols]).toEqual([40, 132]);
    emulator.dispose();
  });
});

describe("the DOM screen", () => {
  it("writes terminal text only as textContent and colours only as #rrggbb through the CSSOM", () => {
    const container = new FakeElement("div");
    const screen = new DomScreen(fakeDocument, container);
    screen.render({
      rows: 2, cols: 40, scrollback: 0, scrolledBack: 0,
      lines: [
        [{ text: "<img src=x onerror=alert(1)>", fg: "#ff0000", bg: null, bold: true, italic: false, underline: false, dim: false, strike: false }],
        [{ text: "x", fg: "red; background:url(https://evil)", bg: "expression(alert(1))", bold: false, italic: false, underline: true, dim: false, strike: false }],
      ],
    });
    expect(container.children).toHaveLength(2);
    const first = container.children[0]!.children[0]!;
    expect(first.textContent).toBe("<img src=x onerror=alert(1)>");
    expect(first.className).toBe("tw-run tw-bold");
    expect(first.style.color).toBe("#ff0000");
    const second = container.children[1]!.children[0]!;
    expect(second.style).toEqual({ color: "", backgroundColor: "" });
    expect(second.className).toBe("tw-run tw-underline");
  });

  it("leaves unchanged rows alone", () => {
    const container = new FakeElement("div");
    const screen = new DomScreen(fakeDocument, container);
    const run = { text: "a", fg: null, bg: null, bold: false, italic: false, underline: false, dim: false, strike: false };
    screen.render({ rows: 2, cols: 10, scrollback: 0, scrolledBack: 0, lines: [[run], [run]] });
    const [first, second] = container.children;
    screen.render({ rows: 2, cols: 10, scrollback: 0, scrolledBack: 0, lines: [[run], [{ ...run, text: "b" }]] });
    expect(first!.replaced).toBe(1);
    expect(second!.replaced).toBe(2);
    expect(container.text()).toBe("ab");
  });
});

/** A source driven by hand. */
function manualSource() {
  let listener: WatchListener | null = null;
  let stopped = 0;
  const source: TerminalWatchSource = {
    watch(_target, next) {
      listener = next;
      return () => { stopped += 1; listener = null; };
    },
  };
  return { source, emit: (...events: Parameters<WatchListener>[0][]) => { for (const event of events) listener?.(event); }, stopped: () => stopped, active: () => listener !== null };
}

describe("the terminal viewer", () => {
  it("draws replay at the reported grid, resets on reattach and stops cleanly", async () => {
    const { source, emit, stopped, active } = manualSource();
    const container = new FakeElement("div");
    const states: ViewerState[] = [];
    const painted: (() => void)[] = [];
    const viewer = new TerminalViewer({ source, target: { sessionId: "s", epoch: 1 }, document: fakeDocument, screen: container, onState: (state) => states.push(state), schedule: (callback) => painted.push(callback) });
    viewer.start();
    emit({ kind: "status", status: { kind: "live" } }, { kind: "reset" }, { kind: "grid", rows: 3, cols: 30 });
    emit({ kind: "output", bytes: encode(`first ${ESC}]0;title${BEL}${ESC}[c`) });
    await new Promise((resolve) => setTimeout(resolve, 10));
    for (const paint of painted.splice(0)) paint();
    expect(container.children).toHaveLength(3);
    expect(container.text()).toBe("first");
    expect(viewer.discardedReplyBytes).toBe(0);
    expect(states.at(-1)).toMatchObject({ status: { kind: "live" }, grid: { rows: 3, cols: 30 } });
    emit({ kind: "gap" });
    expect(states.at(-1)!.gaps).toBe(1);
    emit({ kind: "reset" }, { kind: "output", bytes: encode("second") });
    await new Promise((resolve) => setTimeout(resolve, 10));
    for (const paint of painted.splice(0)) paint();
    expect(container.text()).toBe("second");
    expect(states.at(-1)!.gaps).toBe(0);
    viewer.stop();
    expect(stopped()).toBe(1);
    expect(active()).toBe(false);
  });

  it("plays the fixture recording with its hostile parts neutralised", async () => {
    const timers = new ManualTimers();
    const container = new FakeElement("div");
    const viewer = new TerminalViewer({
      source: createFixtureTerminalSource({ setTimer: timers.setTimer, clearTimer: timers.clearTimer }),
      target: { sessionId: "s", epoch: 1 },
      document: fakeDocument,
      screen: container,
      onState: () => undefined,
      schedule: (callback) => { callback(); },
    });
    viewer.start();
    await timers.advance(120 * (FIXTURE_RECORDING.length + 3));
    await new Promise((resolve) => setTimeout(resolve, 10));
    const text = viewer.text();
    expect(text).toContain("23 passed");
    expect(text).toContain("plain link text");
    expect(text).not.toMatch(/example\.invalid|fixture title|ZXhmaWx0cmF0ZWQ/);
    expect(viewer.discardedReplyBytes).toBe(0);
    expect(viewer.state.grid).toEqual({ rows: 14, cols: 96 });
    viewer.stop();
  });
});

describe("the viewer port", () => {
  it("keeps one viewer live: opening another stops the first", () => {
    const { source, stopped } = manualSource();
    const viewers = createTerminalViewers(source);
    const options = { target: { sessionId: "s", epoch: 1 }, document: fakeDocument, screen: new FakeElement("div"), onState: () => undefined, schedule: () => undefined };
    viewers.open(options);
    const second = viewers.open(options);
    expect(stopped()).toBe(1);
    second.stop();
    expect(stopped()).toBe(2);
  });
});

describe("fitting the grid to the page", () => {
  it("scales the font to fit the columns, within readable bounds", () => {
    expect(fittedFontSize(800, 80, 0.6)).toBe(14);
    expect(fittedFontSize(600, 100, 0.6)).toBe(10);
    expect(fittedFontSize(300, 200, 0.6)).toBe(7);
    expect(fittedFontSize(0, 80, 0.6)).toBe(14);
  });
});
