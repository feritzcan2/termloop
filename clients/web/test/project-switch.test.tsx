// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ProjectionState } from "../src/renderer/state/projection-store.js";
import { switchHref } from "../src/renderer/state/project-choice.js";
import { parseRoute } from "../src/renderer/state/route.js";
import type { TeamsSnapshot } from "../src/renderer/state/teams-snapshot.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { createFixtureTransport } from "../src/renderer/transport/fixture/fixture-transport.js";
import { App } from "../src/renderer/ui/App.js";
import type { ProjectionSource } from "../src/renderer/ui/hooks.js";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const KEY = "termloop-teams.project";
const DEMO = demoSnapshot(Date.now());
/** The demo server with only these Projects. */
const only = (...ids: string[]): TeamsSnapshot => ({ ...DEMO, projects: DEMO.projects.filter(({ project }) => ids.includes(project.id)) });
const THREE = only("proj-catalog", "proj-orders", "proj-infra");

let root: Root | null = null;
let host: HTMLElement;
let narrow = false;

async function open(hash: string, snapshot: TeamsSnapshot | null = THREE, role: "admin" | "viewer" = "viewer") {
  window.history.replaceState(null, "", hash || window.location.pathname);
  let state: ProjectionState = {
    phase: "live", snapshot, message: null, retrying: false,
    identity: { kind: "reported", identity: { origin: "device", scope: role === "admin" ? "full" : "readOnly", device: { deviceId: "d".repeat(32), deviceName: "Laptop" } } },
  };
  const listeners = new Set<() => void>();
  const { setup } = createFixtureTransport({ scenario: "admin" });
  const source: ProjectionSource = { getState: () => state, subscribe: (listener) => { listeners.add(listener); return () => { listeners.delete(listener); }; }, setup };
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
  await act(async () => root!.render(createElement(App, { source })));
  return (next: TeamsSnapshot) => act(async () => { state = { ...state, snapshot: next }; for (const listener of listeners) listener(); });
}
function close() {
  if (root) act(() => root!.unmount());
  root = null;
  host?.remove();
}

const button = () => host.querySelector<HTMLButtonElement>(".switch-button")!;
const chosen = () => button().querySelector(".nav-label")!.textContent;
const choices = () => [...host.querySelectorAll<HTMLAnchorElement>(".switch-menu a")];
const choice = (name: string) => choices().find((link) => link.querySelector(".nav-label")!.textContent === name)!;
const rows = () => [...host.querySelectorAll(".side-nav .nav-label")].map((row) => row.textContent);
const press = (key: string) => act(async () => { document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true })); });
/** Does it and, when it changed the address, waits until the page was told. */
const settled = (change: () => void) => act(async () => {
  const before = window.location.href;
  const told = new Promise<void>((resolve) => window.addEventListener("hashchange", () => resolve(), { once: true }));
  change();
  if (window.location.href !== before) await told;
  await new Promise((resolve) => setTimeout(resolve, 20));
});
const click = (target: HTMLElement) => settled(() => target.click());
const go = (hash: string) => settled(() => { window.location.hash = hash; });
const choose = async (name: string) => { await click(button()); await click(choice(name)); };

beforeEach(() => {
  narrow = false;
  window.localStorage.clear();
  window.matchMedia = ((query: string) => ({ matches: narrow && query.includes("max-width"), addEventListener() {}, removeEventListener() {} })) as never;
});
afterEach(() => { close(); vi.restoreAllMocks(); });

describe("choosing another Project", () => {
  it.each([
    ["#/projects/a", "#/projects/b"],
    ["#/projects/a?attention&list&step=works", "#/projects/b?attention&list"],
    ["#/projects/a/workflow?change=t1", "#/projects/b/workflow"],
    ["#/projects/a/developers", "#/projects/b/developers"],
    ["#/projects/a/settings", "#/projects/b/settings"],
    ["#/runs?project=a", "#/runs?project=b"],
    ["#/runs?agent=x&project=a&change=t1&result=running", "#/runs?agent=x&project=b&result=running"],
    ["#/runs", "#/runs?project=b"],
    ["#/projects/a/changes/t1", "#/projects/b"],
    ["#/runs/a/check/r1", "#/projects/b"],
    ["#/runs/new", "#/projects/b"],
    ["#/", "#/projects/b"],
    ["#/agents", "#/projects/b"],
    ["#/agents/pr-reviewer", "#/projects/b"],
    ["#/tools", "#/projects/b"],
    ["#/github", "#/projects/b"],
    ["#/members", "#/projects/b"],
    ["#/runtimes", "#/projects/b"],
    ["#/add-project", "#/projects/b"],
  ])("leads from %s to %s, and to the overview for all of them", (from, to) => {
    expect(switchHref(parseRoute(from), "b")).toBe(to);
    expect(switchHref(parseRoute(from), null)).toBe("#/");
  });

  it("keeps the page and turns the menu to the other Project", async () => {
    await open("#/projects/proj-catalog/workflow");
    expect(chosen()).toBe("Catalog API");
    await choose("Orders API");
    expect(window.location.hash).toBe("#/projects/proj-orders/workflow");
    expect(chosen()).toBe("Orders API");
    expect(host.querySelector(".switch-menu")).toBeNull();
    expect(host.querySelector('.side-nav [aria-current="page"]')!.getAttribute("href")).toBe("#/projects/proj-orders/workflow");
    await choose("All projects");
    expect(window.location.hash).toBe("#/");
    expect(chosen()).toBe("All projects");
    expect(rows()).toEqual(["Overview", "Runs", "Agents", "GitHub", "Members", "Health", "Slack"]);
  });
});

