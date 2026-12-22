// @vitest-environment jsdom

import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import type { AgentStatus, Project, Session } from "../src/renderer/model.js";
import {
  AllProjectsRail,
  agentsWaitingInOtherProjects,
  allProjectsAgentCounts,
  allProjectsAgents,
  type AllProjectsRailProps,
} from "../src/renderer/ui/AllProjectsRail.js";
import { WorkspaceViewSwitch } from "../src/renderer/ui/WorkspaceViewSwitch.js";
import { AllProjectsMenuItem, AllProjectsTriggerCopy, allProjectsScopeSummary } from "../src/renderer/ui/AllProjectsScope.js";

/// Mid-afternoon local time, so "today" means the same in every time zone.
const NOW = new Date(2026, 11, 22, 15).getTime();

function project(id: string, name: string): Project {
  return { id, name, folder_path: `/repo/${id}` } as Project;
}

function agent(id: string, projectId: string, overrides: Partial<Session> = {}): Session {
  return {
    id,
    project_id: projectId,
    name: id,
    kind: "Agent",
    lifecycle_state: "running",
    runtime_epoch: 1,
    archived_at_epoch_ms: null,
    resume_failure_reason: null,
    retryable: false,
    closable: false,
    forkable: false,
    ask_to_source_session_id: null,
    run_configuration_id: null,
    process: {
      program: "/usr/local/bin/claude",
      args: [],
      cwd: `/repo/${projectId}`,
      agent_id: "claude",
      template_ref: "builtin.agent.interactive",
      template_version: null,
    },
    ...overrides,
  } as Session;
}

function status(sessionId: string, value: AgentStatus["status"], observedAtEpochMs = NOW): AgentStatus {
  return { sessionId, status: value, source: "hook", observedAtEpochMs };
}

const alpha = project("alpha", "Alpha");
const beta = project("beta", "Beta");
const gamma = project("gamma", "Gamma");

const waiting = agent("waiting", "beta");
const reviewing = agent("reviewing", "gamma");
const working = agent("working", "alpha");
const resting = agent("resting", "alpha");
const old = agent("old", "beta");
const stopped = agent("stopped", "gamma", { lifecycle_state: "exited", closable: true });
const sessions = [resting, stopped, working, old, reviewing, waiting];
const statuses = [
  status(waiting.id, "awaitingInput"),
  status(reviewing.id, "idle"),
  status(working.id, "working"),
  status(resting.id, "idle"),
  status(old.id, "idle", NOW - 60 * 60 * 1_000),
];
const statusesById = new Map(statuses.map((value) => [value.sessionId, value]));
const reviewReadySessionIds = new Set([reviewing.id]);

function groupIds(view: ReturnType<typeof allProjectsAgents>): Array<[string, string[]]> {
  return view.groups.map((group) => [group.project.id, group.rows.map((row) => row.session.id)]);
}

function railProps(overrides: Partial<AllProjectsRailProps> = {}): AllProjectsRailProps {
  return {
    projects: [alpha, beta, gamma],
    sessions,
    selectedProjectId: "alpha",
    selectedSession: undefined,
    visibleSessionIds: new Set(),
    statusesById,
    reviewReadySessionIds,
    collapsedProjectIds: [],
    toggleProjectGroup: () => {},
    menuSessionId: undefined,
    openSession: () => {},
    openSessionMenu: () => {},
    dismissSession: () => {},
    resumeSession: () => {},
    archiveSession: () => {},
    searchOpen: false,
    setSearchOpen: () => {},
    nowEpochMs: NOW,
    ...overrides,
  };
}

async function renderRail(props: AllProjectsRailProps): Promise<{ container: HTMLElement; root: Root }> {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  await act(async () => root.render(createElement(AllProjectsRail, props)));
  return { container, root };
}

function groupRowIds(container: HTMLElement, projectId: string): string[] {
  return [...container.querySelectorAll(`[data-all-projects-group="${projectId}"] [data-session-id]`)]
    .map((row) => row.getAttribute("data-session-id") ?? "");
}

