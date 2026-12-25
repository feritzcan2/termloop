import type { AgentRunDto, ContainerRuntimeState, PackageRegistryStatusDto } from "@termloop/contract/current";
import type { RequestSummary } from "../state/requests.js";
import type { Route } from "../state/route.js";
import { agentReady, type SetupReadiness } from "../state/server-readiness.js";
import type { SlackStatus } from "../state/slack.js";
import type { TeamsProjectSnapshot, TeamsSnapshot } from "../state/teams-snapshot.js";
import { environmentState, type EnvironmentState } from "./environment-state.js";
import { requestStanding } from "./request-model.js";
import { serverTroubles } from "./server-trouble.js";
import { cleanLine } from "./untrusted.js";

/** What waits for a person besides the changes, each in the words of the
    amber mark on the entry whose page has it. What the server works on or
    tries again by itself waits for nobody. */

/** What the dashboard was told so far; what is not known marks nothing. */
export type AttentionNotes = Readonly<{
  environments: ReadonlyMap<string, EnvironmentNote>;
  requests: ReadonlyMap<string, Need | null>;
  /** Those at work or waiting for their turn, in all Projects. */
  runs: readonly AgentRunDto[];
  registries: PackageRegistryStatusDto | null;
  slack: string | null;
  readiness: SetupReadiness | null;
}>;

export type EnvironmentNote = Pick<EnvironmentState, "needs" | "brief" | "line" | "since" | "registry" | "agentRunId">;
export type Need = Readonly<{ count: number; words: string }>;
export type ProjectNeeds = Readonly<{ requests: Need | null; settings: string | null; developers: string | null; /** What is missing, besides what is said about the server. */ missing: readonly Missing[] }>;

/** Something a person has to do before agents can work, and the page for it. */
export type Missing = Readonly<{ /** What to do. */ words: string; /** What is wrong, for the mark. */ mark: string; route: Route }>;

export type AttentionMarks = Readonly<{
  projects: ReadonlyMap<string, ProjectNeeds>;
  github: string | null;
  slack: string | null;
  packages: string | null;
  /** About an agent program, on Runtimes. */
  agents: string | null;
  /** What the server misses. */
  missing: readonly Missing[];
}>;

export const NO_MARKS: AttentionMarks = { projects: new Map(), github: null, slack: null, packages: null, agents: null, missing: [] };

/** "3 need a person" */
export function needWords(count: number, who = "a person"): string {
  return `${count} ${count === 1 ? "needs" : "need"} ${who}`;
}

export function environmentNote(status: Parameters<typeof environmentState>[0]): EnvironmentNote {
  const state = environmentState(status);
  return { needs: state?.needs ?? null, brief: state?.brief ?? null, line: state?.line ?? "", since: state?.since ?? null, registry: state?.registry ?? null, agentRunId: state?.working ? state.agentRunId : null };
}

/** The requests an admin can move on. One that waits for an answer does so in
    Slack, from who asked for it. */
export function requestNeed(requests: readonly RequestSummary[]): Need | null {
  const waiting = requests.filter((request) => request.state !== "waitingForPerson" && requestStanding(request, null).group === "person");
  const count = waiting.length;
  if (!count) return null;
  return { count, words: waiting.every(({ state }) => state === "waitingForApproval") ? `${count} ${count === 1 ? "waits" : "wait"} for approval` : needWords(count) };
}

/** The server connects again by itself unless Slack refuses it. */
export function slackNeed({ state, reason }: SlackStatus): string | null {
  if (state !== "disconnected" || reason === "unreachable" || reason === "rateLimited") return null;
  return reason === "scopeMissing" ? "Slack misses a permission" : "Slack needs new keys";
}

function packagesNeed({ registries, needed, storedUnreadable }: PackageRegistryStatusDto): string | null {
  if (storedUnreadable) return "The passwords cannot be read";
  const hosts = [...needed, ...registries.filter(({ state }) => state === "rejected")].map(({ host }) => cleanLine(host, 260));
  return hosts.length > 1 ? `${hosts.length} registries need a password` : hosts.length ? `${hosts[0]} needs a password` : null;
}

const passwordWords = (host: string, rejected: boolean) => `${rejected ? "Replace" : "Add"} password for ${cleanLine(host, 260)}`;
const passwordMark = (rejected: boolean) => rejected ? "Needs a new password" : "Needs a password";

/** The hosts whose password a Project waits for. The list of passwords is
    newer than what was said about its environment. */
function passwordsMissing(projectId: string | null, registries: PackageRegistryStatusDto | null, environment: EnvironmentNote | undefined): readonly Readonly<{ host: string; rejected: boolean }>[] {
  if (!registries) return environment?.registry ? [{ host: environment.registry.host, rejected: environment.registry.reason === "rejected" }] : [];
  const concerns = ({ projectIds }: Readonly<{ projectIds: readonly string[] }>) => projectId === null || projectIds.includes(projectId);
  return [
    ...registries.needed.filter(concerns).map(({ host }) => ({ host, rejected: false })),
    ...registries.registries.filter((registry) => registry.state === "rejected" && concerns(registry)).map(({ host }) => ({ host, rejected: true })),
  ];
}

