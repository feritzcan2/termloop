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

async function open(scenario: "admin" | "viewer", hash: string, transport = createFixtureTransport({ scenario })) {
  window.history.replaceState(null, "", hash);
  const store = new ProjectionStore(transport);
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

  it("shows an admin what the setup agent does, and stays at the end until the reader leaves it", async () => {
    const transport = createFixtureTransport({ scenario: "admin", advanceAfterMs: null });
    const { get } = transport.runs!;
    let more = 0;
    vi.spyOn(transport.runs!, "get").mockImplementation(async (run) => {
      const answer = await get(run);
      if (!answer.ok || !answer.value.activity) return answer;
      const { activity } = answer.value;
      return { ok: true, value: { ...answer.value, activity: { ...activity, entries: [...activity.entries, ...Array.from({ length: more }, (_, index) => ({ kind: "said" as const, text: `Said ${index}`, atEpochMs: Date.now() }))] } } };
    });
    // jsdom has no layout: every entry is 100 high.
    const height = vi.spyOn(Element.prototype, "scrollHeight", "get").mockImplementation(function (this: Element) { return this.querySelectorAll(".run-activity > li").length * 100; });
    let changed = () => {};
    const subscribe = transport.subscribe.bind(transport);
    vi.spyOn(transport, "subscribe").mockImplementation((listener) => subscribe((event) => {
      if (event.kind === "snapshot") changed = () => listener({ ...event, snapshot: { ...event.snapshot, observedAtEpochMs: Date.now() } });
      listener(event);
    }));
    const read = async () => { more += 1; act(changed); await settle(); };
    await open("admin", "#/runs/proj-mobile/setup/setup-mobile", transport);
    const entries = () => [...main().querySelectorAll(".run-activity > li")];
    expect(main().querySelector(".run-headline")!.textContent).toBe("Setup agentRunning");
    expect(entries()).toHaveLength(10);
    expect(entries()[2]!.textContent).toContain("exit 1");
    expect(entries()[6]!.textContent).toContain("Submitted, but it did not work on the server: the tests need the Android SDK");
    expect(entries()[9]!.textContent).toMatch(/^\.\/gradlew test --offline1m 1\ds$/);
    expect(main().scrollTop).toBe(1_000);
    await read();
    expect(entries()).toHaveLength(11);
    expect(main().scrollTop).toBe(1_100);
    main().scrollTop = 200;
    main().dispatchEvent(new Event("scroll"));
    await read();
    expect(entries()).toHaveLength(12);
    expect(main().scrollTop).toBe(200);
    // At the end again; unfolding a long output keeps the reader there.
    main().scrollTop = 1_200;
    main().dispatchEvent(new Event("scroll"));
    const all = [...main().querySelectorAll("button")].find((button) => button.textContent === "Show all")!;
    expect(main().textContent).not.toContain("Posting.cs(41,17)");
    act(() => all.click());
    expect(main().textContent).toContain("Posting.cs(41,17)");
    await read();
    expect(main().scrollTop).toBe(1_200);
    height.mockRestore();
  });

  it("tells a viewer only what goes on", async () => {
    await open("viewer", "#/runs/proj-mobile/setup/setup-mobile");
    expect(main().querySelector("#run-activity")!.textContent).toBe("Now");
    expect(main().querySelector(".run-activity")!.textContent).toMatch(/^Running a command…1m 1\ds$/);
    expect(main().textContent).not.toContain("gradlew");
    await go("#/runs/proj-payments/setup/setup-payments");
    expect(main().textContent).toContain("Only admins see what it did.");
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
