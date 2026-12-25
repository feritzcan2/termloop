import type { AgentRunDto, AgentRunKind } from "@termloop/contract/current";
import { routeHref } from "../state/route.js";
import type { AttentionNotes } from "./attention.js";
import { nowWords } from "./run-activity.js";
import { cleanLine } from "./untrusted.js";

/** What goes on in a Project now, one line of the menu each. */
export type ActiveLine = Readonly<{
  key: string;
  /** What goes on, or what an agent does to which change or request. */
  words: string;
  /** All of it, on hover. */
  title: string;
  href: string;
  /** It did not begin yet. */
  waits: boolean;
  /** Since when, by the server's clock; null while nobody knows. */
  since: number | null;
}>;

/** A chat about Docker is no work on a Project; the setup agent has a line of its own. */
const VERBS: Record<Exclude<AgentRunKind, "containerHelp" | "setup">, readonly [now: string, later: string]> = {
  check: ["Reviewing", "review"],
  fix: ["Fixing", "fix"],
  action: ["Following up", "follow up"],
  work: ["Writing", "write"],
  request: ["Answering", "answer"],
  stepHelp: ["Learning", "learn"],
};

const isWork = (run: AgentRunDto) => run.kind !== "containerHelp" && run.finishedAtEpochMs === undefined;

/** The server's own setup and its agent's run are one thing that goes on. */
const ENVIRONMENT = "environment";

const sinceOf = (run: AgentRunDto) => run.outcome === "queued" ? null : run.startedAtEpochMs ?? run.atEpochMs;
const pageOf = ({ projectId, kind, id, requestId }: AgentRunDto) => routeHref(requestId ? { view: "request", projectId, requestId } : { view: "run", run: { projectId, kind, id } });

function runLine(run: AgentRunDto): ActiveLine {
  const [now, later] = VERBS[run.kind as keyof typeof VERBS] ?? ["Working on", "work on"];
  const title = cleanLine(run.title, 200);
  const about = run.pullRequestNumber === undefined ? title && `: ${title}` : ` #${run.pullRequestNumber}`;
  const waits = run.outcome === "queued";
  // A check may review, test or look at an environment: only its step says which.
  const step = run.kind === "check" ? cleanLine(run.stepTitle, 80) : "";
  const does = waits ? `Waiting to ${step ? "run " + step : later}` : step || now;
  return {
    key: `${run.kind}:${run.id}`,
    words: `${run.trial || run.first ? "Trial: " : ""}${does}${about}`,
    title: [title, cleanLine(run.agentName, 80), run.now ? nowWords(run.now) : ""].filter(Boolean).join(", "),
    href: pageOf(run),
    waits,
    since: sinceOf(run),
  };
}

function setupLine(run: AgentRunDto): ActiveLine {
  const does = run.now ? ` ${nowWords(run.now)}` : "";
  return { key: ENVIRONMENT, words: "Setup agent", title: `The setup agent is working out how to build the Project.${does}`, href: pageOf(run), waits: run.outcome === "queued", since: sinceOf(run) };
}

/** The oldest first, so that a line keeps its place; those that wait last. */
export function activeWork(projectId: string, { environments, runs }: AttentionNotes): readonly ActiveLine[] {
  const own = runs.filter((run) => run.projectId === projectId && isWork(run));
  const agent = own.find((run) => run.kind === "setup");
  const environment = agent ? undefined : environments.get(projectId);
  const waits = (run: AgentRunDto) => Number(run.outcome === "queued");
  return [
    ...agent ? [setupLine(agent)] : [],
    ...environment?.brief ? [{ key: ENVIRONMENT, words: environment.brief, title: environment.line, href: routeHref(environment.agentRunId ? { view: "run", run: { projectId, kind: "setup", id: environment.agentRunId } } : { view: "projectSettings", projectId, section: "runEnvironment" }), waits: environment.since === null, since: environment.since }] : [],
    ...own.filter((run) => run !== agent).sort((left, right) => waits(left) - waits(right) || left.atEpochMs - right.atEpochMs || left.id.localeCompare(right.id)).map(runLine),
  ];
}

/** How many agents work in each Project now. */
export function runningCounts({ runs }: AttentionNotes): ReadonlyMap<string, number> {
  const counts = new Map<string, number>();
  for (const run of runs) if (isWork(run) && run.outcome !== "queued") counts.set(run.projectId, (counts.get(run.projectId) ?? 0) + 1);
  return counts;
}
