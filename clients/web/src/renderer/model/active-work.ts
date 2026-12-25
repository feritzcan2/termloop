import type { AgentRunDto, AgentRunKind } from "@termloop/contract/current";
import { routeHref } from "../state/route.js";
import type { AttentionNotes } from "./attention.js";
import { cleanLine } from "./untrusted.js";

/** What goes on in a Project now, one line of the menu each. */
export type ActiveLine = Readonly<{
  key: string;
  /** Who does what, or what an agent does to which change or request. */
  words: string;
  /** All of it, on hover. */
  title: string;
  href: string;
  /** It did not begin yet. */
  waits: boolean;
  /** Since when, by the server's clock; null while nobody knows. */
  since: number | null;
}>;

/** A chat about Docker is no work on a Project. */
const VERBS: Record<Exclude<AgentRunKind, "containerHelp">, readonly [now: string, later: string]> = {
  check: ["Reviewing", "review"],
  fix: ["Fixing", "fix"],
  action: ["Following up", "follow up"],
  work: ["Writing", "write"],
  request: ["Answering", "answer"],
};

const isWork = (run: AgentRunDto) => run.kind !== "containerHelp" && run.finishedAtEpochMs === undefined;

function runLine(run: AgentRunDto): ActiveLine {
  const [now, later] = VERBS[run.kind as keyof typeof VERBS] ?? ["Working on", "work on"];
  const title = cleanLine(run.title, 200);
  const about = run.pullRequestNumber === undefined ? title && `: ${title}` : ` #${run.pullRequestNumber}`;
  const waits = run.outcome === "queued";
  const agent = cleanLine(run.agentName, 80);
  return {
    key: `${run.kind}:${run.id}`,
    words: `${waits ? `Waiting to ${later}` : now}${about}`,
    title: [title, agent].filter(Boolean).join(", "),
    href: routeHref(run.requestId ? { view: "request", projectId: run.projectId, requestId: run.requestId } : { view: "run", run: { projectId: run.projectId, kind: run.kind, id: run.id } }),
    waits,
    since: waits ? null : run.startedAtEpochMs ?? run.atEpochMs,
  };
}

/** The oldest first, so that a line keeps its place; those that wait last. */
export function activeWork(projectId: string, { environments, runs }: AttentionNotes): readonly ActiveLine[] {
  const environment = environments.get(projectId);
  const waits = (run: AgentRunDto) => Number(run.outcome === "queued");
  return [
    ...environment?.doing ? [{ key: "environment", words: environment.doing, title: environment.doing, href: routeHref({ view: "projectSettings", projectId, section: "runEnvironment" }), waits: environment.since === null, since: environment.since }] : [],
    ...runs.filter((run) => run.projectId === projectId && isWork(run)).sort((left, right) => waits(left) - waits(right) || left.atEpochMs - right.atEpochMs || left.id.localeCompare(right.id)).map(runLine),
  ];
}

/** How many agents work in each Project now. */
export function runningCounts({ runs }: AttentionNotes): ReadonlyMap<string, number> {
  const counts = new Map<string, number>();
  for (const run of runs) if (isWork(run) && run.outcome !== "queued") counts.set(run.projectId, (counts.get(run.projectId) ?? 0) + 1);
  return counts;
}
