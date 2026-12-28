// @vitest-environment jsdom

import { act, createElement, Fragment } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import type { AgentStatus, Session } from "../src/renderer/model.js";
import { ActiveAgentRail, type ActiveAgentRailProps } from "../src/renderer/ui/ActiveAgentRail.js";
import { SidebarSessionDndProvider } from "../src/renderer/ui/SidebarSessionDnd.js";
import { AskToHelperRow } from "../src/renderer/ui/SessionRow.js";

function agent(id: string): Session {
  return {
    id,
    project_id: "project-1",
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
      program: "/usr/local/bin/codex",
      args: [],
      cwd: `/repo/${id}`,
      agent_id: "codex",
      template_ref: "builtin.agent.interactive",
      template_version: null,
    },
  } as Session;
}

function status(sessionId: string, value: AgentStatus["status"]): AgentStatus {
  return { sessionId, status: value, source: "appServer", observedAtEpochMs: 1 };
}

function props(
  sessions: readonly Session[],
  statuses: readonly AgentStatus[],
  selectedSession?: Session,
): ActiveAgentRailProps {
  return {
    sessions,
    projectFolder: "/repo/termloop-next",
    selectedSession,
    visibleSessionIds: new Set(),
    statusesById: new Map(statuses.map((value) => [value.sessionId, value])),
    reviewReadySessionIds: new Set(),
    favoriteSessionIds: new Set(),
    taskAttachedSessionIds: new Set(),
    worktreeChangesBySessionId: new Map(),
    menuSessionId: undefined,
    selectSession: () => {},
    navigateSession: () => {},
    openSessionMenu: () => {},
    dismissSession: () => {},
    resumeSession: () => {},
    archiveSession: () => {},
    toggleFavoriteSession: () => {},
    openTaskChanges: () => {},
    searchOpen: false,
    setSearchOpen: () => {},
    nowEpochMs: 100,
  };
}

function sectionFor(container: HTMLElement, sessionId: string): string | null {
  return container.querySelector(`[data-session-id="${sessionId}"]`)
    ?.closest<HTMLElement>("[data-active-agent-section]")
    ?.dataset.activeAgentSection ?? null;
}

function pointerEvent(type: "pointerdown" | "pointermove" | "pointerup", clientX: number, clientY = 10): MouseEvent {
  const event = new MouseEvent(type, { bubbles: true, button: 0, clientX, clientY });
  Object.defineProperties(event, {
    isPrimary: { value: true },
    pointerId: { value: 1 },
  });
  return event;
}

