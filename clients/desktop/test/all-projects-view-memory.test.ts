import { describe, expect, it } from "vitest";
import {
  DEFAULT_ALL_PROJECTS_VIEW_MEMORY,
  allProjectsViewAfterProjectChange,
  readAllProjectsViewMemory,
  sidebarViewFor,
  toggleAllProjectsGroup,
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
  it("starts closed with every Project group open", () => {
    expect(readAllProjectsViewMemory(memoryStorage())).toEqual({ open: false, collapsedProjectIds: [] });
  });

  it("restores the open view and its folded Project groups", () => {
    const storage = memoryStorage();
    let memory = { ...DEFAULT_ALL_PROJECTS_VIEW_MEMORY, open: true };
    memory = toggleAllProjectsGroup(memory, "project-a");
    memory = toggleAllProjectsGroup(memory, "project-b");
    memory = toggleAllProjectsGroup(memory, "project-a");
    writeAllProjectsViewMemory(memory, storage);

    expect(readAllProjectsViewMemory(storage)).toEqual({ open: true, collapsedProjectIds: ["project-b"] });
  });

  it("ignores malformed memory", () => {
    expect(readAllProjectsViewMemory(memoryStorage("not json"))).toEqual(DEFAULT_ALL_PROJECTS_VIEW_MEMORY);
    expect(readAllProjectsViewMemory(memoryStorage(JSON.stringify(["allProjects"])))).toEqual(DEFAULT_ALL_PROJECTS_VIEW_MEMORY);
    expect(readAllProjectsViewMemory(memoryStorage(JSON.stringify({
      open: "yes",
      collapsedProjectIds: ["project-a", "", 4, "project-a"],
    })))).toEqual({ open: false, collapsedProjectIds: ["project-a"] });
  });

  it("drops what an earlier build remembered: a Project filter and folded state sections", () => {
    expect(readAllProjectsViewMemory(memoryStorage(JSON.stringify({
      open: true,
      projectIds: ["project-a"],
      collapsedSections: ["stopped"],
    })))).toEqual({ open: true, collapsedProjectIds: [] });
  });

  it("survives a blocked preference store", () => {
    expect(() => writeAllProjectsViewMemory(DEFAULT_ALL_PROJECTS_VIEW_MEMORY, {
      setItem: () => { throw new Error("blocked"); },
    })).not.toThrow();
  });

  it("closes when the user moves to another Project, keeping its folded groups", () => {
    const open = { open: true, collapsedProjectIds: ["project-c"] };
    expect(allProjectsViewAfterProjectChange(open, "project-a", "project-b")).toEqual({ open: false, collapsedProjectIds: ["project-c"] });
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