describe("agents across all Projects", () => {
  it("groups agents by Project in the caller's order, most urgent first within each", () => {
    const view = allProjectsAgents({
      projects: [alpha, beta, gamma],
      sessions,
      statusesById,
      reviewReadySessionIds,
      nowEpochMs: NOW,
    });

    expect(groupIds(view)).toEqual([
      ["alpha", ["working", "resting"]],
      ["beta", ["waiting", "old"]],
      ["gamma", ["reviewing", "stopped"]],
    ]);
    expect(view.groups.map((group) => group.attentionCount)).toEqual([0, 1, 1]);
    expect(view.groups.flatMap((group) => group.rows.filter((row) => row.quiet).map((row) => row.session.id))).toEqual(["old", "stopped"]);
    expect(view.agentCount).toBe(6);
  });

  it("also lists the same rows under one group per non-empty state, most urgent first", () => {
    const view = allProjectsAgents({
      projects: [alpha, beta, gamma],
      sessions,
      statusesById,
      reviewReadySessionIds,
      nowEpochMs: NOW,
    });

    expect(view.sections.map((section) => [section.state, section.rows.map((row) => row.session.id)])).toEqual([
      ["actionNeeded", ["waiting", "reviewing"]],
      ["inProgress", ["working"]],
      ["resting", ["resting"]],
      ["earlierToday", ["old"]],
      ["stopped", ["stopped"]],
    ]);
  });

  it("splits agents idle for over ten minutes by the day they were last active, newest first", () => {
    const at = (day: number, hour: number) => new Date(2026, 11, day, hour).getTime();
    const ids = ["morning", "noon", "midnight", "yesterday", "weekStart", "beforeWeek", "unknown", "remembered"];
    const view = allProjectsAgents({
      projects: [alpha],
      sessions: ids.map((id) => agent(id, "alpha")),
      statusesById: new Map([
        status("morning", "idle", at(22, 9)),
        status("noon", "idle", at(22, 12)),
        status("midnight", "idle", at(22, 0)),
        status("yesterday", "idle", at(21, 23)),
        status("weekStart", "idle", at(15, 0)),
        status("beforeWeek", "idle", at(14, 23)),
        status("unknown", "idle", 0),
        status("remembered", "idle", 0),
      ].map((value) => [value.sessionId, value])),
      reviewReadySessionIds: new Set(),
      favoriteSessionIds: new Set(["morning"]),
      rememberedActivityBySessionId: new Map([["remembered", at(20, 12)]]),
      nowEpochMs: NOW,
    });
    expect(view.sections.map((section) => [section.state, section.rows.map((row) => row.session.id)])).toEqual([
      ["earlierToday", ["morning", "noon", "midnight"]],
      ["lastWeek", ["yesterday", "remembered", "weekStart"]],
      ["older", ["beforeWeek", "unknown"]],
    ]);
    expect(view.sections.map((section) => section.rows.every((row) => row.quiet))).toEqual([false, true, true]);
    expect(view.groups[0]!.rows.every((row) => row.quiet)).toBe(true);
  });

  it("goes by the daemon's last activity, not by a restart that renewed every status", () => {
    const at = (day: number, hour: number) => new Date(2026, 11, day, hour).getTime();
    const resumed = (id: string, lastActivityAtEpochMs: number | null | undefined) =>
      ({ ...status(id, "idle", NOW), ...(lastActivityAtEpochMs === undefined ? {} : { lastActivityAtEpochMs }) }) as AgentStatus;
    const ids = ["today", "lastWeek", "older", "noRecord", "olderDaemon"];
    const view = allProjectsAgents({
      projects: [alpha],
      sessions: ids.map((id) => agent(id, "alpha")),
      statusesById: new Map([
        resumed("today", at(22, 9)),
        resumed("lastWeek", at(20, 9)),
        resumed("older", at(2, 9)),
        resumed("noRecord", null),
        resumed("olderDaemon", undefined),
      ].map((value) => [value.sessionId, value])),
      reviewReadySessionIds: new Set(),
      /// Remembered by a build that counted the restart itself.
      rememberedActivityBySessionId: new Map([["older", NOW], ["noRecord", NOW]]),
      nowEpochMs: NOW,
    });
    expect(view.sections.map((section) => [section.state, section.rows.map((row) => row.session.id)])).toEqual([
      ["resting", ["olderDaemon"]],
      ["earlierToday", ["today"]],
      ["lastWeek", ["lastWeek"]],
      ["older", ["older", "noRecord"]],
    ]);
  });

  it("shows how long ago each agent was active, but not on one that is working", async () => {
    const { container, root } = await renderRail(railProps({ groupBy: "state" }));
    const age = (id: string) => container.querySelector(`[data-session-id="${id}"] .row-age`)?.textContent;
    expect(age("old")).toBe("1h");
    expect(age("resting")).toBe("now");
    expect(age("working")).toBeUndefined();
    expect(age("stopped")).toBeUndefined();
    expect(container.querySelector('[data-session-id="old"]')?.getAttribute("aria-label")).toContain("last active 1h ago");
    await act(async () => root.unmount());
    container.remove();
  });

  it("lifts a pinned agent out of the state groups but keeps it in its Project group", () => {
    const view = allProjectsAgents({
      projects: [alpha, beta, gamma],
      sessions,
      statusesById,
      reviewReadySessionIds,
      pinnedSessionId: old.id,
      nowEpochMs: NOW,
    });
    expect(view.pinned).toMatchObject({ session: { id: "old" }, state: "earlierToday" });
    expect(view.sections.map((section) => section.state)).not.toContain("earlierToday");
    expect(groupIds(view)).toContainEqual(["beta", ["waiting", "old"]]);
  });

  it("follows the caller's Project order and leaves out Projects without agents", () => {
    const view = allProjectsAgents({
      projects: [gamma, project("empty", "Empty"), alpha],
      sessions: [working, reviewing],
      statusesById,
      reviewReadySessionIds,
      nowEpochMs: NOW,
    });
    expect(groupIds(view)).toEqual([["gamma", ["reviewing"]], ["alpha", ["working"]]]);
  });

  it("searches agent names, Project names, and worktree folders", () => {
    const worktree = agent("fixer", "alpha", {
      process: { ...working.process, cwd: "/worktrees/payments-refund" },
    });
    const search = (query: string) => {
      const view = allProjectsAgents({
        projects: [alpha, beta, gamma],
        sessions: [...sessions, worktree],
        statusesById,
        reviewReadySessionIds,
        query,
        nowEpochMs: NOW,
      });
      return view.groups.flatMap((group) => group.rows.map((row) => row.session.id)).sort();
    };

    expect(search("gamma")).toEqual(["reviewing", "stopped"]);
    expect(search("  WAIT ")).toEqual(["waiting"]);
    expect(search("refund")).toEqual(["fixer"]);
  });

  it("leaves out terminals, evaluators, and Sessions of Projects it was not given", () => {
    const view = allProjectsAgents({
      projects: [alpha],
      sessions: [
        working,
        waiting,
        agent("shell", "alpha", { kind: "Terminal" } as Partial<Session>),
        agent("evaluator", "alpha", {
          process: { ...working.process, template_ref: "builtin.agent.playbook-evaluator" },
        }),
      ],
      statusesById,
      reviewReadySessionIds,
      nowEpochMs: NOW,
    });

    expect(groupIds(view)).toEqual([["alpha", ["working"]]]);
    expect(view.agentCount).toBe(1);
  });

  it("counts only agents waiting outside the selected Project", () => {
    expect(agentsWaitingInOtherProjects(sessions, "alpha", statusesById, reviewReadySessionIds)).toBe(2);
    expect(agentsWaitingInOtherProjects(sessions, "beta", statusesById, reviewReadySessionIds)).toBe(1);
    expect(agentsWaitingInOtherProjects(sessions, undefined, statusesById, reviewReadySessionIds)).toBe(2);
    expect(agentsWaitingInOtherProjects([stopped], "alpha", statusesById, new Set([stopped.id]))).toBe(0);
  });
});