describe("Active Agent selection stability", () => {
  let root: Root | undefined;
  let container: HTMLElement | undefined;
  let restoreBoundingRect: (() => void) | undefined;

  afterEach(async () => {
    if (root) await act(async () => root?.unmount());
    container?.remove();
    restoreBoundingRect?.();
    root = undefined;
    container = undefined;
    restoreBoundingRect = undefined;
  });

  it.each([
    ["awaitingInput", "Action needed"],
    ["interrupted", "Interrupted"],
  ] as const)("moves a selected %s agent to its truthful current section", async (initialStatus, initialSection) => {
    const selected = agent("selected");
    const other = agent("other");
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

    await act(async () => root!.render(createElement(
      ActiveAgentRail,
      props([selected, other], [status(selected.id, initialStatus), status(other.id, "idle")]),
    )));
    expect(sectionFor(container, selected.id)).toBe(initialSection);

    await act(async () => root!.render(createElement(
      ActiveAgentRail,
      props([selected, other], [status(selected.id, initialStatus), status(other.id, "idle")], selected),
    )));
    expect(sectionFor(container, selected.id)).toBe(initialSection);

    // The rail must not retain a stale section label while the row itself has
    // already changed to Working.
    await act(async () => root!.render(createElement(
      ActiveAgentRail,
      props([selected, other], [status(selected.id, "working"), status(other.id, "idle")], selected),
    )));
    expect(sectionFor(container, selected.id)).toBe("In progress");

    await act(async () => root!.render(createElement(
      ActiveAgentRail,
      props([selected, other], [status(selected.id, "working"), status(other.id, "idle")], other),
    )));
    expect(sectionFor(container, selected.id)).toBe("In progress");
  });

  it.each([
    ["idle", "working", "Idle / paused", "In progress"],
    ["interrupted", "idle", "Interrupted", "Idle / paused"],
  ] as const)("moves a selected agent on %s to %s", async (initialStatus, nextStatus, initialSection, nextSection) => {
    const selected = agent("selected");
    const other = agent("other");
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

    await act(async () => root!.render(createElement(
      ActiveAgentRail,
      props([selected, other], [status(selected.id, initialStatus), status(other.id, "working")], selected),
    )));
    expect(sectionFor(container, selected.id)).toBe(initialSection);

    await act(async () => root!.render(createElement(
      ActiveAgentRail,
      props([selected, other], [status(selected.id, nextStatus), status(other.id, "working")], selected),
    )));
    expect(sectionFor(container, selected.id)).toBe(nextSection);
  });

  it("keeps a selected working agent in progress when favorite state changes", async () => {
    const selected = agent("selected");
    const other = agent("other");
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const railProps = props(
      [other, selected],
      [status(other.id, "working"), status(selected.id, "working")],
      selected,
    );

    await act(async () => root!.render(createElement(ActiveAgentRail, railProps)));
    expect(sectionFor(container, selected.id)).toBe("In progress");
    expect(container.querySelector("[data-active-agent-section=\"In progress\"] [data-session-id]")?.getAttribute("data-session-id")).toBe(other.id);

    await act(async () => root!.render(createElement(
      ActiveAgentRail,
      { ...railProps, favoriteSessionIds: new Set([selected.id]) },
    )));
    expect(sectionFor(container, selected.id)).toBe("In progress");
    expect(container.querySelector("[data-active-agent-section=\"In progress\"] [data-session-id]")?.getAttribute("data-session-id")).toBe(selected.id);

    await act(async () => root!.render(createElement(ActiveAgentRail, railProps)));
    expect(sectionFor(container, selected.id)).toBe("In progress");
    expect(container.querySelector("[data-active-agent-section=\"In progress\"] [data-session-id]")?.getAttribute("data-session-id")).toBe(other.id);
  });

  it("shows shared drag feedback when an Agent row is dragged from the Agents view", async () => {
    const dragged = agent("dragged-agent");
    const dragStates: boolean[] = [];
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    HTMLElement.prototype.scrollIntoView = () => {};

    await act(async () => root!.render(createElement(
      SidebarSessionDndProvider,
      {
        sessions: [dragged],
        reorderSession: () => false,
        draggingChanged: (dragging) => dragStates.push(dragging),
        children: createElement(ActiveAgentRail, props([dragged], [status(dragged.id, "working")])),
      },
    )));

    const row = container.querySelector<HTMLElement>(`[data-session-id="${dragged.id}"]`);
    expect(row).not.toBeNull();
    await act(async () => {
      row!.dispatchEvent(pointerEvent("pointerdown", 10));
      document.dispatchEvent(pointerEvent("pointermove", 15));
    });

    expect(dragStates).toContain(true);
    expect(document.querySelector(".session-drag-preview")?.textContent).toContain("dragged-agent");

    await act(async () => { document.dispatchEvent(pointerEvent("pointerup", 15)); });
  });

  it.each([
    ["ordinary Agents", null, null, false, false],
    ["an Ask-To helper onto a peer", "ask_to_source_session_id", null, false, false],
    ["a fork onto a peer", "fork_source_session_id", null, false, false],
    ["a peer onto an Ask-To helper", null, "ask_to_source_session_id", false, false],
    ["a peer onto a fork", null, "fork_source_session_id", false, false],
    ["two helpers", "ask_to_source_session_id", "fork_source_session_id", false, false],
    ["a detached Ask-To helper onto a peer", "ask_to_source_session_id", null, true, false],
    ["a detached fork onto a peer", "fork_source_session_id", null, true, false],
    ["Task helper rows without worktree relocation", "ask_to_source_session_id", "fork_source_session_id", false, true],
  ] as const)("groups %s by dropping in the middle of a row", async (_label, sourceRelationship, targetRelationship, detached, taskHelpers) => {
    const parent = agent("parent-agent");
    const source = { ...agent("source-agent"), ...(sourceRelationship ? { [sourceRelationship]: parent.id } : {}) };
    const target = { ...agent("target-agent"), ...(targetRelationship ? { [targetRelationship]: parent.id } : {}) };
    const sessions = [parent, source, target];
    const grouped: [string, string][] = [];
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    HTMLElement.prototype.scrollIntoView = () => {};
    const originalBoundingRect = HTMLElement.prototype.getBoundingClientRect;
    HTMLElement.prototype.getBoundingClientRect = function getBoundingClientRect() {
      const sessionId = this.getAttribute("data-session-drop-target");
      if (sessionId === source.id) return domRect(0, 40);
      if (sessionId === target.id) return domRect(50, 40);
      return originalBoundingRect.call(this);
    };
    restoreBoundingRect = () => { HTMLElement.prototype.getBoundingClientRect = originalBoundingRect; };

    await act(async () => root!.render(createElement(
      SidebarSessionDndProvider,
      {
        sessions,
        reorderSession: () => false,
        groupAgentSessions: (sessionId: string, targetSessionId: string) => {
          grouped.push([sessionId, targetSessionId]);
          return true;
        },
        children: taskHelpers ? createElement(Fragment, null, ...[source, target].map((helper) => createElement(AskToHelperRow, {
          key: helper.id,
          source: parent,
          helper,
          agentStatus: status(helper.id, "working"),
          subtitle: "",
          active: false,
          visible: false,
          menuOpen: false,
          compact: true,
          relocatable: false,
          select: () => {},
          openMenu: () => {},
          dismiss: () => {},
        }))) : createElement(ActiveAgentRail, {
          ...props(sessions, sessions.map((session) => status(session.id, "working"))),
          detachedRelationshipSessionIds: new Set(detached ? [source.id] : []),
        }),
      },
    )));

    const sourceButton = container.querySelector<HTMLElement>(`[data-session-id="${source.id}"]`)!;
    const targetTarget = container.querySelector<HTMLElement>(`[data-session-drop-target="${target.id}"]`)!;

    await act(async () => {
      sourceButton.dispatchEvent(pointerEvent("pointerdown", 10, 10));
      document.dispatchEvent(pointerEvent("pointermove", 10, 16));
    });
    await act(async () => {
      await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
      document.dispatchEvent(pointerEvent("pointermove", 10, 80));
      await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
    });
    expect(document.querySelector(".session-drag-preview")).not.toBeNull();
    expect([...container.querySelectorAll<HTMLElement>(".drop-on, .drop-before, .drop-after")].map((node) => ({
      className: node.className,
      sessionId: node.closest<HTMLElement>("[data-session-drop-target]")?.dataset.sessionDropTarget,
    }))).toEqual([{
      className: taskHelpers ? "session-row ask-to-helper-row task-session with-drag-handle drop-on" : "session-row active-agent-row drop-on",
      sessionId: target.id,
    }]);
    await act(async () => { document.dispatchEvent(pointerEvent("pointerup", 10, 80)); });

    expect(grouped).toEqual([[source.id, target.id]]);
    expect(container.querySelector(".drop-notice")).toBeNull();
  });

  it("adds another Agent by dropping it on an existing group", async () => {
    const first = agent("first-agent");
    const second = agent("second-agent");
    const third = agent("third-agent");
    const grouped: [string, string][] = [];
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    HTMLElement.prototype.scrollIntoView = () => {};
    const originalBoundingRect = HTMLElement.prototype.getBoundingClientRect;
    HTMLElement.prototype.getBoundingClientRect = function getBoundingClientRect() {
      if (this.getAttribute("data-session-drop-target") === third.id) return domRect(80, 40);
      if (this.getAttribute("data-agent-group-drop-target") === first.id) return domRect(20, 20);
      return originalBoundingRect.call(this);
    };
    restoreBoundingRect = () => { HTMLElement.prototype.getBoundingClientRect = originalBoundingRect; };
    const railProps = props(
      [first, second, third],
      [status(first.id, "working"), status(second.id, "working"), status(third.id, "working")],
    );
    railProps.agentGroups = [{ sessionIds: [first.id, second.id] }];

    await act(async () => root!.render(createElement(
      SidebarSessionDndProvider,
      {
        sessions: [first, second, third],
        reorderSession: () => false,
        groupAgentSessions: (sessionId: string, targetSessionId: string) => {
          grouped.push([sessionId, targetSessionId]);
          return true;
        },
        children: createElement(ActiveAgentRail, railProps),
      },
    )));

    const thirdButton = container.querySelector<HTMLElement>(`[data-session-id="${third.id}"]`)!;
    await act(async () => {
      thirdButton.dispatchEvent(pointerEvent("pointerdown", 10, 90));
      document.dispatchEvent(pointerEvent("pointermove", 10, 96));
    });
    await act(async () => {
      await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
      document.dispatchEvent(pointerEvent("pointermove", 10, 30));
      await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
    });
    expect(container.querySelector(".manual-agent-group.drop-on")).not.toBeNull();
    await act(async () => { document.dispatchEvent(pointerEvent("pointerup", 10, 30)); });

    expect(grouped).toEqual([[third.id, first.id]]);
  });

  it.each([
    ["the bottom zone", 210, ["free", "bottom"]],
    ["the top zone", 5, ["free", "top"]],
    ["just above the last pinned Agent", 138, ["free", "bottom", { sessionId: "low", placement: "before" }]],
    ["the bottom zone after the rail scrolled under it", 310, ["free", "bottom"], 100],
  ] as const)("pins an Agent dropped on %s", async (_label, y, expected, zoneShift: number = 0) => {
    const sessions = [agent("free"), agent("low")];
    const pinned: unknown[][] = [];
    let shift = 0;
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    HTMLElement.prototype.scrollIntoView = () => {};
    const originalBoundingRect = HTMLElement.prototype.getBoundingClientRect;
    HTMLElement.prototype.getBoundingClientRect = function getBoundingClientRect() {
      const sessionId = this.getAttribute("data-session-drop-target");
      if (sessionId === "free") return domRect(50, 40);
      if (sessionId === "low") return domRect(130, 40);
      const zone = this.getAttribute("data-agent-pin-zone");
      if (zone) return domRect(zone === "top" ? 0 : 200 + shift, 22);
      return originalBoundingRect.call(this);
    };
    restoreBoundingRect = () => { HTMLElement.prototype.getBoundingClientRect = originalBoundingRect; };
    await act(async () => root!.render(createElement(SidebarSessionDndProvider, {
      sessions,
      reorderSession: () => false,
      pinAgentSession: (...args) => { pinned.push(args); return true; },
      children: createElement(ActiveAgentRail, {
        ...props(sessions, sessions.map((session) => status(session.id, "working"))),
        agentPins: { top: [], bottom: ["low"] },
      }),
    })));
    expect(container.querySelector("[data-agent-pin-zone]")).toBeNull();
    const frame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
    await act(async () => {
      container!.querySelector<HTMLElement>('[data-session-id="free"]')!.dispatchEvent(pointerEvent("pointerdown", 10, 70));
      document.dispatchEvent(pointerEvent("pointermove", 10, 76));
    });
    expect(container.querySelectorAll("[data-agent-pin-zone]")).toHaveLength(2);
    // Moves the zone away from where dnd-kit measured it.
    await act(async () => { await frame(); shift = zoneShift; document.dispatchEvent(pointerEvent("pointermove", 10, y)); await frame(); });
    await act(async () => { document.dispatchEvent(pointerEvent("pointerup", 10, y)); });

    expect(pinned).toEqual([[...expected]]);
    expect(container.querySelector("[data-agent-pin-zone]")).toBeNull();
  });

  it("unpins an Agent dropped among the rows that sort themselves", async () => {
    const sessions = [agent("free"), agent("low")];
    const unpinned: string[] = [];
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    HTMLElement.prototype.scrollIntoView = () => {};
    const originalBoundingRect = HTMLElement.prototype.getBoundingClientRect;
    HTMLElement.prototype.getBoundingClientRect = function getBoundingClientRect() {
      const sessionId = this.getAttribute("data-session-drop-target");
      if (sessionId === "free") return domRect(50, 40);
      if (sessionId === "low") return domRect(130, 40);
      return originalBoundingRect.call(this);
    };
    restoreBoundingRect = () => { HTMLElement.prototype.getBoundingClientRect = originalBoundingRect; };
    await act(async () => root!.render(createElement(SidebarSessionDndProvider, {
      sessions,
      reorderSession: () => false,
      unpinAgentSession: (sessionId) => { unpinned.push(sessionId); return true; },
      children: createElement(ActiveAgentRail, {
        ...props(sessions, sessions.map((session) => status(session.id, "working"))),
        agentPins: { top: [], bottom: ["low"] },
      }),
    })));
    const frame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
    await act(async () => {
      container!.querySelector<HTMLElement>('[data-session-id="low"]')!.dispatchEvent(pointerEvent("pointerdown", 10, 150));
      document.dispatchEvent(pointerEvent("pointermove", 10, 144));
    });
    await act(async () => { await frame(); document.dispatchEvent(pointerEvent("pointermove", 10, 55)); await frame(); });
    await act(async () => { document.dispatchEvent(pointerEvent("pointerup", 10, 55)); });

    expect(unpinned).toEqual(["low"]);
    expect(container.querySelector(".drop-notice")).toBeNull();
  });
});

function domRect(top: number, height: number): DOMRect {
  return {
    x: 0,
    y: top,
    top,
    right: 200,
    bottom: top + height,
    left: 0,
    width: 200,
    height,
    toJSON: () => ({}),
  } as DOMRect;
}
