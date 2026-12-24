// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TermLoopControlError, type ServerHealthGetResult, type ServerHealthMeasureDto } from "@termloop/contract/current";
import type { ControlConnection } from "../src/renderer/access/access-connection.js";
import { axis, formatBytes, healthRows, leftBehindView, trendWords } from "../src/renderer/model/health-model.js";
import { ProjectionStore } from "../src/renderer/state/projection-store.js";
import type { TeamsSnapshot } from "../src/renderer/state/teams-snapshot.js";
import { daemonHealth } from "../src/renderer/transport/daemon/health.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { fixtureHealth, type FixtureHealth } from "../src/renderer/transport/fixture/fixture-health.js";
import { createFixtureTransport } from "../src/renderer/transport/fixture/fixture-transport.js";
import type { TeamsTransport } from "../src/renderer/transport/teams-transport.js";
import { App } from "../src/renderer/ui/App.js";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = Date.UTC(2026, 11, 23, 12, 0);
const HOUR = 3_600_000;
const SNAPSHOT: TeamsSnapshot = demoSnapshot(NOW);
const health = (change: Partial<ServerHealthGetResult> = {}): ServerHealthGetResult => ({
  nowEpochMs: NOW, serverStartedAtEpochMs: NOW - HOUR, points: [], restartsAtEpochMs: [], measures: [], leftBehind: { items: [], notChecked: [] }, ...change,
});

describe("what a measure says", () => {
  const words = (change: Partial<ServerHealthMeasureDto>) => trendWords({ measure: "serverMemoryBytes", trend: "steady", ...change }, "bytes", NOW);

  it("says how it moved in one sentence", () => {
    expect(words({})).toBe("Steady");
    expect(words({ trend: "notEnoughHistory" })).toBe("Not enough history yet");
    expect(words({ trend: "changed", change: 40_000_000, sinceEpochMs: NOW - 24 * HOUR })).toBe("Up 40 MB since yesterday");
    expect(words({ trend: "changed", change: -1_500_000_000, sinceEpochMs: NOW - 5 * HOUR })).toBe("Down 1.5 GB in the last 5 hours");
    expect(words({ trend: "rising", change: 112_000_000, sinceEpochMs: NOW - 72 * HOUR })).toBe("Rising: up 112 MB in the last 3 days");
    expect(words({ trend: "falling", change: -9_000_000_000, sinceEpochMs: NOW - 12 * HOUR })).toBe("Falling: down 9 GB in the last 12 hours");
    // A word of a later server claims nothing.
    expect(words({ trend: "wobbling" as never })).toBe("Not enough history yet");
  });

  it("writes sizes shortly", () => {
    expect([0, 999, 1_000, 999_600, 1_840_000_000, 412e9].map(formatBytes)).toEqual(["0 B", "999 B", "1 KB", "1 MB", "1.8 GB", "412 GB"]);
  });

  it("never shows a value that is not known as zero", () => {
    const rows = healthRows(health({ measures: [{ measure: "openFileCount", trend: "notEnoughHistory" }, { measure: "agentProcessCount", trend: "steady", value: 0, atEpochMs: NOW }] }), "day");
    expect(rows).toHaveLength(7);
    expect(rows.find((row) => row.name === "Open files")).toMatchObject({ value: null, words: "Not known on this server", chart: null });
    expect(rows.find((row) => row.name === "Agent processes")).toMatchObject({ value: "0", words: "Steady" });
    expect(healthRows(health(), "day")[0]).toMatchObject({ value: null, words: "Not measured yet" });
  });
});

describe("a chart", () => {
  it("has a scale that holds every value and does not blow up noise", () => {
    for (const values of [[0], [0, 1], [3], [168e6, 177e6], [40, 412], [411.2e9, 412.4e9], [2e6, 9e9]]) {
      const { from, step } = axis(values);
      expect(from, String(values)).toBeLessThanOrEqual(Math.min(...values));
      expect(from + 2 * step, String(values)).toBeGreaterThanOrEqual(Math.max(...values));
      expect((Math.max(...values) - Math.min(...values)) / (2 * step)).toBeLessThanOrEqual(1);
    }
    const near = axis([411.2e9, 412.4e9]);
    expect(1.2e9 / (2 * near.step)).toBeLessThan(.1);
    expect(near.from).toBeGreaterThan(0);
  });

  it("breaks its line at a restart and where samples are missing", () => {
    const at = (minutes: number, serverMemoryBytes: number) => ({ atEpochMs: NOW - minutes * 60_000, serverMemoryBytes });
    const row = healthRows(health({ points: [at(300, 5e6), at(295, 6e6), at(100, 7e6), at(95, 8e6), at(90, 2e6)], restartsAtEpochMs: [NOW - 92 * 60_000] }), "day")[0]!;
    expect(row.chart!.lines.map((line) => line.length)).toEqual([2, 2, 1]);
    // There is less history than was asked for, so it starts later.
    expect(row.chart!.start).toBe("5h ago");
    expect(row.chart!.lines[0]![0]!.x).toBe(0);
    expect(row.chart!.words).toBe("Between 2 MB and 8 MB in the last 5h. The server restarted once.");
  });
});

