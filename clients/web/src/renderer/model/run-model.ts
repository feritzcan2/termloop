import type { AgentRunDto, AgentRunGetResult, AgentRunOutcome, AgentRunResult, AgentWorkState, PlaybookCriterionStatus } from "@termloop/contract/current";
import { routeHref } from "../state/route.js";
import type { RunFilter, RunKey } from "../state/runs.js";
import type { TeamsProjectSnapshot, TeamsSnapshot } from "../state/teams-snapshot.js";
import type { StatusTone } from "../ui/icons.js";
import { actionReasonLabel } from "./action-model.js";
import { actorLabel } from "./change-model.js";
import { formatDuration } from "./duration.js";
import { commandsLabel } from "./fixer-model.js";
import { providerMark, type FlowMark } from "./flow-tools.js";
import { activityView, type ActivityView } from "./run-activity.js";
import { requestFailure } from "./request-model.js";
import { channelLabel } from "./slack-model.js";
import { providerLabel } from "./team-model.js";
import { cleanLine, cleanText, githubCommitUrl, githubPullRequestUrl, shortCommit } from "./untrusted.js";
import { projectRepository, workFailureLabel, workSourceLabel, workWaitLabel } from "./work-model.js";
import { waitRemedy, type WaitRemedy } from "./wait-remedy.js";

/** One run as a row of a list. All texts are cleaned. */
export type RunView = Readonly<{
  key: RunKey;
  /** Its page; for a turn of a request, the request's. */
  href: string;
  mark: FlowMark;
  agentName: string;
  /** The agent's page, while the server has the agent. */
  agentId: string | null;
  projectName: string;
  /** The change's title, or what the agent was asked for. */
  title: string;
  pullRequest: string | null;
  /** The change's page, while there is one. */
  taskId: string | null;
  /** The step, what its action does, or where its request was made. */
  at: string;
  label: string;
  tone: StatusTone;
  over: boolean;
  atEpochMs: number;
  duration: string;
  /** The state a cancel would apply to; null when there is nothing to cancel. */
  cancellable: AgentWorkState | null;
}>;

const OUTCOMES: Record<AgentRunOutcome, Readonly<{ label: string; tone: StatusTone }>> = {
  queued: { label: "Waits for its turn", tone: "waiting" },
  preparing: { label: "Getting ready", tone: "evaluating" },
  running: { label: "Running", tone: "evaluating" },
  passed: { label: "Yes", tone: "passed" },
  waiting: { label: "Not yet", tone: "waiting" },
  blocked: { label: "No", tone: "blocked" },
  rewound: { label: "No, sent back", tone: "blocked" },
  interrupted: { label: "Interrupted", tone: "notRecorded" },
  pushed: { label: "Pushed a commit", tone: "passed" },
  nothingPushed: { label: "Pushed nothing", tone: "blocked" },
  done: { label: "Done", tone: "passed" },
  unclear: { label: "Ended unclear", tone: "notRecorded" },
  pullRequestOpened: { label: "Opened a pull request", tone: "passed" },
  nothingToSubmit: { label: "Changed nothing", tone: "notRecorded" },
  cancelled: { label: "Cancelled", tone: "notRecorded" },
  failed: { label: "Did not finish", tone: "blocked" },
  asked: { label: "Asked", tone: "waiting" },
  replied: { label: "Answered", tone: "waiting" },
  defined: { label: "Wrote a definition", tone: "waiting" },
};

const REQUEST_FAILURES: Record<NonNullable<AgentRunDto["requestFailure"]>, string> = {
  agentUnavailable: "No agent for it",
  agentCouldNotStart: "Could not start",
  signInMissing: "Never began to work",
  agentStopped: "Stopped with an error",
  noAnswer: "No answer",
  timedOut: "Took too long",
  serverRestarted: "Interrupted",
};

const UNTITLED: Record<AgentRunDto["kind"], string> = { check: "Untitled change", fix: "Untitled change", action: "Untitled change", setup: "Preparing the Project", work: "Untitled work", request: "Untitled request", containerHelp: "A question about Docker", stepHelp: "How a step is done" };

export const RESULT_LABELS: Record<AgentRunResult, string> = { running: "Running", yes: "Yes", no: "No", waiting: "Not yet", failed: "Failed" };

function projectOf(snapshot: TeamsSnapshot, projectId: string): TeamsProjectSnapshot | undefined {
  return snapshot.projects.find((value) => value.project.id === projectId);
}

/** The name the run had. One without a name ran as its provider's own agent,
    or is of an agent that was deleted before names were kept. */
function agentNameOf(run: AgentRunDto): string {
  if (run.kind === "setup") return "Setup agent";
  if (run.kind === "stepHelp") return "Step helper";
  const name = cleanLine(run.agentName, 80);
  if (name) return name;
  if (run.teamAgentId) return "Deleted agent";
  return run.provider ? providerLabel(run.provider) : "Agent";
}

/** What came of a run, in the server's word for it. */
export function outcomeOf(outcome: string): Readonly<{ label: string; tone: StatusTone }> {
  return OUTCOMES[outcome as AgentRunOutcome] ?? { label: cleanLine(outcome, 40), tone: "notRecorded" };
}

