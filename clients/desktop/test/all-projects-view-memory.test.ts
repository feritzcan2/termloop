import { describe, expect, it } from "vitest";
import {
  DEFAULT_ALL_PROJECTS_VIEW_MEMORY,
  allProjectsViewAfterProjectChange,
  readAllProjectsViewMemory,
  setAllProjectsGrouping,
  sidebarViewFor,
  toggleAllProjectsGroup,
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
  it("starts closed, grouped by Project with every group open and the quiet states folded", () => {
    expect(readAllProjectsViewMemory(memoryStorage())).toEqual({ open: false, groupBy: "project", collapsedSections: ["resting", "lastWeek", "older", "stopped"], collapsedProjectIds: [] });
  });

  it("restores the grouping by state and its folded state headings, apart from the Project folds", () => {
    const storage = memoryStorage();
    let memory = setAllProjectsGrouping({ ...DEFAULT_ALL_PROJECTS_VIEW_MEMORY, open: true }, "state");
    memory = toggleAllProjectsSection(memory, "stopped");
    memory = toggleAllProjectsSection(memory, "actionNeeded");
    memory = toggleAllProjectsGroup(memory, "project-a");
    writeAllProjectsViewMemory(memory, storage);

    expect(readAllProjectsViewMemory(storage)).toEqual({
      open: true,
      groupBy: "state",
      collapsedProjectIds: ["project-a"],
      collapsedSections: ["resting", "lastWeek", "older", "actionNeeded"],
    });
    expect(setAllProjectsGrouping(memory, "state")).toBe(memory);
  });

  it("restores the open view and its folded Project groups", () => {
    const storage = memoryStorage();
    let memory = { ...DEFAULT_ALL_PROJECTS_VIEW_MEMORY, open: true };
    memory = toggleAllProjectsGroup(memory, "project-a");
    memory = toggleAllProjectsGroup(memory, "project-b");
    memory = toggleAllProjectsGroup(memory, "project-a");
    writeAllProjectsViewMemory(memory, storage);

    expect(readAllProjectsViewMemory(storage)).toEqual({ open: true, groupBy: "project", collapsedSections: ["resting", "lastWeek", "older", "stopped"], collapsedProjectIds: ["project-b"] });
  });

  it("ignores malformed memory", () => {
    expect(readAllProjectsViewMemory(memoryStorage("not json"))).toEqual(DEFAULT_ALL_PROJECTS_VIEW_MEMORY);
    expect(readAllProjectsViewMemory(memoryStorage(JSON.stringify(["allProjects"])))).toEqual(DEFAULT_ALL_PROJECTS_VIEW_MEMORY);
    expect(readAllProjectsViewMemory(memoryStorage(JSON.stringify({
      open: "yes",
      groupBy: "status",
      collapsedProjectIds: ["project-a", "", 4, "project-a"],
      collapsedSections: ["stopped", "nope", 3, "stopped"],
    })))).toEqual({ open: false, groupBy: "project", collapsedProjectIds: ["project-a"], collapsedSections: ["stopped"] });
  });

  it("drops an earlier build's Project filter and keeps its folded state headings", () => {
    expect(readAllProjectsViewMemory(memoryStorage(JSON.stringify({
      open: true,
      projectIds: ["project-a"],
      collapsedSections: ["stopped"],
    })))).toEqual({ open: true, groupBy: "project", collapsedProjectIds: [], collapsedSections: ["stopped"] });
  });

  it("survives a blocked preference store", () => {
    expect(() => writeAllProjectsViewMemory(DEFAULT_ALL_PROJECTS_VIEW_MEMORY, {
      setItem: () => { throw new Error("blocked"); },
    })).not.toThrow();
  });

  it("closes when the user moves to another Project, keeping its folded groups", () => {
    const open = { ...DEFAULT_ALL_PROJECTS_VIEW_MEMORY, open: true, collapsedProjectIds: ["project-c"] };
    expect(allProjectsViewAfterProjectChange(open, "project-a", "project-b")).toEqual({ ...open, open: false });
    expect(allProjectsViewAfterProjectChange(DEFAULT_ALL_PROJECTS_VIEW_MEMORY, "project-a", "project-b")).toBe(DEFAULT_ALL_PROJECTS_VIEW_MEMORY);
  });

  it("stays open for the Project a launch restores and for the switch its own row made", () => {
    const open = { ...DEFAULT_ALL_PROJECTS_VIEW_MEMORY, open: true };
    expect(allProjectsViewAfterProjectChange(open, undefined, "project-a")).toBe(open);
    expect(allProjectsViewAfterProjectChange(open, "project-a", "project-a")).toBe(open);
    expect(allProjectsViewAfterProjectChange(open, "project-a", "project-b", "project-b")).toBe(open);
    expect(allProjectsViewAfterProjectChange(open, "project-a", "project-c", "project-b").open).toBe(false);
  });

  it("lays the open view over the Project's own rail only when there is more than one Project", () => {
    const open = { ...DEFAULT_ALL_PROJECTS_VIEW_MEMORY, open: true };
    expect(sidebarViewFor(open, 3, "overview")).toBe("allProjects");
    expect(sidebarViewFor(open, 1, "overview")).toBe("overview");
    expect(sidebarViewFor(DEFAULT_ALL_PROJECTS_VIEW_MEMORY, 3, "history")).toBe("history");
  });
});
