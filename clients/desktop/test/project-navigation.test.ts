import { describe, expect, it, vi } from "vitest";
import { openSessionInItsProject, selectProjectWithTerminalFocus } from "../src/renderer/composition/project-navigation.js";

describe("project navigation", () => {
  it("restores the destination Project's selected terminal focus", () => {
    const selectProject = vi.fn();
    const focusTerminal = vi.fn();

    selectProjectWithTerminalFocus({
      selectProject,
      selectedSessionByProject: { "project-b": "session-b" },
    }, "project-b", focusTerminal);

    expect(selectProject).toHaveBeenCalledWith("project-b");
    expect(focusTerminal).toHaveBeenCalledWith("session-b");
  });

  it("leaves focus in the renderer when the destination has no terminal", () => {
    const focusTerminal = vi.fn();

    selectProjectWithTerminalFocus({
      selectProject: vi.fn(),
      selectedSessionByProject: { "project-b": null },
    }, "project-b", focusTerminal);

    expect(focusTerminal).not.toHaveBeenCalled();
  });
});

describe("opening a Session from the cross-Project view", () => {
  function presentation(selectedProjectId: string | undefined) {
    const events: string[] = [];
    return {
      events,
      store: {
        selectedProjectId,
        selectProject: (projectId: string) => { events.push(`project:${projectId}`); },
        selectSession: (projectId: string, sessionId: string) => { events.push(`session:${projectId}/${sessionId}`); },
      },
    };
  }

  it("selects the Session's Project before the Session, then loads that Project", () => {
    const { events, store } = presentation("project-a");

    openSessionInItsProject(
      store,
      { id: "session-b", project_id: "project-b" },
      (sessionId) => events.push(`focus:${sessionId}`),
      () => events.push("refresh"),
    );

    expect(events).toEqual(["project:project-b", "session:project-b/session-b", "focus:session-b", "refresh"]);
  });

  it("is an ordinary select when the Session is already in the selected Project", () => {
    const { events, store } = presentation("project-a");

    openSessionInItsProject(
      store,
      { id: "session-a", project_id: "project-a" },
      (sessionId) => events.push(`focus:${sessionId}`),
      () => events.push("refresh"),
    );

    expect(events).toEqual(["session:project-a/session-a", "focus:session-a"]);
  });
});
