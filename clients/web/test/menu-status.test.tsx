// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ActiveLine } from "../src/renderer/model/active-work.js";
import { MenuStatus, useCalm } from "../src/renderer/ui/MenuStatus.js";

const NOW = Date.UTC(2026, 11, 24, 12, 0);
const line = (key: string, since: number | null, waits = false): ActiveLine => ({ key, words: `Reviewing ${key}`, title: "", href: `#/${key}`, waits, since });
let host: HTMLElement;
let root: Root;

function Calm({ lines }: { lines: readonly ActiveLine[] }) {
  return createElement(MenuStatus, { active: useCalm(lines), runsHref: "#/runs", missing: [], now: Date.now() });
}

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  vi.useFakeTimers({ now: NOW });
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
});
afterEach(() => { act(() => root.unmount()); host.remove(); vi.useRealTimers(); });

const show = (lines: readonly ActiveLine[]) => act(() => root.render(createElement(Calm, { lines })));
const pass = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
const said = () => [...host.querySelectorAll("li")].map(({ textContent }) => textContent);

it("shows a run once it lasted a moment, and never one that is over before", async () => {
  await show([line("old", NOW - 5 * 60_000), line("new", NOW - 500), line("short", NOW)]);
  expect(said()).toEqual(["Reviewing old5m"]);
  await pass(1_000);
  await show([line("old", NOW - 5 * 60_000), line("new", NOW - 500)]);
  await pass(600);
  expect(said()).toEqual(["Reviewing old5m", "Reviewing new"]);
  // A server whose clock is ahead, and one that waits, count from when they were seen.
  await show([line("ahead", NOW + 60_000), line("waits", null, true)]);
  expect(said()).toEqual([]);
  await pass(2_100);
  expect(said()).toHaveLength(2);
});

it("is not there with nothing to say, and leads to the rest of many", async () => {
  await show([]);
  expect(host.innerHTML).toBe("");
  await show([1, 2, 3, 4, 5, 6].map((id) => line(`${id}`, NOW - 60_000)));
  expect(said().at(-1)).toBe("2 more");
  expect(host.querySelectorAll("li")).toHaveLength(5);
  expect(host.querySelector(".menu-status-more")!.getAttribute("href")).toBe("#/runs");
});