describe("All Projects rail", () => {
  it("lists rows under Project headings, marking the selected Project and who needs the user", async () => {
    const { container, root } = await renderRail(railProps());
    const heads = [...container.querySelectorAll<HTMLButtonElement>(".all-projects-group-head")];

    expect(heads.map((head) => head.textContent)).toEqual(["Alpha2", "Beta2", "Gamma2"]);
    expect(heads.map((head) => head.querySelector(".workspace-view-attention")?.getAttribute("aria-label") ?? null))
      .toEqual([null, "1 need you", "1 need you"]);
    expect([...container.querySelectorAll('[data-selected-project="true"]')].map((group) => group.getAttribute("data-all-projects-group")))
      .toEqual(["alpha"]);
    expect([...container.querySelectorAll("[data-session-id]")].map((row) => row.getAttribute("data-session-id")))
      .toEqual(["working", "resting", "waiting", "old", "reviewing", "stopped"]);
    expect([...container.querySelectorAll(".all-projects-row-quiet [data-session-id]")].map((row) => row.getAttribute("data-session-id")))
      .toEqual(["old", "stopped"]);
    const waitingRow = container.querySelector('[data-session-id="waiting"]')!;
    expect(waitingRow.querySelector(".row-title-key")).toBeNull();
    expect(waitingRow.querySelector(".row-title")?.textContent).toBe("waiting");
    expect(waitingRow.querySelector(".row-subtitle")).toBeNull();
    expect(waitingRow.querySelector(".row-state")?.textContent).toBe("Needs input");
    expect(container.querySelector('[data-session-id="reviewing"] .row-state')?.textContent).toBe("Needs review");
    await act(async () => root.unmount());
  });

  it("leaves the folder line to the worktree", async () => {
    const worktree = agent("fixer", "beta", { process: { ...working.process, cwd: "/worktrees/payments-refund" } });
    const { container, root } = await renderRail(railProps({ sessions: [worktree] }));
    expect(container.querySelector('[data-session-id="fixer"] .row-subtitle')?.textContent).toBe("payments-refund");
    await act(async () => root.unmount());
  });

  it("opens a row through the cross-Project open, whichever Project it belongs to", async () => {
    const openSession = vi.fn();
    const { container, root } = await renderRail(railProps({ openSession }));

    await act(async () => container.querySelector<HTMLButtonElement>('[data-session-id="waiting"]')!.click());
    await act(async () => container.querySelector<HTMLButtonElement>('[data-session-id="working"]')!.click());

    expect(openSession.mock.calls).toEqual([["waiting"], ["working"]]);
    await act(async () => root.unmount());
  });

  it("offers the Session menu only on rows of the selected Project", async () => {
    const openSessionMenu = vi.fn();
    const { container, root } = await renderRail(railProps({ openSessionMenu }));
    const contextMenu = (sessionId: string) => act(async () => {
      container.querySelector<HTMLButtonElement>(`[data-session-id="${sessionId}"]`)!
        .dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 4, clientY: 5 }));
    });

    await contextMenu("waiting");
    expect(openSessionMenu).not.toHaveBeenCalled();
    await contextMenu("working");
    expect(openSessionMenu).toHaveBeenCalledOnce();
    expect(openSessionMenu.mock.calls[0]?.[0]).toBe("working");
    await act(async () => root.unmount());
  });

  it("offers no Project filter: choosing a Project is the switcher's job", async () => {
    const { container, root } = await renderRail(railProps());
    expect(container.querySelector(".all-projects-filter")).toBeNull();
    expect(container.querySelector("[data-project-filter-id]")).toBeNull();
    await act(async () => root.unmount());
  });

  it("folds a Project group to its heading and count, and reports the toggle", async () => {
    const toggleProjectGroup = vi.fn();
    const { container, root } = await renderRail(railProps({ collapsedProjectIds: ["gamma"], toggleProjectGroup }));
    const head = container.querySelector<HTMLButtonElement>('[data-all-projects-group="gamma"] .all-projects-group-head')!;

    expect(head.getAttribute("aria-expanded")).toBe("false");
    expect(head.textContent).toBe("Gamma2");
    expect(groupRowIds(container, "gamma")).toEqual([]);
    expect(groupRowIds(container, "alpha")).toEqual(["working", "resting"]);

    await act(async () => head.click());
    expect(toggleProjectGroup).toHaveBeenCalledWith("gamma");
    await act(async () => root.unmount());
  });

  it("leaves grouping to the view bar and carries no switch of its own", async () => {
    const { container, root } = await renderRail(railProps({ groupBy: "state" }));
    expect(container.querySelector("[data-all-projects-grouping]")).toBeNull();
    await act(async () => root.unmount());
  });

  it("grouped by state, lists every Project's rows under state headings with the Project leading each title", async () => {
    const toggleSection = vi.fn();
    const { container, root } = await renderRail(railProps({
      groupBy: "state",
      collapsedSections: ["resting", "earlierToday", "stopped"],
      toggleSection,
    }));
    const heads = [...container.querySelectorAll<HTMLButtonElement>(".all-projects-group-head")];

    expect(heads.map((head) => [head.textContent, head.getAttribute("aria-expanded")])).toEqual([
      ["Action needed2", "true"],
      ["In progress1", "true"],
      ["Idle / paused1", "false"],
      ["Earlier today1", "false"],
      ["Stopped1", "false"],
    ]);
    expect(container.querySelector("[data-all-projects-group]")).toBeNull();
    expect([...container.querySelectorAll("[data-session-id]")].map((row) => row.getAttribute("data-session-id")))
      .toEqual(["waiting", "reviewing", "working"]);
    expect(container.querySelector('[data-session-id="waiting"] .row-title-key')?.textContent).toBe("Beta");
    expect(container.querySelector('[data-session-id="working"] .row-title-key')?.textContent).toBe("Alpha");

    await act(async () => heads[4]!.click());
    expect(toggleSection).toHaveBeenCalledWith("stopped");
    await act(async () => root.unmount());
  });

  it("grouped by state, keeps the open agent on top after its review clears, until it starts working", async () => {
    const props = railProps({ groupBy: "state", collapsedSections: ["resting", "earlierToday"] });
    const { container, root } = await renderRail(props);
    const currentIds = () => [...container.querySelectorAll('[data-all-projects-state="current"] [data-session-id]')]
      .map((row) => row.getAttribute("data-session-id"));
    const actionIds = () => [...container.querySelectorAll('[data-all-projects-state="actionNeeded"] [data-session-id]')]
      .map((row) => row.getAttribute("data-session-id"));
    expect(currentIds()).toEqual([]);

    // Opening the reviewed agent clears its review flag; it would fall to a folded group.
    const opened = { ...props, selectedSession: reviewing, reviewReadySessionIds: new Set<string>() };
    await act(async () => root.render(createElement(AllProjectsRail, opened)));
    expect(currentIds()).toEqual(["reviewing"]);
    expect(container.querySelector('[data-all-projects-state="current"] .all-projects-group-head')?.textContent).toBe("Open now");
    expect(actionIds()).toEqual(["waiting"]);

    // Sending it input makes it work: it takes its place among the states.
    const workingStatuses = new Map(statusesById).set(reviewing.id, status(reviewing.id, "working"));
    await act(async () => root.render(createElement(AllProjectsRail, { ...opened, statusesById: workingStatuses })));
    expect(currentIds()).toEqual([]);
    expect([...container.querySelectorAll('[data-all-projects-state="inProgress"] [data-session-id]')]
      .map((row) => row.getAttribute("data-session-id"))).toEqual(["working", "reviewing"]);

    // Done working, still open: it stays with the states instead of jumping back up.
    await act(async () => root.render(createElement(AllProjectsRail, opened)));
    expect(currentIds()).toEqual([]);

    // Opening another agent pins that one.
    await act(async () => root.render(createElement(AllProjectsRail, { ...opened, selectedSession: old })));
    expect(currentIds()).toEqual(["old"]);
    await act(async () => root.unmount());
  });

  it("pins the open agent only when grouped by state", async () => {
    const { container, root } = await renderRail(railProps({ selectedSession: resting }));
    expect(container.querySelector('[data-all-projects-state="current"]')).toBeNull();
    expect(groupRowIds(container, "alpha")).toEqual(["working", "resting"]);
    await act(async () => root.unmount());
  });

  it("grouped by state, offers the Session menu only on rows of the selected Project", async () => {
    const openSessionMenu = vi.fn();
    const { container, root } = await renderRail(railProps({ groupBy: "state", openSessionMenu }));
    for (const sessionId of ["waiting", "working"]) {
      await act(async () => {
        container.querySelector<HTMLButtonElement>(`[data-session-id="${sessionId}"]`)!
          .dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 4, clientY: 5 }));
      });
    }
    expect(openSessionMenu.mock.calls.map((call) => call[0])).toEqual(["working"]);
    await act(async () => root.unmount());
  });

  it("opens folded groups while a search is typed", async () => {
    const { container, root } = await renderRail(railProps({ collapsedProjectIds: ["gamma"], searchOpen: true }));
    const input = container.querySelector<HTMLInputElement>(".active-agent-search input")!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "gamma");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });

    expect(groupRowIds(container, "gamma")).toEqual(["reviewing", "stopped"]);
    expect(container.querySelector('[data-all-projects-group="alpha"]')).toBeNull();
    await act(async () => root.unmount());
  });

  it("opens the first match on Enter and moves focus onto it with ArrowDown from the search field", async () => {
    const openSession = vi.fn();
    const { container, root } = await renderRail(railProps({ openSession, searchOpen: true }));
    const input = container.querySelector<HTMLInputElement>(".active-agent-search input")!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "gamma");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    const first = container.querySelector("[data-session-id]")?.getAttribute("data-session-id");
    expect(first).toBe("reviewing");
    const press = (key: string) => act(async () => {
      input.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
    });

    await press("Enter");
    expect(openSession).toHaveBeenCalledExactlyOnceWith("reviewing");
    await press("ArrowDown");
    expect(document.activeElement?.getAttribute("data-session-id")).toBe("reviewing");
    expect(openSession).toHaveBeenCalledOnce();
    await act(async () => root.unmount());
  });

  it("moves focus with the arrow keys without opening anything", async () => {
    const openSession = vi.fn();
    const { container, root } = await renderRail(railProps({ openSession, collapsedProjectIds: ["gamma"] }));
    const rail = container.querySelector<HTMLElement>(".all-projects-rail")!;
    const press = (key: string) => act(async () => {
      (document.activeElement && rail.contains(document.activeElement) ? document.activeElement : rail)
        .dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
    });

    await press("ArrowDown");
    expect(document.activeElement?.getAttribute("data-session-id")).toBe("working");
    await press("ArrowDown");
    expect(document.activeElement?.getAttribute("data-session-id")).toBe("resting");
    await press("ArrowUp");
    await press("ArrowUp");
    expect(document.activeElement?.getAttribute("data-session-id")).toBe("old");
    expect(openSession).not.toHaveBeenCalled();
    await act(async () => root.unmount());
  });

  it("explains itself when no Project has an agent", () => {
    const empty = renderToStaticMarkup(createElement(AllProjectsRail, railProps({ sessions: [] })));
    expect(empty).toContain("from every Project appears here");
    expect(empty).not.toContain("data-all-projects-group");
  });
});

