import type { WorkflowAssistantSubjectKind } from "@termloop/contract/current";
import { REQUEST_PARTS, type RequestPart } from "../model/request-flow.js";
import { repositoryInputProblem } from "./project-setup.js";
import { RUN_KINDS, RUN_RESULTS, type RunFilter, type RunKey } from "./runs.js";

/** Hash routes, so the daemon can serve the bundle as static files without
    rewrite rules and every view stays deep-linkable:

    - `#/`                                   overview across Projects
    - `#/projects/<projectId>`               a Project's board
    - `#/projects/<projectId>?attention`     the board, only changes needing a person
    - `#/projects/<projectId>?list&step=<id>`  the changes at one step
    - `#/projects/<projectId>/changes/<taskId>`  one change's path
    - `#/projects/<projectId>/settings`      the Project's settings
    - `#/projects/<projectId>/settings/run-environment`  the same, at its run
      environment
    - `#/projects/<projectId>/developers`    whose pull requests agents work on
    - `#/projects/<projectId>/requests`      what people asked for in Slack
    - `#/projects/<projectId>/requests?only=<part>`  the open ones that wait
      for the same thing
    - `#/projects/<projectId>/requests/<requestId>`  one request
    - `#/projects/<projectId>/workflow`      its steps and where each answer leads
    - `#/projects/<projectId>/workflow?ask=<kind>:<id>`  the same, about to ask
      the assistant about a step or an agent, or for a `new-agent`
    - `#/projects/<projectId>/workflow?change=<taskId>`  the same, following
      one change on every line
    - `#/add-project`                        add a Project (admins only)
    - `#/add-project?repository=<owner/name>`  the same, for this repository
    - `#/agents`                             the server's Team agents
    - `#/agents/<agentId>`                   one agent
    - `#/tools`                              what agents may use outside
    - `#/runs`                               every run of an agent, narrowed by
      `?agent=`, `project=`, `change=<taskId>` and `result=`
    - `#/runs/<projectId>/<kind>/<runId>`    one run
    - `#/runs/new`                           give an agent work (admins only)
    - `#/members`                            who has access
    - `#/runtimes`                           the agent programs on the server
    - `#/github`                             the server's GitHub connection
    - `#/slack`                              the server's Slack connection
    - `#/docker`                             whether the container engine is big enough (admins only)
    - `#/health`                             what the server uses and what runs left behind

    Links from before still open their page: `#/work`, `#/team`,
    `#/team/agents`, `#/team/agents/<agentId>`, `#/team/members`,
    `#/team/tools` and `#/team/runtimes`. They are read as they are, never
    rewritten, so the back button works across them. */
export type Route =
  | Readonly<{ view: "overview" }>
  | Readonly<{ view: "addProject"; repository?: string }>
  | Readonly<{ view: "github" }>
  | Readonly<{ view: "slack" }>
  | Readonly<{ view: "packages" }>
  | Readonly<{ view: "health" }>
  | Readonly<{ view: "docker" }>
  | Readonly<{ view: "runs"; filter: RunFilter }>
  | Readonly<{ view: "run"; run: RunKey }>
  | Readonly<{ view: "newWork" }>
  | TeamRoute
  | Readonly<{ view: "board"; projectId: string; attentionOnly: boolean; layout?: "list"; step?: string }>
  | Readonly<{ view: "change"; projectId: string; taskId: string }>
  | Readonly<{ view: "projectSettings"; projectId: string; /** What the page opens at. */ section?: "runEnvironment" }>
  | Readonly<{ view: "developers"; projectId: string }>
  | Readonly<{ view: "requests"; projectId: string; /** Only the open ones that wait for this. */ only?: RequestPart }>
  | Readonly<{ view: "request"; projectId: string; requestId: string }>
  | Readonly<{ view: "workflow"; projectId: string; ask?: WorkflowAsk; taskId?: string }>;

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

/** The pages that were under Team once. */
function parseOldTeamRoute(segments: readonly string[]): TeamRoute {
  if (segments[1] === "members") return { view: "teamMembers" };
  if (segments[1] === "tools") return { view: "teamTools" };
  if (segments[1] === "runtimes") return { view: "teamRuntimes" };
  return parseAgents(segments[1] === "agents" ? segments.slice(1) : []);
}

function parseAgents(segments: readonly string[]): TeamRoute {
  const agentId = segments[1] && segments.length === 2 ? decode(segments[1]) : null;
  return agentId ? { view: "teamAgent", agentId } : { view: "teamAgents" };
}

function parseRuns(segments: readonly string[], query: string): Route {
  if (segments[1] === "new" && segments.length === 2) return { view: "newWork" };
  const kind = RUN_KINDS.find((value) => value === segments[2]);
  const [projectId, id] = [decode(segments[1] ?? ""), decode(segments[3] ?? "")];
  if (kind && projectId && id && segments.length === 4) return { view: "run", run: { projectId, kind, id } };
  const flags = query.split("&");
  const flag = (name: string) => decode(flags.find((value) => value.startsWith(`${name}=`))?.slice(name.length + 1) ?? "");
  const [agentId, project, taskId] = [flag("agent"), flag("project"), flag("change")];
  const result = RUN_RESULTS.find((value) => value === flag("result"));
  return { view: "runs", filter: { ...(agentId ? { agentId } : {}), ...(project ? { projectId: project } : {}), ...(taskId ? { taskId } : {}), ...(result ? { result } : {}) } };
}

