import { describe, expect, it } from "vitest";
import {
  DEFAULT_ALL_PROJECTS_VIEW_MEMORY,
  allProjectsViewAfterProjectChange,
  closeAllProjectsView,
  readAllProjectsViewMemory,
  sidebarViewFor,
  toggleAllProjectsSection,
  writeAllProjectsViewMemory,
} from "../src/renderer/all-projects-view-memory.js";

function memoryStorage(initial: string | null = null): Storage {
  let value = initial;
  return {
    getItem: () => value,
    setItem: (_key, next) => { value = next; },
    removeItem: () => { value = null; },
    clear: () => { value = null; },
    key: () => null,
    get length() { return value === null ? 0 : 1; },
  };
}

describe("all Projects view memory", () => {
  it("starts closed with the quiet sections folded", () => {
    expect(readAllProjectsViewMemory(memoryStorage())).toEqual({
      open: false,
      collapsedSections: ["resting", "older", "stopped"],
    });
  });

  it("restores the open view and its folded sections", () => {
    const storage = memoryStorage();
    let memory = { ...DEFAULT_ALL_PROJECTS_VIEW_MEMORY, open: true };
    memory = toggleAllProjectsSection(memory, "stopped");
    memory = toggleAllProjectsSection(memory, "inProgress");
    writeAllProjectsViewMemory(memory, storage);

    expect(readAllProjectsViewMemory(storage)).toEqual({
      open: true,
      collapsedSections: ["resting", "older", "inProgress"],
    });
  });

  it("keeps an explicit choice to unfold every section", () => {
    const storage = memoryStorage(JSON.stringify({ open: true, collapsedSections: [] }));
    expect(readAllProjectsViewMemory(storage).collapsedSections).toEqual([]);
  });

  it("ignores malformed memory", () => {
    expect(readAllProjectsViewMemory(memoryStorage("not json"))).toEqual(DEFAULT_ALL_PROJECTS_VIEW_MEMORY);
    expect(readAllProjectsViewMemory(memoryStorage(JSON.stringify(["allProjects"])))).toEqual(DEFAULT_ALL_PROJECTS_VIEW_MEMORY);
    expect(readAllProjectsViewMemory(memoryStorage(JSON.stringify({
      open: "yes",
      collapsedSections: ["stopped", "favorites", "stopped"],
    })))).toEqual({ open: false, collapsedSections: ["stopped"] });
  });

  it("drops the Project filter an earlier version remembered", () => {
    expect(readAllProjectsViewMemory(memoryStorage(JSON.stringify({
      open: true,
      projectIds: ["project-a"],
      collapsedSections: [],
    })))).toEqual({ open: true, collapsedSections: [] });
  });

  it("survives a blocked preference store", () => {
    expect(() => writeAllProjectsViewMemory(DEFAULT_ALL_PROJECTS_VIEW_MEMORY, {
      setItem: () => { throw new Error("blocked"); },
    })).not.toThrow();
  });

  it("closes without forgetting folded sections, and leaves a closed view untouched", () => {
    const open = { open: true, collapsedSections: ["stopped"] as const };
    expect(closeAllProjectsView(open)).toEqual({ open: false, collapsedSections: ["stopped"] });
    expect(closeAllProjectsView(DEFAULT_ALL_PROJECTS_VIEW_MEMORY)).toBe(DEFAULT_ALL_PROJECTS_VIEW_MEMORY);
  });

  it("closes when the user moves to another Project, but survives the Project a launch restores", () => {
    const open = { ...DEFAULT_ALL_PROJECTS_VIEW_MEMORY, open: true };
    expect(allProjectsViewAfterProjectChange(open, "project-a", "project-b").open).toBe(false);
    expect(allProjectsViewAfterProjectChange(open, undefined, "project-a")).toBe(open);
    expect(allProjectsViewAfterProjectChange(open, "project-a", "project-a")).toBe(open);
  });

  it("lays the open view over the Project's own rail only when there is more than one Project", () => {
    const open = { ...DEFAULT_ALL_PROJECTS_VIEW_MEMORY, open: true };
    expect(sidebarViewFor(open, 3, "overview")).toBe("allProjects");
    expect(sidebarViewFor(open, 1, "overview")).toBe("overview");
    expect(sidebarViewFor(DEFAULT_ALL_PROJECTS_VIEW_MEMORY, 3, "history")).toBe("history");
  });
});
