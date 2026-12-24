import { routeHref, type Route } from "./route.js";

/** The Project the dashboard is about. A Project in the address always wins;
    elsewhere it is the one last looked at, kept for the next visit. Null is
    all Projects. */
const KEY = "termloop-teams.project";

export function readProject(): string | null {
  try {
    return window.localStorage.getItem(KEY) || null;
  } catch {
    return null;
  }
}

export function keepProject(projectId: string | null): void {
  try {
    if (projectId === null) window.localStorage.removeItem(KEY);
    else window.localStorage.setItem(KEY, projectId);
  } catch {
    // Storage can be unavailable (private mode); the choice then lasts the visit.
  }
}

/** The Project a link names, or null. */
export function routeProject(route: Route): string | null {
  if (route.view === "run") return route.run.projectId;
  if (route.view === "runs") return route.filter.projectId ?? null;
  return "projectId" in route ? route.projectId : null;
}

/** The Project to use where the address names none. `known` are the server's
    Projects, null until they were read. */
export function rememberedProject(remembered: string | null, known: readonly string[] | null): string | null {
  if (known === null) return remembered;
  if (known.length === 1) return known[0]!;
  return remembered !== null && known.includes(remembered) ? remembered : null;
}

export function chosenProject(route: Route, remembered: string | null, known: readonly string[] | null): string | null {
  const named = routeProject(route);
  if (named !== null) return known === null || known.includes(named) ? named : null;
  // These two show every Project, whatever was chosen before.
  if (known !== null && (route.view === "overview" || (route.view === "runs" && known.length !== 1))) return null;
  return rememberedProject(remembered, known);
}

/** A Project's changes, or the overview without one. */
export function homeRoute(projectId: string | null): Route {
  return projectId === null ? { view: "overview" } : { view: "board", projectId, attentionOnly: false };
}

export function runsRoute(projectId: string | null): Route {
  return { view: "runs", filter: projectId === null ? {} : { projectId } };
}

/** Where choosing a Project leads from `route`: the same kind of page, without
    what only the Project left behind has. */
export function switchHref(route: Route, projectId: string | null): string {
  if (projectId === null) return routeHref({ view: "overview" });
  switch (route.view) {
    case "board":
      return routeHref({ view: "board", projectId, attentionOnly: route.attentionOnly, ...(route.layout ? { layout: route.layout } : {}) });
    case "workflow": case "developers": case "projectSettings":
      return routeHref({ view: route.view, projectId });
    case "requests": case "request":
      return routeHref({ view: "requests", projectId });
    case "runs": {
      const { taskId: _taskId, ...filter } = route.filter;
      return routeHref({ view: "runs", filter: { ...filter, projectId } });
    }
    default:
      return routeHref(homeRoute(projectId));
  }
}