/** A person has to change something before writing to GitHub works again. */
const PUBLISHING_ENDED: ReadonlySet<string> = new Set(["permissionDenied", "credentialsInvalid", "notFound", "rejected"]);

type Unread = (method: string, projectId: string) => boolean;

function projectNeeds({ project, playbook, pullRequestSources, developers }: TeamsProjectSnapshot, unread: Unread, notes: AttentionNotes): ProjectNeeds {
  const environment = notes.environments.get(project.id);
  const atEnvironment: Route = { view: "projectSettings", projectId: project.id, section: "runEnvironment" };
  const settings: Missing[] = passwordsMissing(project.id, notes.registries, environment).map(({ host, rejected }) => ({ words: passwordWords(host, rejected), mark: passwordMark(rejected), route: atEnvironment }));
  if (!playbook && !unread("playbook.get", project.id)) settings.push({ words: "Finish setting up this Project", mark: "Setup is not finished", route: { view: "projectSettings", projectId: project.id } });
  else if (!pullRequestSources.length && !unread("taskSource.list", project.id)) settings.push({ words: "Choose a branch to follow", mark: "Follows no branch", route: { view: "projectSettings", projectId: project.id } });
  const { needs = null, registry = null } = environment ?? {};
  if (needs && !registry && !settings.some(({ mark }) => mark === needs)) settings.push({ words: needs, mark: needs, route: atEnvironment });
  // Before anybody opened a pull request there is nobody to turn on.
  const nobody = developers?.onlyEnabled && developers.developers.some(({ bot }) => !bot) && !developers.developers.some(({ enabled }) => enabled);
  const refused = pullRequestSources.some(({ publishVerdicts, verdictPublication }) => publishVerdicts && PUBLISHING_ENDED.has(verdictPublication?.failureReason ?? ""));
  return {
    requests: notes.requests.get(project.id) ?? null,
    settings: settings[0]?.mark ?? (refused ? "Results are not published" : null),
    developers: nobody ? "No developer is turned on" : null,
    missing: nobody ? [...settings, { words: "Turn on a developer", mark: "No developer is turned on", route: { view: "developers", projectId: project.id } }] : settings,
  };
}

function serverMissing(snapshot: TeamsSnapshot, readiness: SetupReadiness | null, docker: ContainerRuntimeState | undefined): readonly Missing[] {
  const missing: Missing[] = serverTroubles(snapshot, readiness, docker).map(({ todo, mark, view }) => ({ words: todo, mark, route: { view } }));
  if (readiness && !readiness.agents.some(agentReady) && !missing.some(({ route }) => route.view === "teamRuntimes")) {
    // Before GitHub, as on the first page.
    const at = missing.findIndex(({ route }) => route.view === "github");
    missing.splice(at < 0 ? missing.length : at, 0, { words: "Sign in an agent program", mark: "No agent program can run", route: { view: "teamRuntimes" } });
  }
  if (snapshot.projects.length) return missing;
  // Its first page has all of it, in the order it is done.
  return [...missing, { words: "Add a Project", mark: "No Project yet", route: { view: "overview" } } as const].map((one) => ({ ...one, route: { view: "overview" } }));
}

/** For an admin: nobody else can do any of it. */
export function attentionMarks(snapshot: TeamsSnapshot, notes: AttentionNotes, docker?: ContainerRuntimeState): AttentionMarks {
  const unread: Unread = (method, projectId) => snapshot.unavailable?.some((part) => part.method === method && part.projectIds.includes(projectId)) ?? false;
  const missing = serverMissing(snapshot, notes.readiness, docker);
  const mark = (view: "github" | "teamRuntimes") => missing.filter(({ route }) => route.view === view).map((one) => one.mark).join(", ") || null;
  return {
    projects: new Map(snapshot.projects.map((project) => [project.project.id, projectNeeds(project, unread, notes)])),
    github: mark("github"),
    slack: notes.slack,
    packages: notes.registries && packagesNeed(notes.registries),
    agents: mark("teamRuntimes"),
    missing,
  };
}

/** What the menu lists as missing for the chosen Project, or for all. */
export function missingFor(projectId: string | null, marks: AttentionMarks, notes: AttentionNotes): readonly Missing[] {
  return [...marks.missing, ...projectId === null
    ? notes.registries ? passwordsMissing(null, notes.registries, undefined).map(({ host, rejected }): Missing => ({ words: passwordWords(host, rejected), mark: passwordMark(rejected), route: { view: "packages" } })) : []
    : marks.projects.get(projectId)?.missing ?? []];
}