export function runView(run: AgentRunDto, snapshot: TeamsSnapshot, now: number): RunView {
  const project = projectOf(snapshot, run.projectId);
  const outcome = outcomeOf(run.outcome);
  const over = run.finishedAtEpochMs !== undefined;
  const cancellable = run.workState === "queued" || run.workState === "preparing" || run.workState === "working" ? run.workState : null;
  const key = { projectId: run.projectId, kind: run.kind, id: run.id };
  return {
    key,
    href: routeHref(run.requestId ? { view: "request", projectId: run.projectId, requestId: run.requestId } : { view: "run", run: key }),
    mark: providerMark(run.provider),
    agentName: agentNameOf(run),
    agentId: snapshot.teamAgents?.agents.some((agent) => agent.id === run.teamAgentId) ? run.teamAgentId! : null,
    // The chat about Docker belongs to none.
    projectName: run.kind === "containerHelp" ? "" : cleanLine(project?.project.name, 120) || "Unnamed Project",
    title: cleanLine(run.title, 200) || (UNTITLED[run.kind] ?? "Untitled run"),
    pullRequest: run.pullRequestNumber === undefined ? null : `#${run.pullRequestNumber}`,
    taskId: run.taskId !== undefined && project?.tasks.some((task) => task.id === run.taskId) ? run.taskId : null,
    at: cleanLine(run.actionName, 120) || cleanLine(run.stepTitle, 120) || (run.channelName ? `Slack ${channelLabel(run.channelName)}` : run.kind === "containerHelp" ? "Docker setup" : ""),
    label: run.trial || run.first ? `Trial: ${outcome.label}` : (run.requestFailure && REQUEST_FAILURES[run.requestFailure]) ?? (run.kind === "setup" && run.outcome === "waiting" ? "Needs a password" : outcome.label),
    // Nobody has to act on an answer in a chat.
    tone: run.kind === "containerHelp" && run.outcome === "replied" ? "passed" : outcome.tone,
    over,
    atEpochMs: run.atEpochMs,
    duration: run.startedAtEpochMs === undefined ? "" : formatDuration(run.startedAtEpochMs, run.finishedAtEpochMs ?? now),
    cancellable,
  };
}

/** The runs of one day, as the server's clock in UTC has it. */
export type RunDay = Readonly<{ day: string; label: string; runs: readonly RunView[] }>;

const DAY = 24 * 60 * 60_000;
const dayOf = (epochMs: number) => new Date(epochMs).toISOString().slice(0, 10);

export function runDays(runs: readonly RunView[], now: number): readonly RunDay[] {
  const days: { day: string; label: string; runs: RunView[] }[] = [];
  for (const run of runs) {
    const day = dayOf(run.atEpochMs);
    const last = days.at(-1);
    if (last?.day === day) { last.runs.push(run); continue; }
    days.push({ day, label: day === dayOf(now) ? "Today" : day === dayOf(now - DAY) ? "Yesterday" : day, runs: [run] });
  }
  return days;
}

const CRITERIA: Record<PlaybookCriterionStatus, Readonly<{ label: string; tone: StatusTone }>> = {
  met: { label: "Met", tone: "passed" },
  unmet: { label: "Not met", tone: "blocked" },
  unknown: { label: "Not known", tone: "waiting" },
};

export type CriterionView = Readonly<{ criterion: string; evidence: string; label: string; tone: StatusTone }>;

/** A commit or a pull request, linked when its repository is known. */
export type RunReference = Readonly<{ label: string; url: string | null }>;

/** One run with everything that is recorded of it. What is empty or null was
    not recorded, and the page leaves it out. */
export type RunDetailView = RunView & Readonly<{
  kind: AgentRunDto["kind"];
  /** Why it ran, in a sentence; empty when nobody can tell. */
  cause: string;
  askedLabel: string;
  asked: string;
  /** What the agent answered or said about what it did. */
  said: string;
  /** Why it waits, failed or changed nothing. */
  why: string;
  /** What ends the wait. */
  remedy: WaitRemedy | null;
  criteria: readonly CriterionView[];
  commands: string;
  /** What it says and does; null when that was not recorded. */
  activity: ActivityView | null;
  model: string;
  provider: string;
  pullRequestUrl: string | null;
  commit: RunReference | null;
  pushedCommit: RunReference | null;
  branch: string;
  baseBranch: string;
  stepTitle: string;
  actionName: string;
  /** The change whose step asked for this work, while there is one. */
  askedByTaskId: string | null;
  requestId: string | null;
  startedAtEpochMs: number | null;
  finishedAtEpochMs: number | null;
}>;

