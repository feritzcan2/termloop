// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TermLoopControlError, type DeveloperListResult } from "@termloop/contract/current";
import type { ControlConnection } from "../src/renderer/access/access-connection.js";
import { overview, projectBoard } from "../src/renderer/model/board-model.js";
import { projectChanges } from "../src/renderer/model/change-model.js";
import { changePathOf } from "../src/renderer/model/change-path.js";
import { everyoneOff, openWords } from "../src/renderer/model/developer-model.js";
import { flowChanges } from "../src/renderer/model/flow-changes.js";
import { lineCounts, needsYou } from "../src/renderer/model/line-changes.js";
import { nextActor } from "../src/renderer/model/next-actor.js";
import { OFF_WORDS } from "../src/renderer/model/off-change.js";
import type { ConnectionIdentity } from "../src/renderer/state/decision.js";
import type { DevelopersPort } from "../src/renderer/state/developers.js";
import { ProjectionStore } from "../src/renderer/state/projection-store.js";
import type { TeamsProjectSnapshot } from "../src/renderer/state/teams-snapshot.js";
import { loadDaemonSnapshot, type DashboardReads } from "../src/renderer/transport/daemon/daemon-snapshot.js";
import { daemonDevelopers } from "../src/renderer/transport/daemon/developers.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { createFixtureTransport } from "../src/renderer/transport/fixture/fixture-transport.js";
import { AddProjectView } from "../src/renderer/ui/AddProject.js";
import { App } from "../src/renderer/ui/App.js";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = Date.UTC(2026, 11, 23, 12, 0);
const SNAPSHOT = demoSnapshot(NOW);
const project = (id: string) => SNAPSHOT.projects.find((value) => value.project.id === id)!;
const CATALOG = project("proj-catalog");
const MAILER = project("proj-mailer");
const OFF = ["task-catalog-tags", "task-catalog-bulk", "task-catalog-deps"];
const ADMIN: ConnectionIdentity = { origin: "device", scope: "full", device: { deviceId: "a".repeat(32), deviceName: "Dana" } };
const VIEWER: ConnectionIdentity = { origin: "device", scope: "readOnly", device: { deviceId: "b".repeat(32), deviceName: "Laptop" } };

describe("changes whose developer is off", () => {
  const changes = projectChanges(CATALOG);
  const off = changes.filter((change) => change.off);

  it("are the ones the server names, and need nobody", () => {
    expect(off.map((change) => change.taskId)).toEqual(OFF);
    for (const change of off) {
      expect(change).toMatchObject({ verdict: "off", attention: null, stop: null, decisionBasis: null });
      expect(needsYou(change)).toBe(false);
      expect(nextActor(change)).toBeNull();
      expect(change.lines[0]).toMatchObject({ word: OFF_WORDS, tone: "off", needs: false });
    }
    // What was answered before stays.
    expect(off[1]!.steps[0]).toMatchObject({ state: "blocked", evidence: expect.stringContaining("price of zero") });
    expect(overview(SNAPSHOT).needsPerson.some((change) => change.off)).toBe(false);
  });

  it("are listed apart and counted neither under way nor waiting", () => {
    const board = projectBoard(CATALOG);
    expect(board.columns.at(-1)).toMatchObject({ id: "off", attentionCount: 0 });
    expect(board.columns.at(-1)!.changes.map((change) => change.taskId).sort()).toEqual([...OFF].sort());
    expect(board).toMatchObject({ changeCount: 6, attentionCount: 1, everyoneOff: false });
    expect(flowChanges(CATALOG, changePathOf(CATALOG), NOW)).toMatchObject({ moving: 2, needs: 1, done: 1 });
    expect(lineCounts(changes).steps.get("pr-review")).toMatchObject({ passed: 1, no: 1, checking: 1, waiting: 0 });
    expect(lineCounts(changes).reached).toEqual([3, 1]);
    expect(lineCounts(changes).off).toEqual([3, 0]);
    // Where nothing else is listed, they come first.
    expect(projectBoard(MAILER).columns[0]).toMatchObject({ id: "off", changes: { length: 3 } });
  });

  it("do not exist without the flag", () => {
    const orders = project("proj-orders");
    expect(orders.runtime!.offTaskIds).toBeUndefined();
    expect(projectChanges(orders).some((change) => change.off)).toBe(false);
    expect(projectBoard(orders).columns.some((column) => column.id === "off")).toBe(false);
    expect([orders, CATALOG, MAILER].map(everyoneOff)).toEqual([false, false, true]);
  });

  it("says what turning on starts", () => {
    expect(openWords({ openPullRequests: 2 }, true)).toBe("Turning on starts 2 open pull requests");
    expect(openWords({ openPullRequests: 1 }, true)).toBe("Turning on starts 1 open pull request");
    expect(openWords({ openPullRequests: 1 }, false)).toBe("1 open pull request");
    expect(openWords({ openPullRequests: 0 }, true)).toBe("No open pull requests");
  });
});

