import { describe, expect, it } from "vitest";
import {
  DEFAULT_ALL_PROJECTS_VIEW_MEMORY,
  readAllProjectsViewMemory,
  sidebarViewFor,
  toggleAllProjectsFilter,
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
  it("starts closed, unfiltered, with the quiet sections folded", () => {
    expect(readAllProjectsViewMemory(memoryStorage())).toEqual({
      open: false,
      projectIds: [],
      collapsedSections: ["resting", "older", "stopped"],
    });
  });

  it("restores the open view, its Project filter, and its folded sections", () => {
    const storage = memoryStorage();
    let memory = { ...DEFAULT_ALL_PROJECTS_VIEW_MEMORY, open: true };
    memory = toggleAllProjectsFilter(memory, "project-a");
    memory = toggleAllProjectsFilter(memory, "project-b");
    memory = toggleAllProjectsFilter(memory, "project-a");
    memory = toggleAllProjectsSection(memory, "stopped");
    memory = toggleAllProjectsSection(memory, "inProgress");
    writeAllProjectsViewMemory(memory, storage);

    expect(readAllProjectsViewMemory(storage)).toEqual({
      open: true,
      projectIds: ["project-b"],
      collapsedSections: ["resting", "older", "inProgress"],
    });
  });

  it("keeps an explicit choice to unfold every section", () => {
    const storage = memoryStorage(JSON.stringify({ open: true, projectIds: [], collapsedSections: [] }));
    expect(readAllProjectsViewMemory(storage).collapsedSections).toEqual([]);
  });

  it("ignores malformed memory", () => {
    expect(readAllProjectsViewMemory(memoryStorage("not json"))).toEqual(DEFAULT_ALL_PROJECTS_VIEW_MEMORY);
    expect(readAllProjectsViewMemory(memoryStorage(JSON.stringify(["allProjects"])))).toEqual(DEFAULT_ALL_PROJECTS_VIEW_MEMORY);
    expect(readAllProjectsViewMemory(memoryStorage(JSON.stringify({
      open: "yes",
      projectIds: ["project-a", "", 4, "project-a"],
      collapsedSections: ["stopped", "favorites", "stopped"],
    })))).toEqual({ open: false, projectIds: ["project-a"], collapsedSections: ["stopped"] });
  });

  it("survives a blocked preference store", () => {
    expect(() => writeAllProjectsViewMemory(DEFAULT_ALL_PROJECTS_VIEW_MEMORY, {
      setItem: () => { throw new Error("blocked"); },
    })).not.toThrow();
  });

  it("lays the open view over the Project's own rail only when there is more than one Project", () => {
    const open = { ...DEFAULT_ALL_PROJECTS_VIEW_MEMORY, open: true };
    expect(sidebarViewFor(open, 3, "overview")).toBe("allProjects");
    expect(sidebarViewFor(open, 1, "overview")).toBe("overview");
    expect(sidebarViewFor(DEFAULT_ALL_PROJECTS_VIEW_MEMORY, 3, "history")).toBe("history");
  });
});