describe("All Projects scope in the view bar", () => {
  const base = {
    view: "agents" as const,
    disabled: false,
    select: () => {},
    launchTerminal: async () => {},
    launchAgent: async () => {},
  };

  it("is no tab beside the Project tabs", () => {
    const markup = renderToStaticMarkup(createElement(WorkspaceViewSwitch, base));
    expect(markup).toContain('aria-label="All active agents view"');
    expect(markup).not.toContain("Agents across all Projects view");
    expect(markup).not.toContain("data-all-projects-grouping");
  });

  it("replaces the Project tabs with the grouping switch and reports the choice", async () => {
    const select = vi.fn();
    const container = document.createElement("div");
    const root = createRoot(container);
    await act(async () => root.render(createElement(WorkspaceViewSwitch, {
      ...base,
      view: "allProjects",
      allProjectsGrouping: { groupBy: "project", select },
    })));

    expect(container.querySelector('[role="tablist"]')).toBeNull();
    const options = [...container.querySelectorAll<HTMLButtonElement>("[data-all-projects-grouping]")];
    expect(options.map((option) => [option.textContent, option.getAttribute("aria-checked")]))
      .toEqual([["By Project", "true"], ["By State", "false"]]);
    await act(async () => options[1]!.click());
    expect(select).toHaveBeenCalledWith("state");
    await act(async () => root.unmount());
  });

  it("names the Project new Sessions start in when told to", () => {
    const markup = renderToStaticMarkup(createElement(WorkspaceViewSwitch, { ...base, launchProjectName: "Beta" }));
    expect(markup).toContain('aria-label="New Terminal in Beta"');
    expect(renderToStaticMarkup(createElement(WorkspaceViewSwitch, base))).toContain('aria-label="New Terminal"');
  });
});

