import type { WorkspaceView } from "./workspace-view-memory.js";

/// Client-local memory for the cross-Project agent view. A Project remembers
/// its own rail in `workspace-view-memory.ts`; this view belongs to no Project,
/// so whether it is open and which state sections are folded are remembered
/// once for the whole window. Core owns none of this presentation preference.
const ALL_PROJECTS_VIEW_KEY = "termloop.allProjectsView.v1";

/// What the sidebar shows: one Project's remembered rail, or every Project's
/// agents together.
export type SidebarView = WorkspaceView | "allProjects";

export const ALL_PROJECTS_SECTION_IDS = ["actionNeeded", "interrupted", "inProgress", "resting", "older", "stopped"] as const;
export type AllProjectsSectionId = typeof ALL_PROJECTS_SECTION_IDS[number];

export type AllProjectsViewMemory = Readonly<{
  open: boolean;
  collapsedSections: readonly AllProjectsSectionId[];
}>;

/// Across every Project the quiet sections are the long ones: Agents parked
/// but not yet closed or archived pile up there. They start folded to a
/// heading and a count, so the view opens on who is waiting, who was
/// interrupted, and who is working.
export const DEFAULT_ALL_PROJECTS_VIEW_MEMORY: AllProjectsViewMemory = {
  open: false,
  collapsedSections: ["resting", "older", "stopped"],
};

function isSectionId(value: unknown): value is AllProjectsSectionId {
  return typeof value === "string" && (ALL_PROJECTS_SECTION_IDS as readonly string[]).includes(value);
}

export function readAllProjectsViewMemory(storage?: Pick<Storage, "getItem">): AllProjectsViewMemory {
  try {
    const source = storage ?? (typeof window === "undefined" ? undefined : window.localStorage);
    if (!source) return DEFAULT_ALL_PROJECTS_VIEW_MEMORY;
    const parsed = JSON.parse(source.getItem(ALL_PROJECTS_VIEW_KEY) ?? "null") as unknown;
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return DEFAULT_ALL_PROJECTS_VIEW_MEMORY;
    const { open, collapsedSections } = parsed as Record<string, unknown>;
    return {
      open: open === true,
      collapsedSections: Array.isArray(collapsedSections)
        ? [...new Set(collapsedSections.filter(isSectionId))]
        : DEFAULT_ALL_PROJECTS_VIEW_MEMORY.collapsedSections,
    };
  } catch {
    return DEFAULT_ALL_PROJECTS_VIEW_MEMORY;
  }
}

export function writeAllProjectsViewMemory(memory: AllProjectsViewMemory, storage?: Pick<Storage, "setItem">): void {
  try {
    const target = storage ?? (typeof window === "undefined" ? undefined : window.localStorage);
    target?.setItem(ALL_PROJECTS_VIEW_KEY, JSON.stringify(memory));
  } catch {
    // A blocked or full preference store must not prevent in-session navigation.
  }
}

export function toggleAllProjectsSection(memory: AllProjectsViewMemory, sectionId: AllProjectsSectionId): AllProjectsViewMemory {
  const collapsedSections = memory.collapsedSections.includes(sectionId)
    ? memory.collapsedSections.filter((candidate) => candidate !== sectionId)
    : [...memory.collapsedSections, sectionId];
  return { ...memory, collapsedSections };
}

/// The view is a place to look across Projects, not a second Project switcher:
/// opening one of its rows hands the sidebar back to that row's Project.
export function closeAllProjectsView(memory: AllProjectsViewMemory): AllProjectsViewMemory {
  return memory.open ? { ...memory, open: false } : memory;
}

/// Choosing another Project in the switcher closes the view, so the sidebar
/// shows the Project the switcher names. The first Project a launch restores
/// (from none) is not a choice, so the view survives it.
export function allProjectsViewAfterProjectChange(
  memory: AllProjectsViewMemory,
  previousProjectId: string | undefined,
  projectId: string | undefined,
): AllProjectsViewMemory {
  return previousProjectId !== undefined && previousProjectId !== projectId ? closeAllProjectsView(memory) : memory;
}

/// The view exists to compare Projects, so with fewer than two it yields to the
/// selected Project's own rail without forgetting that it was open.
export function sidebarViewFor(
  memory: AllProjectsViewMemory,
  projectCount: number,
  projectView: WorkspaceView,
): SidebarView {
  return memory.open && projectCount > 1 ? "allProjects" : projectView;
}