describe("the remembered Project", () => {
  it("opens when the address names none, and stays on the server's pages", async () => {
    await open("#/projects/proj-orders/developers");
    await go("#/github");
    expect(chosen()).toBe("Orders API");
    close();
    await open("#/members");
    expect(chosen()).toBe("Orders API");
    close();
    await open("");
    expect(window.location.hash).toBe("#/projects/proj-orders");
    expect(chosen()).toBe("Orders API");
  });

  it("waits for the server's Projects before it opens", async () => {
    window.localStorage.setItem(KEY, "proj-orders");
    const update = await open("#/", null);
    expect(window.localStorage.getItem(KEY)).toBe("proj-orders");
    await update(THREE);
    expect(window.location.hash).toBe("#/projects/proj-orders");
  });

  it("gives way to the address", async () => {
    window.localStorage.setItem(KEY, "proj-orders");
    await open("#/projects/proj-catalog/workflow");
    expect(chosen()).toBe("Catalog API");
    expect(window.location.hash).toBe("#/projects/proj-catalog/workflow");
    expect(window.localStorage.getItem(KEY)).toBe("proj-catalog");
    await go("#/runs/proj-orders/check/r1");
    expect(chosen()).toBe("Orders API");
    // Every Project's runs, whatever was chosen; the choice itself is kept.
    await go("#/runs?result=running");
    expect(chosen()).toBe("All projects");
    await go("#/agents");
    expect(chosen()).toBe("Orders API");
  });

  it("is forgotten for all Projects", async () => {
    await open("#/projects/proj-orders");
    await choose("All projects");
    expect(window.localStorage.getItem(KEY)).toBeNull();
    close();
    await open("#/");
    expect(window.location.hash).toBe("#/");
    expect(chosen()).toBe("All projects");
  });

  it("falls back to all Projects once it is gone", async () => {
    window.localStorage.setItem(KEY, "proj-gone");
    await open("#/");
    expect(window.location.hash).toBe("#/");
    expect(chosen()).toBe("All projects");
    await go("#/projects/proj-gone/workflow");
    expect(host.querySelector("main")!.textContent).toContain("Project not found");
    expect(chosen()).toBe("All projects");
  });

  it("lasts the visit when storage is unavailable", async () => {
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => { throw new Error("denied"); });
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => { throw new Error("denied"); });
    await open("#/projects/proj-orders");
    await go("#/members");
    expect(chosen()).toBe("Orders API");
  });
});

describe("few Projects", () => {
  it("chooses the only one", async () => {
    await open("", only("proj-orders"));
    expect(window.location.hash).toBe("#/projects/proj-orders");
    await go("#/runs");
    expect(chosen()).toBe("Orders API");
    await go("#/agents");
    expect(chosen()).toBe("Orders API");
  });

  it("has no Project's rows without one, and lets an admin add it", async () => {
    await open("", only(), "admin");
    expect(chosen()).toBe("All projects");
    expect(rows()).toEqual(["Set up TermLoop", "Runs", "Agents", "GitHub", "Members", "Health", "Slack"]);
    await click(button());
    expect(choices().map((link) => link.getAttribute("href"))).toEqual(["#/", "#/add-project"]);
  });

  it("offers adding one only to those who may", async () => {
    await open("#/projects/proj-orders", THREE, "viewer");
    await click(button());
    expect(choice("Add project")).toBeUndefined();
    close();
    await open("#/projects/proj-orders", THREE, "admin");
    await click(button());
    expect(choice("Add project")!.getAttribute("href")).toBe("#/add-project");
  });
});

describe("the sign that a person is needed", () => {
  it("is about the other Projects on the switch, and about this one on Changes", async () => {
    await open("#/projects/proj-infra");
    expect(button().querySelector(".status-dot")!.textContent).toMatch(/\d+ needs? a person in other Projects/);
    expect(host.querySelector(".side-nav .status-dot")).toBeNull();
    close();
    await open("#/projects/proj-catalog", only("proj-catalog", "proj-infra"));
    expect(button().querySelector(".status-dot")).toBeNull();
    expect(host.querySelector(".side-nav .status-dot")!.textContent).toBe(", 1 needs a person");
    await click(button());
    expect(choice("All projects").textContent).toContain("1 needs you");
    expect(choice("Catalog API").querySelector(".status-dot")).not.toBeNull();
    expect(choice("Infrastructure").querySelector(".status-dot")).toBeNull();
  });
});

