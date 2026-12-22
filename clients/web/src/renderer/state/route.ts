/** Hash routes, so the daemon can serve the bundle as static files without
    rewrite rules and every view stays deep-linkable:

    - `#/`                                   overview across Projects
    - `#/projects/<projectId>`               a Project's board
    - `#/projects/<projectId>?attention`     the board, only changes needing a person
    - `#/projects/<projectId>/changes/<taskId>`  one change's path
    - `#/add-project`                        add a Project (admins only) */
export type Route =
  | Readonly<{ view: "overview" }>
  | Readonly<{ view: "addProject" }>
  | Readonly<{ view: "board"; projectId: string; attentionOnly: boolean; layout?: "list" }>
  | Readonly<{ view: "change"; projectId: string; taskId: string }>;

function decode(segment: string): string | null {
  try {
    const value = decodeURIComponent(segment);
    return value.length > 0 && value.length <= 200 ? value : null;
  } catch {
    return null;
  }
}

export function parseRoute(hash: string): Route {
  const raw = hash.startsWith("#") ? hash.slice(1) : hash;
  const [path = "", query = ""] = raw.split("?", 2);
  const segments = path.split("/").filter(Boolean);
  if (segments[0] === "add-project" && segments.length === 1) return { view: "addProject" };
  if (segments[0] !== "projects" || !segments[1]) return { view: "overview" };
  const projectId = decode(segments[1]);
  if (!projectId) return { view: "overview" };
  if (segments.length === 2) {
    const flags = query.split("&");
    return {
      view: "board",
      projectId,
      attentionOnly: flags.includes("attention"),
      ...(flags.includes("list") ? { layout: "list" as const } : {}),
    };
  }
  if (segments[2] === "changes" && segments[3] && segments.length === 4) {
    const taskId = decode(segments[3]);
    if (taskId) return { view: "change", projectId, taskId };
  }
  return { view: "board", projectId, attentionOnly: false };
}

export function routeHref(route: Route): string {
  switch (route.view) {
    case "overview":
      return "#/";
    case "addProject":
      return "#/add-project";
    case "board": {
      const flags = [route.attentionOnly ? "attention" : "", route.layout === "list" ? "list" : ""].filter(Boolean);
      return `#/projects/${encodeURIComponent(route.projectId)}${flags.length ? `?${flags.join("&")}` : ""}`;
    }
    case "change":
      return `#/projects/${encodeURIComponent(route.projectId)}/changes/${encodeURIComponent(route.taskId)}`;
  }
}