function causeOf(detail: AgentRunGetResult): string {
  const { run, workflow } = detail;
  const step = cleanLine(workflow?.milestoneTitle ?? run.stepTitle, 200);
  if (run.trial && run.kind !== "check") return `A trial of this action of "${step}". The change did not move.`;
  if (run.trial) return `A trial of "${step}". The answer was only shown, and the change did not move.`;
  if (workflow) return `The workflow asked for it, after "${step}" was answered ${workflow.answer} for #${workflow.pullRequestNumber}.`;
  if (detail.requestedBy) return `Asked by ${actorLabel(detail.requestedBy)}, through ${workSourceLabel(detail.source)}.`;
  if (detail.conversation) return detail.conversation === "continued" ? "The agent went on with its earlier conversation." : "The earlier conversation could not be continued, so the agent read the whole thread again.";
  if (run.kind === "containerHelp") return "Asked on the Docker page.";
  if (run.kind === "stepHelp") {
    const action = cleanLine(run.actionName, 200);
    return action ? `Finds out how the action "${action}" of "${step}" is best done.` : `Finds out how "${step}" is best answered.`;
  }
  if (run.kind === "fix") return `"${step}" was answered no${detail.attempt ? `. This was attempt ${detail.attempt} to fix it` : ""}.`;
  if (run.kind === "action" && detail.answer) return `"${step}" was answered ${detail.answer}.`;
  return "";
}

/** Then the detail is all the agent itself said about it. */
function changedNothing({ run, finding }: AgentRunGetResult): boolean {
  return run.outcome === "nothingToSubmit" && !finding;
}

function whyOf(detail: AgentRunGetResult): string {
  const { run } = detail;
  if (run.outcome === "queued") return workWaitLabel(detail.waitReason);
  const finding = detail.finding === "unsure" ? "It could not tell what caused the problem." : detail.finding ? "This change did not cause the problem." : "";
  return [
    detail.failure ? workFailureLabel(detail.failure) : "",
    run.requestFailure ? requestFailure({ failure: run.requestFailure }) : "",
    detail.actionReason ? actionReasonLabel(detail.actionReason) : "",
    finding,
    changedNothing(detail) ? "" : cleanText(detail.detail, 1_000),
  ].filter(Boolean).join(" ");
}

const ASKED: Record<AgentRunDto["kind"], string> = { check: "What was asked", fix: "What it had to fix", action: "What was asked", work: "What was asked", request: "What was asked", containerHelp: "What was asked", setup: "What was asked", stepHelp: "What was asked" };

export function runDetailView(detail: AgentRunGetResult, snapshot: TeamsSnapshot, now: number): RunDetailView {
  const { run } = detail;
  const project = projectOf(snapshot, run.projectId);
  const repository = project ? projectRepository(project) : null;
  const reference = (oid: string | undefined): RunReference | null => {
    const label = shortCommit(oid);
    return label ? { label, url: githubCommitUrl(repository, oid) } : null;
  };
  return {
    ...runView(run, snapshot, now),
    kind: run.kind,
    cause: causeOf(detail),
    askedLabel: ASKED[run.kind] ?? "What was asked",
    asked: cleanText(detail.asked, 8_192),
    said: cleanText(detail.evidence ?? detail.summary ?? (changedNothing(detail) ? detail.detail : undefined), 1_000),
    why: whyOf(detail),
    remedy: waitRemedy(run.outcome === "queued" ? detail.waitReason : detail.actionReason),
    criteria: (detail.criteria ?? []).map(({ criterion, status, evidence }) => ({
      criterion: cleanLine(criterion, 300), evidence: cleanText(evidence, 600), ...(CRITERIA[status] ?? { label: cleanLine(status, 40), tone: "notRecorded" as const }),
    })),
    commands: detail.readingOnly ? "Only read: the Project was not ready for tests" : commandsLabel(detail.commands),
    activity: activityView(detail),
    model: cleanLine(run.model, 80),
    provider: run.provider ? providerLabel(run.provider) : "",
    pullRequestUrl: run.pullRequestNumber === undefined ? null : githubPullRequestUrl(repository, run.pullRequestNumber),
    commit: reference(detail.commit),
    pushedCommit: reference(detail.pushedCommit),
    branch: cleanLine(detail.branch, 255),
    baseBranch: cleanLine(detail.baseBranch, 255),
    stepTitle: cleanLine(run.stepTitle, 200),
    actionName: cleanLine(run.actionName, 200),
    askedByTaskId: detail.askedByTaskId !== undefined && project?.tasks.some((task) => task.id === detail.askedByTaskId) ? detail.askedByTaskId : null,
    requestId: run.requestId ?? null,
    startedAtEpochMs: run.startedAtEpochMs ?? null,
    finishedAtEpochMs: run.finishedAtEpochMs ?? null,
  };
}

/** The agents a list can be narrowed to: those of the server, and the one
    asked for even when it was deleted. */
export function runAgentChoices(snapshot: TeamsSnapshot, filter: RunFilter): readonly Readonly<{ id: string; name: string }>[] {
  const known = (snapshot.teamAgents?.agents ?? []).map((agent) => ({ id: agent.id, name: cleanLine(agent.name, 80) || "Unnamed agent" }));
  return !filter.agentId || known.some((agent) => agent.id === filter.agentId) ? known : [...known, { id: filter.agentId, name: "Deleted agent" }];
}
