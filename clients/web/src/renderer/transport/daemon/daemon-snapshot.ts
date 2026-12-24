import {
  TermLoopControlError,
  type DeveloperListResult,
  type ParamsFor,
  type PlaybookDto,
  type PlaybookRuntimeResult,
  type ProjectDto,
  type ResultFor,
  type SessionDto,
  type TaskDto,
  type TaskSourcePullRequestCandidateDto,
  type TaskSourcePullRequestDto,
} from "@termloop/contract/current";
import { messagesDevelopers } from "../../model/developer-message.js";
import type { TeamsProjectSnapshot, TeamsSnapshot, UnavailablePart } from "../../state/teams-snapshot.js";

/** Every read the dashboard sends (and the change subscription). The
    transport refuses to send anything else through the read path; the only
    writes it can send are the separate `DASHBOARD_WRITE_METHODS`, and only on
    a connection the server reported as full scope. */
export const DASHBOARD_METHODS = [
  "system.version",
  "system.connectionIdentity",
  "project.list",
  "task.list",
  "playbook.get",
  "playbook.runtime",
  "taskSource.list",
  "taskSource.candidateList",
  "developer.list",
  "session.list",
  "teamAgent.list",
  "control.subscribe",
] as const;

export type DashboardMethod = (typeof DASHBOARD_METHODS)[number];

export function isDashboardMethod(method: string): method is DashboardMethod {
  return (DASHBOARD_METHODS as readonly string[]).includes(method);
}

/** The read calls the loader makes, typed by the generated contract. */
export type DashboardReads = Readonly<{
  call: <M extends DashboardMethod>(method: M, params: ParamsFor<M>) => Promise<ResultFor<M>>;
}>;

/** A refusal that means "this part is not available to this device", as
    opposed to a failure of the connection. `methodNotFound` covers a daemon
    older than the dashboard; `notFound` a Project that vanished mid-load. */
function partUnavailable(error: unknown): boolean {
  return error instanceof TermLoopControlError
    && (error.code === "capabilityDenied" || error.code === "methodNotFound" || error.code === "notFound");
}

// The schema's `taskListParams.limit` maximum (the daemon rejects more).
const TASK_PAGE_LIMIT = 100;
const MAX_TASK_PAGES = 40;

class Unavailable {
  readonly #byMethod = new Map<string, Set<string>>();

  note(method: string, projectId: string | null): void {
    const projects = this.#byMethod.get(method) ?? new Set<string>();
    if (projectId) projects.add(projectId);
    this.#byMethod.set(method, projects);
  }

  parts(): UnavailablePart[] {
    return [...this.#byMethod].map(([method, projects]) => ({ method, projectIds: [...projects].sort() }));
  }
}

async function part<T>(unavailable: Unavailable, method: DashboardMethod, projectId: string | null, read: () => Promise<T>, fallback: T): Promise<T> {
  try {
    return await read();
  } catch (error) {
    if (!partUnavailable(error)) throw error;
    unavailable.note(method, projectId);
    return fallback;
  }
}

async function loadTasks(reads: DashboardReads, projectId: string): Promise<TaskDto[]> {
  const tasks: TaskDto[] = [];
  let cursor: string | null = null;
  for (let page = 0; page < MAX_TASK_PAGES; page += 1) {
    const result: ResultFor<"task.list"> = await reads.call("task.list", {
      projectId,
      archiveScope: "active",
      limit: TASK_PAGE_LIMIT,
      ...(cursor ? { cursor } : {}),
    });
    tasks.push(...result.items);
    cursor = result.next_cursor;
    if (!cursor) break;
  }
  return tasks;
}

async function loadPullRequests(reads: DashboardReads, unavailable: Unavailable, projectId: string): Promise<{
  sources: TaskSourcePullRequestDto[];
  candidates: TaskSourcePullRequestCandidateDto[];
}> {
  const listed = await part(unavailable, "taskSource.list", projectId, () => reads.call("taskSource.list", { projectId }), null);
  const sources = listed?.pullRequestSources ?? [];
  const candidateLists = await Promise.all(sources.map((source) => part(
    unavailable,
    "taskSource.candidateList",
    projectId,
    () => reads.call("taskSource.candidateList", { sourceId: source.id }),
    null,
  )));
  return { sources, candidates: candidateLists.flatMap((list) => list?.pullRequestCandidates ?? []) };
}

/** Read only where a source follows just the developers that are on, or the
    workflow writes to them. A server
    without the list works for everyone. */
async function loadDevelopers(reads: DashboardReads, unavailable: Unavailable, projectId: string, sources: readonly TaskSourcePullRequestDto[], playbook: PlaybookDto | null): Promise<DeveloperListResult | null> {
  if (!sources.some((source) => source.onlyEnabledDevelopers) && !messagesDevelopers(playbook)) return null;
  return part(unavailable, "developer.list", projectId, () => reads.call("developer.list", { projectId }).catch((error: unknown) => {
    if (error instanceof TermLoopControlError && error.code === "methodNotFound") return null;
    throw error;
  }), null);
}

async function loadProject(reads: DashboardReads, unavailable: Unavailable, project: ProjectDto, sessions: readonly SessionDto[] | null): Promise<TeamsProjectSnapshot> {
  const projectId = project.id;
  const [playbook, runtime, tasks, pullRequests] = await Promise.all([
    part<PlaybookDto | null>(unavailable, "playbook.get", projectId, async () => (await reads.call("playbook.get", { projectId })).playbook, null),
    part<PlaybookRuntimeResult | null>(unavailable, "playbook.runtime", projectId, () => reads.call("playbook.runtime", { projectId }), null),
    part<TaskDto[]>(unavailable, "task.list", projectId, () => loadTasks(reads, projectId), []),
    loadPullRequests(reads, unavailable, projectId),
  ]);
  const developers = await loadDevelopers(reads, unavailable, projectId, pullRequests.sources, playbook);
  // `changeFacts.headOid` has no daemon source yet; it stays absent and the
  // views fall back to the last reviewed commit.
  return {
    project,
    playbook,
    runtime,
    tasks,
    pullRequestSources: pullRequests.sources,
    pullRequestCandidates: pullRequests.candidates,
    ...(developers ? { developers } : {}),
    ...(sessions ? { sessions: sessions.filter((session) => session.project_id === projectId) } : {}),
  };
}

/** Assembles the dashboard snapshot from read methods. `project.list` is the
    spine: without it there is no snapshot (the error propagates). Every other
    part that the server refuses is left empty and listed in `unavailable`;
    any other failure propagates so the transport can reconnect. Projects
    load one at a time to keep the connection's in-flight requests small. */
export async function loadDaemonSnapshot(reads: DashboardReads, now: () => number): Promise<TeamsSnapshot> {
  const projects = await reads.call("project.list", {});
  const unavailable = new Unavailable();
  // Sessions are listed once for every Project; the dashboard keeps only
  // their identity, kind and lifecycle to offer watching their terminals.
  const sessions = projects.length ? await part<SessionDto[] | null>(unavailable, "session.list", null, () => reads.call("session.list", {}), null) : null;
  const teamAgents = await part(unavailable, "teamAgent.list", null, () => reads.call("teamAgent.list", {}), null);
  const snapshots: TeamsProjectSnapshot[] = [];
  for (const project of projects) snapshots.push(await loadProject(reads, unavailable, project, sessions));
  const parts = unavailable.parts();
  return { observedAtEpochMs: now(), projects: snapshots, ...(teamAgents ? { teamAgents } : {}), ...(parts.length ? { unavailable: parts } : {}) };
}