describe("the switch by keyboard", () => {
  it("opens on the current Project, walks with the arrows and gives the focus back", async () => {
    await open("#/projects/proj-orders");
    button().focus();
    await press("ArrowDown");
    expect(button().getAttribute("aria-expanded")).toBe("true");
    expect(document.activeElement).toBe(choice("Orders API"));
    expect(choice("Orders API").getAttribute("aria-current")).toBe("true");
    expect(choice("Orders API").querySelector("svg")).not.toBeNull();
    expect(choice("Catalog API").querySelector("svg")).toBeNull();
    await press("Home");
    expect(document.activeElement).toBe(choice("All projects"));
    await press("ArrowUp");
    expect(document.activeElement).toBe(choices().at(-1));
    await press("ArrowDown");
    expect(document.activeElement).toBe(choice("All projects"));
    await press("Escape");
    expect(host.querySelector(".switch-menu")).toBeNull();
    expect(document.activeElement).toBe(button());
    // Escape closed the switch only, not the page.
    expect(window.location.hash).toBe("#/projects/proj-orders");
  });

  it("closes when the press or the focus goes elsewhere", async () => {
    await open("#/projects/proj-orders");
    await click(button());
    await act(async () => { host.querySelector("main")!.dispatchEvent(new Event("pointerdown", { bubbles: true })); });
    expect(button().getAttribute("aria-expanded")).toBe("false");
    await click(button());
    await act(async () => host.querySelector<HTMLElement>(".side-nav a")!.focus());
    expect(host.querySelector(".switch-menu")).toBeNull();
  });

  it("is searched only where there are many", async () => {
    await open("#/projects/proj-orders");
    await click(button());
    expect(host.querySelector(".switch-menu input")).toBeNull();
    close();
    await open("#/projects/proj-orders", DEMO);
    await click(button());
    const input = host.querySelector<HTMLInputElement>(".switch-menu input")!;
    expect(document.activeElement).toBe(input);
    const type = (value: string) => act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await type("catal");
    expect(choices().map((link) => link.textContent)).toHaveLength(1);
    await press("ArrowDown");
    expect(document.activeElement).toBe(choice("Catalog API"));
    await type("nothing like it");
    expect(host.querySelector(".switch-menu")!.textContent).toContain("No Project matches");
  });
});

describe("the menu around it", () => {
  it("names the Project on the page while it is hidden", async () => {
    await open("#/projects/proj-orders/workflow");
    expect(host.querySelector(".page-project")).toBeNull();
    await click(host.querySelector<HTMLElement>(".menu-toggle")!);
    expect(host.querySelector<HTMLElement>(".menu")!.hidden).toBe(true);
    expect(host.querySelector(".page-project")!.textContent).toBe("Orders API");
    expect(host.querySelector(".page-project")!.getAttribute("href")).toBe("#/projects/proj-orders");
  });

  it("leads back from a page below, within the Project", async () => {
    await open("#/projects/proj-orders", THREE, "admin");
    await go("#/runtimes");
    expect(host.querySelector(".crumbs a")!.getAttribute("href")).toBe("#/agents");
    await press("Escape");
    expect(window.location.hash).toBe("#/agents");
    await go("#/agents");
    // The chosen Project's assistant adds an agent, not the first one's.
    expect(host.querySelector(".page-tools .button:not(.quiet)")!.getAttribute("href")).toBe("#/projects/proj-orders/workflow?ask=new-agent");
    await press("Escape");
    expect(window.location.hash).toBe("#/projects/proj-orders");
    await go("#/runs/new");
    expect(host.querySelector(".crumbs a")!.getAttribute("href")).toBe("#/runs?project=proj-orders");
  });

  it("puts the switch on top and the Project's main pages below on a phone, the rest in the drawer", async () => {
    narrow = true;
    await open("#/projects/proj-orders");
    expect(host.querySelector(".top-bar .switch-button")).not.toBeNull();
    expect(host.querySelectorAll(".switch-button, .account-button, .menu-toggle")).toHaveLength(3);
    const below = () => [...host.querySelectorAll(".bottom-bar a")].map((link) => link.getAttribute("href"));
    expect(below()).toEqual(["#/projects/proj-orders", "#/projects/proj-orders/requests", "#/projects/proj-orders/workflow", "#/projects/proj-orders/developers", "#/runs?project=proj-orders"]);
    const drawer = host.querySelector<HTMLElement>(".menu")!;
    expect(drawer.hidden).toBe(true);
    await click(host.querySelector<HTMLElement>(".menu-toggle")!);
    expect(drawer.hidden).toBe(false);
    expect(drawer.contains(document.activeElement)).toBe(true);
    await press("Escape");
    expect(drawer.hidden).toBe(true);
    expect(document.activeElement).toBe(host.querySelector(".menu-toggle"));
    await go("#/");
    expect(below()).toEqual(["#/", "#/runs"]);
  });
});
