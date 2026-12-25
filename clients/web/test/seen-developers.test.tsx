// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { DeveloperDto, DeveloperListResult } from "@termloop/contract/current";
import type { ProjectionState } from "../src/renderer/state/projection-store.js";
import type { Route } from "../src/renderer/state/route.js";
import { markDevelopersSeen, newDevelopers } from "../src/renderer/state/seen-developers.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { DevelopersView } from "../src/renderer/ui/Developers.js";
import { Shell } from "../src/renderer/ui/Shell.js";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const PROJECT = "proj-catalog";
const NOW = Date.UTC(2026, 11, 23, 12, 0);
const person = (login: string, more: Partial<DeveloperDto> = {}): DeveloperDto => ({ login, bot: false, enabled: false, openPullRequests: 1, ...more });
const listed = (developers: DeveloperDto[], more: Partial<DeveloperListResult> = {}): DeveloperListResult => ({ projectId: PROJECT, onlyEnabled: true, developers, ...more });

let root: Root;
let host: HTMLElement;
beforeEach(() => {
  window.localStorage.clear();
  window.matchMedia ??= vi.fn(() => ({ matches: false, addEventListener() {}, removeEventListener() {} })) as never;
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
});
afterEach(() => { act(() => root.unmount()); host.remove(); vi.restoreAllMocks(); });

function show(developers: readonly DeveloperDto[], view: "workflow" | "developers", admin = true) {
  const snapshot = demoSnapshot(NOW);
  const projects = snapshot.projects.map((value) => value.project.id === PROJECT ? { ...value, developers: { projectId: PROJECT, onlyEnabled: true, developers: [...developers] } } : value);
  const state: ProjectionState = { phase: "live", snapshot: { ...snapshot, projects }, message: null, retrying: false, identity: { kind: "unreported" } };
  const page = view === "developers" ? createElement(DevelopersView, { project: projects.find((value) => value.project.id === PROJECT)!, unread: false, edit: { port: {} as never, connected: true }, now: NOW }) : null;
  act(() => root.render(createElement(Shell, { state, route: { view, projectId: PROJECT } as Route, projectId: PROJECT, account: undefined, canAddProject: admin, children: page })));
}
const badge = () => host.querySelector(".nav-added .visually-hidden")?.textContent ?? null;

describe("developers nobody decided about", () => {
  it("are people who are off and were not looked at", () => {
    const list = [person("Dana"), person("octo", { enabled: true }), person("acme-bot", { bot: true })];
    expect([...newDevelopers(listed(list))]).toEqual(["dana"]);
    markDevelopersSeen(listed(list));
    expect(newDevelopers(listed([...list, person("lee")]))).toEqual(new Set(["lee"]));
    expect(newDevelopers(listed(list, { projectId: "another" })).size).toBe(1);
    // Agents work for everybody there, so nobody waits for a decision.
    expect(newDevelopers(listed(list, { projectId: "another", onlyEnabled: false })).size).toBe(0);
  });

  it("are nobody when the browser keeps nothing", () => {
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => { throw new Error("denied"); });
    expect(newDevelopers(listed([person("dana")])).size).toBe(0);
  });

  it("are counted in the menu until an admin opens the page, which names them", () => {
    show([person("dana"), person("lee")], "workflow");
    expect(badge()).toBe(", 2 new");
    show([person("dana"), person("lee")], "developers");
    expect(badge()).toBeNull();
    expect(host.querySelectorAll(".developer-new")).toHaveLength(2);
    show([person("dana"), person("lee")], "workflow");
    expect(badge()).toBeNull();
    show([person("dana"), person("lee"), person("sam")], "workflow");
    expect(badge()).toBe(", 1 new");
  });

  it("are not counted for a viewer", () => {
    show([person("dana")], "workflow", false);
    expect(badge()).toBeNull();
  });
});