describe("on the pages", () => {
  let root: Root | null = null;
  let host: HTMLElement;
  const settle = () => act(async () => { await vi.advanceTimersByTimeAsync(1_000); });
  const go = async (hash: string) => { act(() => { window.location.hash = hash; window.dispatchEvent(new HashChangeEvent("hashchange")); }); await settle(); };
  const main = () => host.querySelector("main")!;
  const rows = () => [...main().querySelectorAll<HTMLElement>(".developer-row")];
  const logins = () => rows().map((row) => row.querySelector(".developer-login")!.textContent);
  const row = (login: string) => rows().find((value) => value.textContent!.startsWith(login))!;
  const button = (login: string) => row(login).querySelector<HTMLButtonElement>('[role="switch"]')!;

  async function open(scenario: "admin" | "viewer", hash: string, port?: DevelopersPort) {
    window.history.replaceState(null, "", hash);
    const transport = createFixtureTransport({ scenario });
    const store = new ProjectionStore(port ? { ...transport, developers: port } : transport);
    host = document.body.appendChild(document.createElement("div"));
    root = createRoot(host);
    act(() => { store.start(); root!.render(createElement(App, { source: store })); });
    await settle();
  }

  beforeEach(() => {
    vi.useFakeTimers({ now: NOW });
    window.matchMedia ??= (() => ({ matches: false, addEventListener() {}, removeEventListener() {} })) as never;
  });
  afterEach(() => { act(() => root?.unmount()); root = null; host.remove(); vi.useRealTimers(); });

  it("lists developers, those on first, with a named switch for an admin", async () => {
    await open("admin", "#/projects/proj-catalog/developers");
    expect(logins().slice(0, 4)).toEqual(["Dana-K", "devon", "lea", "renovate[bot] bot"]);
    expect(row("lea").textContent).toContain("Turning on starts 2 open pull requests");
    expect(row("lea").textContent).toMatch(/Last opened \d+h( \d+m)? ago/);
    expect(row("Dana-K").textContent).toContain("1 open pull request");
    expect(button("lea").getAttribute("aria-checked")).toBe("false");
    expect(document.getElementById(button("lea").getAttribute("aria-labelledby")!)!.textContent).toBe("lea");
    expect(button("Dana-K").getAttribute("aria-checked")).toBe("true");
    expect(main().textContent).toContain("Turning one off lets running work finish.");
  });

  it("keeps a row in its place while it is switched, and starts its changes", async () => {
    await open("admin", "#/projects/proj-catalog/developers");
    const before = logins();
    act(() => button("mira-k").click());
    expect(button("mira-k").getAttribute("aria-checked")).toBe("true");
    act(() => button("lea").click());
    await settle();
    expect(logins()).toEqual(before);
    expect(button("lea").getAttribute("aria-checked")).toBe("true");
    expect(row("lea").textContent).toContain("2 open pull requests");
    expect(row("lea").textContent).not.toContain("Turning on");
    await go("#/projects/proj-catalog/changes/task-catalog-tags");
    expect(main().textContent).toContain("Checking");
    expect(main().textContent).not.toContain(OFF_WORDS);
    await go("#/projects/proj-catalog/developers");
    expect(logins().slice(0, 4)).toEqual(["Dana-K", "lea", "devon", "mira-k"]);
  });

  it("goes back and says why when a switch failed", async () => {
    await open("admin", "#/projects/proj-catalog/developers", { ...createFixtureTransport({ scenario: "admin" }).developers!, setEnabled: async () => ({ ok: false, message: "The server refused it: try later" }) });
    act(() => button("lea").click());
    expect(button("lea").getAttribute("aria-checked")).toBe("true");
    await settle();
    expect(button("lea").getAttribute("aria-checked")).toBe("false");
    const alert = main().querySelector('[role="alert"]')!;
    expect(alert.textContent).toBe("The server refused it: try later");
    expect(button("lea").getAttribute("aria-describedby")).toContain(alert.id);
  });

  it("finds one by name", async () => {
    await open("admin", "#/projects/proj-catalog/developers");
    const search = main().querySelector<HTMLInputElement>('input[type="search"]')!;
    const type = (value: string) => act(() => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(search, value);
      search.dispatchEvent(new Event("input", { bubbles: true }));
    });
    type("RENO");
    expect(logins()).toEqual(["renovate[bot] bot"]);
    type("nobody");
    expect(main().textContent).toContain("No developer matches");
    await go("#/projects/proj-mailer/developers");
    expect(main().querySelector('input[type="search"]')).toBeNull();
  });

  it("shows a viewer On and Off as text", async () => {
    await open("viewer", "#/projects/proj-catalog/developers");
    expect(main().querySelector('[role="switch"]')).toBeNull();
    expect(row("Dana-K").textContent).toMatch(/On$/);
    expect(row("lea").textContent).toMatch(/2 open pull requests.*Off$/);
    expect(main().textContent).not.toContain("Turning on starts");
  });

  it("has no switches where agents work for everyone", async () => {
    await open("admin", "#/projects/proj-payments/developers");
    expect(main().textContent).toContain("Works for everyone's pull requests");
    expect(main().querySelector('[role="switch"]')).toBeNull();
  });

  it("is reached from the Project, and Escape leads back", async () => {
    await open("viewer", "#/projects/proj-catalog");
    expect(host.querySelector('.side-nav a[href="#/projects/proj-catalog/developers"]')).not.toBeNull();
    await go("#/projects/proj-catalog/developers");
    expect(host.querySelector('.side-nav [aria-current="page"] .nav-label')!.textContent).toBe("Developers");
    act(() => { window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" })); });
    expect(window.location.hash).toBe("#/projects/proj-catalog");
  });

  it("says once that everyone is off, on both pages", async () => {
    for (const hash of ["#/projects/proj-mailer", "#/projects/proj-mailer?list", "#/projects/proj-mailer/workflow"]) {
      await open("viewer", hash);
      const line = main().querySelectorAll(".everyone-off");
      expect(line).toHaveLength(1);
      expect(line[0]!.querySelector("a")!.getAttribute("href")).toBe("#/projects/proj-mailer/developers");
      act(() => root!.unmount());
      host.remove();
    }
    await open("viewer", "#/projects/proj-catalog");
    expect(main().querySelector(".everyone-off")).toBeNull();
  });

  it("reads off in the list, on the Workflow page and on the change's own page", async () => {
    await open("admin", "#/projects/proj-catalog?list");
    const group = main().querySelector(".column-off")!;
    expect(group.querySelectorAll(".change-row")).toHaveLength(3);
    for (const item of group.querySelectorAll(".change-row")) expect(item.querySelector(".next-actor")!.textContent).toBe(OFF_WORDS);
    await go("#/projects/proj-catalog/workflow?change=task-catalog-tags");
    expect(main().querySelector(".lines-head")!.textContent).toContain(OFF_WORDS);
    expect(main().querySelector(".flow-counts")!.textContent).toBe("2 changes under way, 1 needs you");
    await go("#/projects/proj-catalog/changes/task-catalog-bulk");
    expect(main().querySelector(".properties")!.textContent).toContain(OFF_WORDS);
    expect(main().querySelector('.detail-head a[href="#/projects/proj-catalog/developers"]')).not.toBeNull();
    for (const text of ["Needs you", "needs a person", "Decide by hand", "Run again"]) expect(main().textContent).not.toContain(text);
  });

  it("sends an admin there once a Project was added, when everyone starts off", async () => {
    const added = { id: "proj-new", name: "Payments API", folder_path: "/srv/payments" };
    const fixture = createFixtureTransport({ scenario: "admin" }).setup!;
    for (const developersStartOff of [true, false]) {
      host = document.body.appendChild(document.createElement("div"));
      root = createRoot(host);
      const setup = { ...fixture, finish: async () => ({ ok: true, value: { sourceCreated: true, developersStartOff, pipelineName: "Main only", branches: ["main"] } }) as const };
      act(() => root!.render(createElement(AddProjectView, { setup, connected: true, initialProject: added })));
      await settle();
      act(() => [...host.querySelectorAll("button")].find((value) => value.textContent === "Finish setup")!.click());
      await settle();
      expect(host.textContent).toContain("Payments API is set up");
      expect(host.querySelector('a[href="#/projects/proj-new/developers"]') !== null).toBe(developersStartOff);
      if (developersStartOff) { act(() => root!.unmount()); host.remove(); }
    }
  });

  it("offers a viewer no link to turn the developer on", async () => {
    await open("viewer", "#/projects/proj-catalog/changes/task-catalog-tags");
    expect(main().querySelector(".detail-head")!.textContent).toContain("until an admin turns its developer on");
    expect(main().querySelector(".detail-head a")).toBeNull();
  });
});

describe("through the daemon", () => {
  const LISTED: DeveloperListResult = CATALOG.developers!;

  function reads(answer: () => Promise<unknown>, served: TeamsProjectSnapshot): { reads: DashboardReads; asked: string[] } {
    const asked: string[] = [];
    const call = async (method: string) => {
      asked.push(method);
      switch (method) {
        case "project.list": return [served.project];
        case "session.list": return [];
        case "teamAgent.list": return SNAPSHOT.teamAgents;
        case "task.list": return { items: served.tasks, next_cursor: null };
        case "playbook.get": return { playbook: served.playbook, stateRevision: 1 };
        case "playbook.runtime": return served.runtime;
        case "taskSource.list": return { sources: [], pullRequestSources: served.pullRequestSources, stateRevision: 1, observationSequence: 1 };
        case "taskSource.candidateList": return { pullRequestCandidates: served.pullRequestCandidates };
        case "developer.list": return answer();
        default: throw new Error(method);
      }
    };
    return { reads: { call } as unknown as DashboardReads, asked };
  }
  const refused = (code: "methodNotFound" | "capabilityDenied") => async () => { throw new TermLoopControlError("no", code, undefined); };

  it("reads the list only for a Project with the flag or whose workflow writes to them", async () => {
    const flagged = reads(async () => LISTED, CATALOG);
    expect((await loadDaemonSnapshot(flagged.reads, () => NOW)).projects[0]!.developers).toEqual(LISTED);
    const writes = reads(async () => LISTED, project("proj-orders"));
    expect((await loadDaemonSnapshot(writes.reads, () => NOW)).projects[0]!.developers).toEqual(LISTED);
    const plain = reads(async () => LISTED, project("proj-payments"));
    expect((await loadDaemonSnapshot(plain.reads, () => NOW)).projects[0]!.developers).toBeUndefined();
    expect(plain.asked).not.toContain("developer.list");
  });

  it("takes a server without the list as one that works for everyone, and tells a refusal", async () => {
    const older = await loadDaemonSnapshot(reads(refused("methodNotFound"), CATALOG).reads, () => NOW);
    expect(older.projects[0]!.developers).toBeUndefined();
    expect(older.unavailable).toBeUndefined();
    const denied = await loadDaemonSnapshot(reads(refused("capabilityDenied"), CATALOG).reads, () => NOW);
    expect(denied.unavailable).toEqual([{ method: "developer.list", projectIds: ["proj-catalog"] }]);
  });

  it("switches for an admin only, and says what went wrong", async () => {
    const sent: unknown[] = [];
    let reloads = 0;
    const port = (identity: ConnectionIdentity, fail?: TermLoopControlError) => daemonDevelopers(() => ({
      connection: { scope: identity.scope, call: async (method: string, params: unknown) => { sent.push([method, params]); if (fail) throw fail; return LISTED; } } as unknown as ControlConnection, identity,
    }), () => { reloads += 1; });
    expect(await port(VIEWER).setEnabled("p", "lea", true)).toMatchObject({ ok: false });
    expect(sent).toEqual([]);
    expect(await port(ADMIN).setEnabled("p", "lea", true)).toEqual({ ok: true, value: LISTED });
    expect(sent).toEqual([["developer.setEnabled", { projectId: "p", login: "lea", enabled: true }]]);
    sent.length = 0;
    expect(await port(VIEWER).setContact("p", "lea", "Slack", "Lea")).toMatchObject({ ok: false });
    await port(ADMIN).setContact("p", "lea", "Slack", "Lea Moreau");
    await port(ADMIN).setContact("p", "lea", "Slack", null);
    expect(sent).toEqual([["developer.contactSet", { projectId: "p", login: "lea", service: "Slack", name: "Lea Moreau" }], ["developer.contactSet", { projectId: "p", login: "lea", service: "Slack" }]]);
    reloads = 1;
    expect(await port(ADMIN, new TermLoopControlError("older", "methodNotFound", undefined)).setContact("p", "lea", "Slack", "Lea")).toEqual({ ok: false, message: "This server is older and cannot do this yet." });
    reloads = 1;
    expect(await port(ADMIN, new TermLoopControlError("gone", "notFound", undefined)).setEnabled("p", "x", true)).toEqual({ ok: false, message: "The server does not know this developer any more." });
    expect(reloads).toBe(2);
    expect(await daemonDevelopers(() => null, () => {}).setEnabled("p", "lea", true)).toMatchObject({ ok: false });
  });
});