function runsHref({ agentId, projectId, taskId, result }: RunFilter): string {
  const flags = Object.entries({ agent: agentId, project: projectId, change: taskId, result }).flatMap(([name, value]) => value ? [`${name}=${encodeURIComponent(value)}`] : []);
  return `#/runs${flags.length ? `?${flags.join("&")}` : ""}`;
}

function decode(segment: string): string | null {
  try {
    const value = decodeURIComponent(segment);
    return value.length > 0 && value.length <= 200 ? value : null;
  } catch {
    return null;
  }
}

function parseAsk(flags: readonly string[]): WorkflowAsk | null {
  const flag = flags.find((value) => value.startsWith("ask="));
  if (flag === "ask=new-agent") return "new-agent";
  const [, kind, raw] = /^ask=(step|teamAgent):(.+)$/.exec(flag ?? "") ?? [];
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
  if (segments[0] === "slack" && segments.length === 1) return { view: "slack" };
  if (segments[0] === "health" && segments.length === 1) return { view: "health" };
  if (segments[0] === "packages" && segments.length === 1) return { view: "packages" };
  if (segments[0] === "docker" && segments.length === 1) return { view: "docker" };
  if (segments[0] === "agents") return parseAgents(segments);
  if (segments[0] === "tools" && segments.length === 1) return { view: "teamTools" };
  if (segments[0] === "members" && segments.length === 1) return { view: "teamMembers" };
  if (segments[0] === "runtimes" && segments.length === 1) return { view: "teamRuntimes" };
  if (segments[0] === "runs") return parseRuns(segments, query);
  if (segments[0] === "work" && segments.length === 1) return { view: "runs", filter: {} };
  if (segments[0] === "team") return parseOldTeamRoute(segments);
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
  if (segments[2] === "settings" && segments[3] === "run-environment" && segments.length === 4) return { view: "projectSettings", projectId, section: "runEnvironment" };
  if (segments[2] === "developers" && segments.length === 3) return { view: "developers", projectId };
  if (segments[2] === "requests" && segments.length <= 4) {
    const requestId = decode(segments[3] ?? "");
    if (requestId) return { view: "request", projectId, requestId };
    const only = REQUEST_PARTS.find((part) => query.split("&").includes(`only=${part}`));
    return { view: "requests", projectId, ...(only ? { only } : {}) };
  }
  if (segments[2] === "workflow" && segments.length === 3) {
    const flags = query.split("&");
    const ask = parseAsk(flags);
    const taskId = decode(flags.find((flag) => flag.startsWith("change="))?.slice(7) ?? "");
    return { view: "workflow", projectId, ...(ask ? { ask } : {}), ...(taskId ? { taskId } : {}) };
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
    case "slack":
      return "#/slack";
    case "packages":
      return "#/packages";
    case "health":
      return "#/health";
    case "docker":
      return "#/docker";
    case "runs":
      return runsHref(route.filter);
    case "run":
      return `#/runs/${encodeURIComponent(route.run.projectId)}/${route.run.kind}/${encodeURIComponent(route.run.id)}`;
    case "newWork":
      return "#/runs/new";
    case "teamAgents":
      return "#/agents";
    case "teamAgent":
      return `#/agents/${encodeURIComponent(route.agentId)}`;
    case "teamMembers":
      return "#/members";
    case "teamTools":
      return "#/tools";
    case "teamRuntimes":
      return "#/runtimes";
    case "board": {
      const flags = [route.attentionOnly ? "attention" : "", route.layout === "list" ? "list" : "", route.step ? `step=${encodeURIComponent(route.step)}` : ""].filter(Boolean);
      return `#/projects/${encodeURIComponent(route.projectId)}${flags.length ? `?${flags.join("&")}` : ""}`;
    }
    case "change":
      return `#/projects/${encodeURIComponent(route.projectId)}/changes/${encodeURIComponent(route.taskId)}`;
    case "projectSettings":
      return `#/projects/${encodeURIComponent(route.projectId)}/settings${route.section ? "/run-environment" : ""}`;
    case "developers":
      return `#/projects/${encodeURIComponent(route.projectId)}/developers`;
    case "requests":
      return `#/projects/${encodeURIComponent(route.projectId)}/requests${route.only ? `?only=${route.only}` : ""}`;
    case "request":
      return `#/projects/${encodeURIComponent(route.projectId)}/requests/${encodeURIComponent(route.requestId)}`;
    case "workflow": {
      const flags = [
        ...route.ask ? [`ask=${route.ask === "new-agent" ? route.ask : `${route.ask.kind}:${encodeURIComponent(route.ask.id)}`}`] : [],
        ...route.taskId ? [`change=${encodeURIComponent(route.taskId)}`] : [],
      ];
      return `#/projects/${encodeURIComponent(route.projectId)}/workflow${flags.length ? `?${flags.join("&")}` : ""}`;
    }
  }
}