describe("All Projects scope in the Project switcher", () => {
  it("counts listed agents and those waiting across every Project", () => {
    const terminal = { ...agent("t", "alpha"), kind: "Terminal" } as Session;
    const counts = allProjectsAgentCounts([...sessions, terminal], statusesById, reviewReadySessionIds);
    expect(counts.waiting).toBe(agentsWaitingInOtherProjects(sessions, "no-project", statusesById, reviewReadySessionIds));
    expect(counts.waiting).toBeGreaterThan(0);
    expect(counts.agents).toBe(sessions.filter((session) => session.kind === "Agent").length);
    expect(allProjectsScopeSummary({ agents: 2, waiting: 1 })).toBe("2 agents · 1 need you");
    expect(allProjectsScopeSummary({ agents: 1, waiting: 0 })).toBe("1 agent");
  });

  it("names the scope in the trigger and marks it selected in the menu", () => {
    expect(renderToStaticMarkup(createElement(AllProjectsTriggerCopy, { summary: "3 agents" })))
      .toContain('<strong id="project-title">All Projects</strong><small>3 agents</small>');
    const selected = renderToStaticMarkup(createElement(AllProjectsMenuItem, { selected: true, waitingCount: 2, select: () => {} }));
    expect(selected).toContain('aria-current="true"');
    expect(selected).toContain('data-project-selected="true"');
    expect(selected).toContain('aria-label="2 agents in other Projects need you"');
    const quiet = renderToStaticMarkup(createElement(AllProjectsMenuItem, { selected: false, waitingCount: 0, select: () => {} }));
    expect(quiet).not.toContain("aria-current");
    expect(quiet).not.toContain("workspace-view-attention");
    const hinted = renderToStaticMarkup(createElement(AllProjectsMenuItem, { selected: false, waitingCount: 1, shortcut: "⌘`", select: () => {} }));
    expect(hinted).toContain('<kbd class="project-shortcut-hint">⌘`</kbd>');
    expect(hinted).toContain("workspace-view-attention");
  });
});
