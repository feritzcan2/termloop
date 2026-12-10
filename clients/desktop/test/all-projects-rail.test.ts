// @vitest-environment jsdom

import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import type { AgentStatus, Project, Session } from "../src/renderer/model.js";
import {
  AllProjectsRail,
  agentsWaitingInOtherProjects,
  allProjectsAgents,
  type AllProjectsRailProps,
} from "../src/renderer/ui/AllProjectsRail.js";
import { WorkspaceViewSwitch } from "../src/renderer/ui/WorkspaceViewSwitch.js";

const NOW = 10_000_000;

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

function ids(list: readonly Session[]): string[] {
  return list.map((session) => session.id);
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
    filterProjectIds: [],
    toggleProjectFilter: () => {},
    clearProjectFilter: () => {},
    collapsedSections: [],
    toggleSection: () => {},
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

function sectionRowIds(container: HTMLElement, label: string): string[] {
  return [...container.querySelectorAll(`[data-active-agent-section="${label}"] [data-session-id]`)]
    .map((row) => row.getAttribute("data-session-id") ?? "");
}

describe("agents across all Projects", () => {
  it("buckets every Project's agents by state rather than by Project", () => {
    const view = allProjectsAgents({
      projects: [alpha, beta, gamma],
      sessions,
      statusesById,
      reviewReadySessionIds,
      nowEpochMs: NOW,
    });

    expect(ids(view.sections.actionNeeded)).toEqual(["waiting", "reviewing"]);
    expect(ids(view.sections.inProgress)).toEqual(["working"]);
    expect(ids(view.sections.resting)).toEqual(["resting"]);
    expect(ids(view.sections.older)).toEqual(["old"]);
    expect(ids(view.sections.stopped)).toEqual(["stopped"]);
    expect(view.agentCount).toBe(6);
    expect(view.projects.map(({ project: listed, agentCount, attentionCount }) => [listed.id, agentCount, attentionCount]))
      .toEqual([["alpha", 2, 0], ["beta", 2, 1], ["gamma", 2, 1]]);
  });

  it("narrows to the chosen Projects without changing what each chip counts", () => {
    const view = allProjectsAgents({
      projects: [alpha, beta, gamma],
      sessions,
      statusesById,
      reviewReadySessionIds,
      filterProjectIds: ["beta", "deleted-project"],
      nowEpochMs: NOW,
    });

    expect([...view.filterProjectIds]).toEqual(["beta"]);
    expect(ids(view.sections.actionNeeded)).toEqual(["waiting"]);
    expect(ids(view.sections.inProgress)).toEqual([]);
    expect(ids(view.sections.older)).toEqual(["old"]);
    expect(view.projects.map(({ agentCount }) => agentCount)).toEqual([2, 2, 2]);
  });

  it("falls back to every Project when the filter names only Projects that are gone", () => {
    const view = allProjectsAgents({
      projects: [alpha, beta, gamma],
      sessions,
      statusesById,
      reviewReadySessionIds,
      filterProjectIds: ["deleted-project"],
      nowEpochMs: NOW,
    });
    expect(view.filterProjectIds.size).toBe(0);
    expect(ids(view.sections.actionNeeded)).toEqual(["waiting", "reviewing"]);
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
      return Object.values(view.sections).flatMap(ids).sort();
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

    expect(Object.values(view.sections).flatMap(ids)).toEqual(["working"]);
    expect(view.projects.map(({ project: listed }) => listed.id)).toEqual(["alpha"]);
  });

  it("counts only agents waiting outside the selected Project", () => {
    expect(agentsWaitingInOtherProjects(sessions, "alpha", statusesById, reviewReadySessionIds)).toBe(2);
    expect(agentsWaitingInOtherProjects(sessions, "beta", statusesById, reviewReadySessionIds)).toBe(1);
    expect(agentsWaitingInOtherProjects(sessions, undefined, statusesById, reviewReadySessionIds)).toBe(2);
    expect(agentsWaitingInOtherProjects([stopped], "alpha", statusesById, new Set([stopped.id]))).toBe(0);
  });
});

describe("All Projects rail", () => {
  it("lists rows under state headings and tags every row with its Project", async () => {
    const { container, root } = await renderRail(railProps());

    expect([...container.querySelectorAll("[data-active-agent-section]")].map((section) => section.getAttribute("data-active-agent-section")))
      .toEqual(["Action needed", "In progress", "Idle / paused", "10m+ ago", "Stopped"]);
    expect(sectionRowIds(container, "Action needed")).toEqual(["waiting", "reviewing"]);
    const waitingRow = container.querySelector('[data-session-id="waiting"]')!;
    expect(waitingRow.querySelector(".row-title-key")?.textContent).toBe("Beta");
    expect(waitingRow.querySelector(".row-title")?.textContent).toBe("Betawaiting");
    expect(waitingRow.querySelector(".row-subtitle")).toBeNull();
    expect(waitingRow.getAttribute("aria-label")).toContain("Beta waiting, Waiting for your input.");
    expect([...container.querySelectorAll("[data-session-id] .row-title-key")].map((key) => key.textContent))
      .toEqual(["Beta", "Gamma", "Alpha", "Alpha", "Beta", "Gamma"]);
    expect(waitingRow.querySelector(".row-state")?.textContent).toBe("Needs input");
    expect(container.querySelector('[data-session-id="reviewing"] .row-state')?.textContent).toBe("Needs review");
    await act(async () => root.unmount());
  });

  it("tags the Project on the title and leaves the folder line to the worktree", async () => {
    const worktree = agent("fixer", "beta", { process: { ...working.process, cwd: "/worktrees/payments-refund" } });
    const { container, root } = await renderRail(railProps({ sessions: [worktree] }));
    expect(container.querySelector('[data-session-id="fixer"] .row-title-key')?.textContent).toBe("Beta");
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

  it("shows a chip per Project with its count and marks the ones that need the user", async () => {
    const toggleProjectFilter = vi.fn();
    const clearProjectFilter = vi.fn();
    const { container, root } = await renderRail(railProps({ filterProjectIds: ["beta"], toggleProjectFilter, clearProjectFilter }));
    const chips = [...container.querySelectorAll<HTMLButtonElement>(".all-projects-chip")];

    expect(chips.map((chip) => chip.textContent)).toEqual(["All6", "Alpha2", "Beta2", "Gamma2"]);
    expect(chips.map((chip) => chip.getAttribute("aria-pressed"))).toEqual(["false", "false", "true", "false"]);
    expect(chips.map((chip) => chip.querySelector(".workspace-view-attention") !== null)).toEqual([false, false, true, true]);
    expect(chips[2]!.getAttribute("aria-label")).toBe("Beta, 2 agents, 1 need you");
    expect(sectionRowIds(container, "Action needed")).toEqual(["waiting"]);
    expect(container.querySelector('[data-active-agent-section="In progress"]')).toBeNull();

    await act(async () => chips[3]!.click());
    await act(async () => chips[0]!.click());
    expect(toggleProjectFilter).toHaveBeenCalledWith("gamma");
    expect(clearProjectFilter).toHaveBeenCalledOnce();
    await act(async () => root.unmount());
  });

  it("omits the chips when only one Project has agents and nothing is filtered", async () => {
    const { container, root } = await renderRail(railProps({ sessions: [working, resting] }));
    expect(container.querySelector(".all-projects-filter")).toBeNull();
    await act(async () => root.unmount());
  });

  it("folds a section to its heading and count, and reports the toggle", async () => {
    const toggleSection = vi.fn();
    const { container, root } = await renderRail(railProps({ collapsedSections: ["stopped"], toggleSection }));
    const head = container.querySelector<HTMLButtonElement>('[data-active-agent-section="Stopped"] .all-projects-section-head')!;

    expect(head.getAttribute("aria-expanded")).toBe("false");
    expect(head.textContent).toBe("Stopped1");
    expect(sectionRowIds(container, "Stopped")).toEqual([]);
    expect(sectionRowIds(container, "In progress")).toEqual(["working"]);

    await act(async () => head.click());
    expect(toggleSection).toHaveBeenCalledWith("stopped");
    await act(async () => root.unmount());
  });

  it("opens folded sections while a search is typed", async () => {
    const { container, root } = await renderRail(railProps({ collapsedSections: ["stopped"], searchOpen: true }));
    const input = container.querySelector<HTMLInputElement>(".active-agent-search input")!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "gamma");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });

    expect(sectionRowIds(container, "Stopped")).toEqual(["stopped"]);
    expect(sectionRowIds(container, "Action needed")).toEqual(["reviewing"]);
    expect(container.querySelector('[data-active-agent-section="In progress"]')).toBeNull();
    await act(async () => root.unmount());
  });

  it("moves focus with the arrow keys without opening anything", async () => {
    const openSession = vi.fn();
    const { container, root } = await renderRail(railProps({ openSession, collapsedSections: ["older", "stopped"] }));
    const rail = container.querySelector<HTMLElement>(".all-projects-rail")!;
    const press = (key: string) => act(async () => {
      (document.activeElement && rail.contains(document.activeElement) ? document.activeElement : rail)
        .dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
    });

    await press("ArrowDown");
    expect(document.activeElement?.getAttribute("data-session-id")).toBe("waiting");
    await press("ArrowDown");
    expect(document.activeElement?.getAttribute("data-session-id")).toBe("reviewing");
    await press("ArrowUp");
    await press("ArrowUp");
    expect(document.activeElement?.getAttribute("data-session-id")).toBe("resting");
    expect(openSession).not.toHaveBeenCalled();
    await act(async () => root.unmount());
  });

  it("explains itself when no Project has an agent, and says so when a filter matches nothing", () => {
    const empty = renderToStaticMarkup(createElement(AllProjectsRail, railProps({ sessions: [] })));
    expect(empty).toContain("from every Project appears here");
    expect(empty).not.toContain("data-active-agent-section");

    const filtered = renderToStaticMarkup(createElement(AllProjectsRail, railProps({
      projects: [alpha, beta, gamma, project("delta", "Delta")],
      filterProjectIds: ["delta"],
    })));
    expect(filtered).toContain("No matching agents");
    expect(filtered).toContain('data-project-filter-id="delta"');
  });
});

describe("All Projects tab", () => {
  const base = {
    view: "agents" as const,
    disabled: false,
    select: () => {},
    launchTerminal: async () => {},
    launchAgent: async () => {},
  };

  it("stays off the bar until the caller offers it", () => {
    expect(renderToStaticMarkup(createElement(WorkspaceViewSwitch, base))).not.toContain("Agents across all Projects view");
  });

  it("takes the selection from the Project tabs and marks agents waiting in other Projects", () => {
    const markup = renderToStaticMarkup(createElement(WorkspaceViewSwitch, {
      ...base,
      view: "allProjects",
      showAllProjects: true,
      otherProjectsAttentionCount: 3,
    }));

    expect(markup).toContain('aria-label="Agents across all Projects view" aria-selected="true" class="selected"');
    expect(markup).toContain('aria-label="All active agents view" aria-selected="false"');
    expect(markup).toContain('aria-label="3 agents in other Projects need you"');
    expect(markup.match(/class="workspace-view-attention"/gu)).toHaveLength(1);
  });
});
