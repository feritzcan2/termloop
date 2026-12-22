import type { WorkspaceView } from "./workspace-view-memory.js";

/// Client-local memory for the cross-Project agent view. A Project remembers
/// its own rail in `workspace-view-memory.ts`; this view belongs to no Project,
/// so whether it is open, how it groups agents, and which groups are folded
/// are remembered once for the whole window. Core owns none of this presentation preference.
const ALL_PROJECTS_VIEW_KEY = "termloop.allProjectsView.v1";

/// What the sidebar shows: one Project's remembered rail, or every Project's
/// agents together.
export type SidebarView = WorkspaceView | "allProjects";

/// The view lists agents under one heading per Project, or under one heading
/// per state with each row naming its Project.
export type AllProjectsGrouping = "project" | "state";

/// The state headings of the grouping by state, in the Agents rail's order:
/// who waits on the user, who was interrupted, who works, who rests, then the
/// quiet tail, split here by when each Agent was last active.
export const ALL_PROJECTS_STATE_IDS = ["actionNeeded", "interrupted", "inProgress", "resting", "earlierToday", "lastWeek", "older", "stopped"] as const;
export type AllProjectsStateId = typeof ALL_PROJECTS_STATE_IDS[number];

export type AllProjectsViewMemory = Readonly<{
  open: boolean;
  groupBy: AllProjectsGrouping;
  /// Projects whose group is folded to its heading.
  collapsedProjectIds: readonly string[];
  /// State headings folded when grouping by state. Each grouping keeps its own
  /// folds, so switching back and forth restores both.
  collapsedSections: readonly AllProjectsStateId[];
}>;

/// Across every Project the quiet states are the long ones: Agents parked but
/// not yet closed or archived pile up there. Grouped by state they start
/// folded to a heading and a count, except the Agents last active today: those
/// are the ones worth remembering.
export const DEFAULT_ALL_PROJECTS_VIEW_MEMORY: AllProjectsViewMemory = {
  open: false,
  groupBy: "project",
  collapsedProjectIds: [],
  collapsedSections: ["resting", "lastWeek", "older", "stopped"],
};

function isStateId(value: unknown): value is AllProjectsStateId {
  return typeof value === "string" && (ALL_PROJECTS_STATE_IDS as readonly string[]).includes(value);
}

export function readAllProjectsViewMemory(storage?: Pick<Storage, "getItem">): AllProjectsViewMemory {
  try {
    const source = storage ?? (typeof window === "undefined" ? undefined : window.localStorage);
    if (!source) return DEFAULT_ALL_PROJECTS_VIEW_MEMORY;
    const parsed = JSON.parse(source.getItem(ALL_PROJECTS_VIEW_KEY) ?? "null") as unknown;
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return DEFAULT_ALL_PROJECTS_VIEW_MEMORY;
    const { open, groupBy, collapsedProjectIds, collapsedSections } = parsed as Record<string, unknown>;
    return {
      open: open === true,
      groupBy: groupBy === "state" ? "state" : "project",
      collapsedProjectIds: Array.isArray(collapsedProjectIds)
        ? [...new Set(collapsedProjectIds.filter((id): id is string => typeof id === "string" && id.length > 0))]
        : [],
      collapsedSections: Array.isArray(collapsedSections)
        ? [...new Set(collapsedSections.filter(isStateId))]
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

export function toggleAllProjectsGroup(memory: AllProjectsViewMemory, projectId: string): AllProjectsViewMemory {
  const collapsedProjectIds = memory.collapsedProjectIds.includes(projectId)
    ? memory.collapsedProjectIds.filter((candidate) => candidate !== projectId)
    : [...memory.collapsedProjectIds, projectId];
  return { ...memory, collapsedProjectIds };
}

export function toggleAllProjectsSection(memory: AllProjectsViewMemory, stateId: AllProjectsStateId): AllProjectsViewMemory {
  const collapsedSections = memory.collapsedSections.includes(stateId)
    ? memory.collapsedSections.filter((candidate) => candidate !== stateId)
    : [...memory.collapsedSections, stateId];
  return { ...memory, collapsedSections };
}

export function setAllProjectsGrouping(memory: AllProjectsViewMemory, groupBy: AllProjectsGrouping): AllProjectsViewMemory {
  return memory.groupBy === groupBy ? memory : { ...memory, groupBy };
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
