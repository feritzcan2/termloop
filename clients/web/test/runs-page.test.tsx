// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ProjectionStore } from "../src/renderer/state/projection-store.js";
import { createFixtureTransport } from "../src/renderer/transport/fixture/fixture-transport.js";
import { App } from "../src/renderer/ui/App.js";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let container: HTMLElement;
const settle = () => act(async () => { await vi.advanceTimersByTimeAsync(1_000); });
const go = async (hash: string) => { act(() => { window.location.hash = hash; window.dispatchEvent(new HashChangeEvent("hashchange")); }); await settle(); };

async function open(scenario: "admin" | "viewer", hash: string) {
  window.history.replaceState(null, "", hash);
  const store = new ProjectionStore(createFixtureTransport({ scenario }));
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
  act(() => { store.start(); root.render(createElement(App, { source: store })); });
  await settle();
}

const main = () => container.querySelector("main")!;
const titles = () => [...main().querySelectorAll(".run-title a")].map((link) => link.textContent);

beforeEach(() => {
  vi.useFakeTimers({ now: Date.UTC(2026, 11, 23, 12, 0) });
  window.matchMedia ??= (() => ({ matches: false, addEventListener() {}, removeEventListener() {} })) as never;
});
afterEach(() => { act(() => root.unmount()); container.remove(); vi.useRealTimers(); });

describe("the runs page", () => {
  it("lists the running ones first and narrows by the link", async () => {
    await open("viewer", "#/runs");
    expect(main().querySelector(".group-head")?.textContent).toBe("Now");
    const all = titles().length;
    const result = main().querySelector<HTMLSelectElement>('select[id$="-result"]')!;
    act(() => { result.value = "waiting"; result.dispatchEvent(new Event("change", { bubbles: true })); });
    expect(window.location.hash).toBe("#/runs?result=waiting");
    await go(window.location.hash);
    expect(titles().length).toBeGreaterThan(0);
    expect(titles().length).toBeLessThan(all);
    expect(main().querySelector("button[class=button], form")).toBeNull();
  });

  it("leaves the Project to the switch, and shows every run of it when nothing matches", async () => {
    await open("viewer", "#/runs?project=proj-payments&agent=nobody");
    expect(main().querySelectorAll("select")).toHaveLength(2);
    expect(main().querySelector(".state-panel a")!.getAttribute("href")).toBe("#/runs?project=proj-payments");
    await go("#/runs?project=proj-payments");
    expect(titles().length).toBeGreaterThan(0);
    expect(main().querySelector(".runs")!.textContent).not.toContain("Payments API");
  });

  it("opens an old link where it is, so that going back does not bounce", async () => {
    await open("viewer", "#/work");
    expect(window.location.hash).toBe("#/work");
    expect(titles().length).toBeGreaterThan(0);
    await go("#/team/runtimes");
    expect(window.location.hash).toBe("#/team/runtimes");
    expect(main().textContent).toContain("Runtimes");
  });

  it("offers cancelling work that is not over to an admin only", async () => {
    const work = async (scenario: "admin" | "viewer") => {
      await open(scenario, "#/runs?result=running");
      const link = [...main().querySelectorAll<HTMLAnchorElement>(".run-title a")].find((value) => value.hash.includes("/work/"))!;
      await go(link.hash);
      expect(main().querySelector("#run-title")).not.toBeNull();
      return [...main().querySelectorAll("button")].filter((button) => button.textContent === "Cancel").length;
    };
    expect(await work("viewer")).toBe(0);
    act(() => root.unmount());
    container.remove();
    expect(await work("admin")).toBe(1);
  });
});