describe("what was left behind", () => {
  it("says that nothing was found, and what could not be looked at", () => {
    const checkedAtEpochMs = NOW - 3 * 60_000;
    expect(leftBehindView(health(), SNAPSHOT).notes).toEqual(["Not checked yet."]);
    expect(leftBehindView(health({ leftBehind: { items: [], notChecked: [], checkedAtEpochMs } }), SNAPSHOT).notes).toEqual(["Nothing found, checked 3m ago."]);
    expect(leftBehindView(health({ leftBehind: { items: [], notChecked: ["containers"], checkedAtEpochMs } }), SNAPSHOT).notes).toEqual(["Couldn't check containers: the container engine did not answer.", "Nothing else found, checked 3m ago."]);
  });

  it("shows names from outside as text and links only a run it knows", () => {
    const item = { kind: "processes", name: "node\u202e", count: 1, bytes: 5e6, sinceEpochMs: NOW, projectId: "proj-payments", title: "<b>x</b>" } as const;
    const [linked, other] = leftBehindView(health({ leftBehind: { items: [{ ...item, run: { kind: "fix", id: "run-07" } }, { ...item, kind: "volume" as never, run: { kind: "later" as never, id: "x" } }], notChecked: [] } }), SNAPSHOT).rows;
    expect(linked).toMatchObject({ what: "1 process", name: "node", size: "5 MB memory", from: "<b>x</b> · Payments API", href: "#/runs/proj-payments/fix/run-07" });
    expect(other).toMatchObject({ what: "Something else", href: null });
  });
});

describe("reading it from the server", () => {
  const port = (code: string) => daemonHealth(() => ({ connection: { call: async () => { throw new TermLoopControlError("x", code as never, undefined); } } as unknown as ControlConnection }));

  it("asks one method and says when the server is older", async () => {
    const call = vi.fn(async () => health());
    expect(await daemonHealth(() => ({ connection: { call } as unknown as ControlConnection })).get("week")).toMatchObject({ ok: true });
    expect(call.mock.calls).toEqual([["serverHealth.get", { span: "week" }]]);
    expect(await port("methodNotFound").get("day")).toMatchObject({ ok: false, message: expect.stringContaining("older version") });
    expect(await daemonHealth(() => null).get("day")).toMatchObject({ ok: false });
  });
});

describe("the page", () => {
  let root: Root;
  let container: HTMLElement;
  const settle = () => act(async () => { await vi.advanceTimersByTimeAsync(1_000); });
  const open = async (transport: TeamsTransport) => {
    window.history.replaceState(null, "", "#/health");
    const store = new ProjectionStore(transport);
    container = document.body.appendChild(document.createElement("div"));
    root = createRoot(container);
    act(() => { store.start(); root.render(createElement(App, { source: store })); });
    await settle();
  };
  const fixture = (kind: FixtureHealth) => createFixtureTransport({ scenario: "viewer", health: kind });
  const main = () => container.querySelector("main")!;

  beforeEach(() => {
    vi.useFakeTimers({ now: NOW });
    window.matchMedia ??= (() => ({ matches: false, addEventListener() {}, removeEventListener() {} })) as never;
  });
  afterEach(() => { act(() => root.unmount()); container.remove(); vi.useRealTimers(); });

  it("shows a viewer every measure and offers nothing that changes the server", async () => {
    await open(fixture("leaking"));
    expect([...main().querySelectorAll(".measure-row h4")].map((name) => name.textContent)).toEqual(["Server memory", "Agent memory", "Agent processes", "Open files", "Server data on disk", "Free disk space", "Free memory"]);
    expect(main().querySelectorAll(".left-row")).toHaveLength(4);
    expect(main().querySelector(".measure-words.leaking")!.textContent).toBe("Rising: up 112 MB in the last 12 hours");
    expect([...main().querySelectorAll("button:not(.menu-toggle)")].map((button) => button.textContent)).toEqual(["24 hours", "7 days"]);
    expect(container.querySelector('.nav-item[aria-current="page"]')!.textContent).toBe("Health");
  });

  it("reads the other span, and reads again every minute", async () => {
    const get = vi.fn(async (span: "day" | "week") => ({ ok: true as const, value: fixtureHealth("steady", span, Date.now()) }));
    await open({ ...fixture("steady"), health: { get } });
    expect(get.mock.calls).toEqual([["day"]]);
    act(() => main().querySelectorAll<HTMLButtonElement>(".segmented button")[1]!.click());
    await settle();
    expect(main().querySelector(".health-times")!.textContent).toBe("7 days agoNow");
    await act(async () => { await vi.advanceTimersByTimeAsync(60_000); });
    expect(get.mock.calls).toEqual([["day"], ["week"], ["week"]]);
  });

  it("says the value and time of a point chosen with the keys", async () => {
    await open(fixture("steady"));
    const plot = main().querySelector<HTMLElement>(".health-plot")!;
    act(() => plot.focus());
    const newest = plot.getAttribute("aria-valuetext")!;
    expect(newest).toMatch(/^\d+ MB, 2026-12-23 1[12]:\d\d UTC$/);
    act(() => { plot.dispatchEvent(new KeyboardEvent("keydown", { key: "Home", bubbles: true })); });
    expect(plot.getAttribute("aria-valuetext")).toContain("2026-12-22");
    expect(main().querySelector(".health-readout")!.textContent).toContain("2026-12-22");
    act(() => plot.blur());
    expect(main().querySelector(".health-readout")).toBeNull();
  });

  it("says so when the server is older, and keeps what it knew when it stops answering", async () => {
    let answer: "older" | "fine" | "silent" = "older";
    const get = async (span: "day" | "week") => answer === "fine" ? { ok: true as const, value: fixtureHealth("steady", span, Date.now()) } : { ok: false as const, message: answer === "older" ? "This server runs an older version." : "The server did not answer." };
    await open({ ...fixture("steady"), health: { get } });
    expect(main().textContent).toContain("older version");
    expect(main().querySelector(".measure-row, .segmented")).toBeNull();
    for (const next of ["fine", "silent"] as const) {
      answer = next;
      await act(async () => { await vi.advanceTimersByTimeAsync(60_000); });
      expect(main().querySelectorAll(".measure-row")).toHaveLength(7);
    }
    expect(main().querySelector('[role="alert"]')!.textContent).toBe("The server did not answer.");
  });
});
