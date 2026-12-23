import type { WorkflowAssistantSubjectKind } from "@termloop/contract/current";
import { repositoryInputProblem } from "./project-setup.js";

/** Hash routes, so the daemon can serve the bundle as static files without
    rewrite rules and every view stays deep-linkable:

    - `#/`                                   overview across Projects
    - `#/projects/<projectId>`               a Project's board
    - `#/projects/<projectId>?attention`     the board, only changes needing a person
    - `#/projects/<projectId>?list&step=<id>`  the changes at one step
    - `#/projects/<projectId>/changes/<taskId>`  one change's path
    - `#/projects/<projectId>/settings`      the Project's settings
    - `#/projects/<projectId>/workflow`      its steps and where each answer leads
    - `#/projects/<projectId>/workflow?ask=<kind>:<id>`  the same, about to ask
      the assistant about a step or an agent, or for a `new-agent`
    - `#/add-project`                        add a Project (admins only)
    - `#/add-project?repository=<owner/name>`  the same, for this repository
    - `#/work`                               work people asked agents for
    - `#/team/agents`                        the server's Team agents
    - `#/team/agents/<agentId>`              one agent
    - `#/team/members`                       who has access
    - `#/team/tools`                         what agent actions may use outside
    - `#/team/runtimes`                      the agent programs on the server
    - `#/github`                             the server's GitHub connection */
export type Route =
  | Readonly<{ view: "overview" }>
  | Readonly<{ view: "addProject"; repository?: string }>
  | Readonly<{ view: "github" }>
  | Readonly<{ view: "work" }>
  | TeamRoute
  | Readonly<{ view: "board"; projectId: string; attentionOnly: boolean; layout?: "list"; step?: string }>
  | Readonly<{ view: "change"; projectId: string; taskId: string }>
  | Readonly<{ view: "projectSettings"; projectId: string }>
  | Readonly<{ view: "workflow"; projectId: string; ask?: WorkflowAsk }>;

/** What the assistant is asked about. The server also knows a Job as a
    subject, but no page shows one to ask about. */
export type WorkflowSubject = Readonly<{ kind: Exclude<WorkflowAssistantSubjectKind, "job">; id: string }>;
export type WorkflowAsk = WorkflowSubject | "new-agent";

export function isWorkflowSubject(subject: Readonly<{ kind: WorkflowAssistantSubjectKind; id: string }>): subject is WorkflowSubject {
  return subject.kind !== "job";
}

export type TeamRoute =
  | Readonly<{ view: "teamAgents" }>
  | Readonly<{ view: "teamAgent"; agentId: string }>
  | Readonly<{ view: "teamMembers" }>
  | Readonly<{ view: "teamTools" }>
  | Readonly<{ view: "teamRuntimes" }>;

export function isTeamRoute(route: Route): route is TeamRoute {
  return route.view === "teamAgents" || route.view === "teamAgent" || route.view === "teamMembers" || route.view === "teamTools" || route.view === "teamRuntimes";
}

function parseTeamRoute(segments: readonly string[]): TeamRoute {
  if (segments[1] === "members") return { view: "teamMembers" };
  if (segments[1] === "tools") return { view: "teamTools" };
  if (segments[1] === "runtimes") return { view: "teamRuntimes" };
  const agentId = segments[1] === "agents" && segments[2] && segments.length === 3 ? decode(segments[2]) : null;
  return agentId ? { view: "teamAgent", agentId } : { view: "teamAgents" };
}

function decode(segment: string): string | null {
  try {
    const value = decodeURIComponent(segment);
    return value.length > 0 && value.length <= 200 ? value : null;
  } catch {
    return null;
  }
}

function parseAsk(query: string): WorkflowAsk | null {
  if (query === "ask=new-agent") return "new-agent";
  const [, kind, raw] = /^ask=(step|teamAgent):([^&]+)$/.exec(query) ?? [];
  const id = raw ? decode(raw) : null;
  return id ? { kind: kind as WorkflowSubject["kind"], id } : null;
}

export function parseRoute(hash: string): Route {
  const raw = hash.startsWith("#") ? hash.slice(1) : hash;
  const [path = "", query = ""] = raw.split("?", 2);
  const segments = path.split("/").filter(Boolean);
  if (segments[0] === "add-project" && segments.length === 1) {
    const repository = query.startsWith("repository=") ? decode(query.slice("repository=".length)) : null;
    return { view: "addProject", ...(repository && repositoryInputProblem(repository) === null ? { repository } : {}) };
  }
  if (segments[0] === "github" && segments.length === 1) return { view: "github" };
  if (segments[0] === "work" && segments.length === 1) return { view: "work" };
  if (segments[0] === "team") return parseTeamRoute(segments);
  if (segments[0] !== "projects" || !segments[1]) return { view: "overview" };
  const projectId = decode(segments[1]);
  if (!projectId) return { view: "overview" };
  if (segments.length === 2) {
    const flags = query.split("&");
    const step = decode(flags.find((flag) => flag.startsWith("step="))?.slice(5) ?? "");
    return {
      view: "board",
      projectId,
      attentionOnly: flags.includes("attention"),
      ...(flags.includes("list") ? { layout: "list" as const } : {}),
      ...(step ? { step } : {}),
    };
  }
  if (segments[2] === "settings" && segments.length === 3) return { view: "projectSettings", projectId };
  if (segments[2] === "workflow" && segments.length === 3) {
    const ask = parseAsk(query);
    return { view: "workflow", projectId, ...(ask ? { ask } : {}) };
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
      return `#/add-project${route.repository ? `?repository=${encodeURIComponent(route.repository)}` : ""}`;
    case "github":
      return "#/github";
    case "work":
      return "#/work";
    case "teamAgents":
      return "#/team/agents";
    case "teamAgent":
      return `#/team/agents/${encodeURIComponent(route.agentId)}`;
    case "teamMembers":
      return "#/team/members";
    case "teamTools":
      return "#/team/tools";
    case "teamRuntimes":
      return "#/team/runtimes";
    case "board": {
      const flags = [route.attentionOnly ? "attention" : "", route.layout === "list" ? "list" : "", route.step ? `step=${encodeURIComponent(route.step)}` : ""].filter(Boolean);
      return `#/projects/${encodeURIComponent(route.projectId)}${flags.length ? `?${flags.join("&")}` : ""}`;
    }
    case "change":
      return `#/projects/${encodeURIComponent(route.projectId)}/changes/${encodeURIComponent(route.taskId)}`;
    case "projectSettings":
      return `#/projects/${encodeURIComponent(route.projectId)}/settings`;
    case "workflow":
      return `#/projects/${encodeURIComponent(route.projectId)}/workflow${route.ask ? `?ask=${route.ask === "new-agent" ? route.ask : `${route.ask.kind}:${encodeURIComponent(route.ask.id)}`}` : ""}`;
  }
}
