import type { WorkspaceView } from "./workspace-view-memory.js";

/// Client-local memory for the cross-Project agent view. A Project remembers
/// its own rail in `workspace-view-memory.ts`; this view belongs to no Project,
/// so whether it is open and which Project groups are folded are remembered
/// once for the whole window. Core owns none of this presentation preference.
const ALL_PROJECTS_VIEW_KEY = "termloop.allProjectsView.v1";

/// What the sidebar shows: one Project's remembered rail, or every Project's
/// agents together.
export type SidebarView = WorkspaceView | "allProjects";

export type AllProjectsViewMemory = Readonly<{
  open: boolean;
  /// Projects whose group is folded to its heading. An earlier build folded
  /// state sections instead; that memory is ignored.
  collapsedProjectIds: readonly string[];
}>;

export const DEFAULT_ALL_PROJECTS_VIEW_MEMORY: AllProjectsViewMemory = {
  open: false,
  collapsedProjectIds: [],
};

export function readAllProjectsViewMemory(storage?: Pick<Storage, "getItem">): AllProjectsViewMemory {
  try {
    const source = storage ?? (typeof window === "undefined" ? undefined : window.localStorage);
    if (!source) return DEFAULT_ALL_PROJECTS_VIEW_MEMORY;
    const parsed = JSON.parse(source.getItem(ALL_PROJECTS_VIEW_KEY) ?? "null") as unknown;
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return DEFAULT_ALL_PROJECTS_VIEW_MEMORY;
    const { open, collapsedProjectIds } = parsed as Record<string, unknown>;
    return {
      open: open === true,
      collapsedProjectIds: Array.isArray(collapsedProjectIds)
        ? [...new Set(collapsedProjectIds.filter((id): id is string => typeof id === "string" && id.length > 0))]
        : [],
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

export function toggleAllProjectsGroup(memory: AllProjectsViewMemory, projectId: string): AllProjectsViewMemory {
  const collapsedProjectIds = memory.collapsedProjectIds.includes(projectId)
    ? memory.collapsedProjectIds.filter((candidate) => candidate !== projectId)
    : [...memory.collapsedProjectIds, projectId];
  return { ...memory, collapsedProjectIds };
}

/// Choosing another Project in the switcher closes the view, so the sidebar
/// shows the Project the switcher names. Two changes are not that choice and
/// leave it open: the first Project a launch restores (from none), and the
/// switch the view itself makes to open one of its rows, so the user stays in
/// the view while moving between agents of different Projects.
export function allProjectsViewAfterProjectChange(
  memory: AllProjectsViewMemory,
  previousProjectId: string | undefined,
  projectId: string | undefined,
  projectOpenedFromView?: string | undefined,
): AllProjectsViewMemory {
  if (previousProjectId === undefined || previousProjectId === projectId) return memory;
  if (projectId !== undefined && projectId === projectOpenedFromView) return memory;
  return memory.open ? { ...memory, open: false } : memory;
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
