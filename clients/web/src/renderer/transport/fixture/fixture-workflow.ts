import type {
  ChangeHistoryDto, ConfigurationVersionDto, PlaybookDecisionActorDto, PlaybookDto, PlaybookJobDto, PlaybookMilestoneDraftDto, PlaybookMilestoneDto, TeamAgentDto, WorkflowAssistantDto, WorkflowProposalDto,
} from "@termloop/contract/current";
import type { WorkflowSubject } from "../../state/route.js";
import type { FixtureRequestFlows } from "./fixture-requests.js";
import { FIXTURE_FIND, FIXTURE_LOGS, FIXTURE_SEND } from "./fixture-team.js";
import { refusalMessage, type AssistantResult, type WorkflowPort } from "../../state/workflow.js";

export const FIXTURE_JOBS: readonly PlaybookJobDto[] = [
  { id: "tests-cover-the-change", name: "Tests cover the change?", kind: "ask", builtIn: true, question: "Automated tests cover the behaviour this pull request adds or changes, including its error paths." },
  { id: "write-missing-tests", name: "Write missing tests", kind: "do", builtIn: true, instructions: "Write the tests this pull request is missing.\n\n- Cover the behaviour the pull request adds or changes, its error paths, and any bug it fixes.\n- Follow the way this repository already tests.\n- Change only tests and what they need." },
  { id: "ci-green", name: "CI is green", kind: "wait", builtIn: true, deterministicCheck: { kind: "pullRequestChecksPassing", baseBranch: null } },
  { id: "tell-author", name: "Comment on the pull request", kind: "tell", builtIn: true, text: "{{step}} was answered {{answer}}." },
  { id: "job-release-note", name: "Release note written", kind: "ask", builtIn: false, question: "A user-visible change has a release note under docs/releases." },
];

const TEST_WRITER = {
  id: "agent-test-writer", name: "Test Writer", description: "Writes the tests a pull request is missing.",
  instructions: "Write tests only. Follow the test framework and folders this repository already uses, and never change product code.",
  provider: "claude", model: null, reasoning: null, permission: "write",
} as const;

function draftOf({ routineId: _routine, trials: _trials, ...step }: PlaybookMilestoneDto): PlaybookMilestoneDraftDto {
  return step;
}

/** Applying leaves the first runs of the steps that stay as they are. */
function trialsOf(playbook: PlaybookDto | null, id: string): Pick<PlaybookMilestoneDto, "trials"> {
  const trials = playbook?.milestones.find((step) => step.id === id)?.trials;
  return trials ? { trials } : {};
}

/** "Tests cover the change?" after the first step, with an agent that writes
    the missing ones. */
export function fixtureProposal(playbook: PlaybookDto | null): WorkflowProposalDto {
  const steps = playbook?.milestones.map(draftOf) ?? [];
  const tests: PlaybookMilestoneDraftDto = {
    id: "tests-cover", title: "Tests cover the change?", gate: "automatic", completeWhen: FIXTURE_JOBS[0]!.question!, whileWaiting: { mode: "off", instructions: "" },
    retryDelaySeconds: 600, approver: null, deterministicCheck: null, agentReport: "off", teamAgentId: "pr-reviewer", checkId: "tests-cover-the-change",
    fixerTeamAgentId: TEST_WRITER.id, fixerJob: { jobId: "write-missing-tests", name: "Write missing tests", instructions: FIXTURE_JOBS[1]!.instructions! },
  };
  return {
    id: "proposal-tests", title: "Ask for tests after the review", state: "open", movedOn: false,
    attention: [{ kind: "permission", teamAgentId: TEST_WRITER.id, teamAgentName: TEST_WRITER.name, to: "write" }],
    content: {
      workflow: { name: playbook?.activePipelineName ?? "Pull requests", maxStepEntries: playbook?.maxStepEntries ?? null, changePath: playbook?.changePath ?? null, ...linesOf(playbook), steps: [...steps.slice(0, 1), tests, ...steps.slice(1)] },
      teamAgents: [TEST_WRITER],
    },
  };
}

/** Someone is told outside TermLoop once the first step says yes. */
export function fixtureActProposal(playbook: PlaybookDto): WorkflowProposalDto {
  const action = { kind: "agent", jobId: "tell-lee", name: "Tell Lee in Chat", instructions: "Find Lee Moreau in Chat and send one direct message: the pull request passed this step. Name its tickets and add its link. Write to nobody else.", tools: [FIXTURE_FIND, FIXTURE_SEND] } as const;
  const steps = playbook.milestones.map(draftOf).map((step, index) => index ? step : { ...step, onYesActions: [...step.onYesActions ?? [], { ...action, tools: [...action.tools] }] });
  return {
    id: "proposal-act", title: "Write Lee in Chat after the review", state: "open", movedOn: false,
    attention: [{ kind: "outsideAction", milestoneId: steps[0]!.id, milestoneTitle: steps[0]!.title, answer: "yes", actionName: action.name, instructions: action.instructions, tools: [...action.tools] }],
    content: { workflow: { name: playbook.activePipelineName, maxStepEntries: playbook.maxStepEntries ?? null, changePath: playbook.changePath ?? null, ...linesOf(playbook), steps } },
  };
}

/** The last step that writes to somebody on a no posts a comment instead. */
export function fixtureCommentProposal(playbook: PlaybookDto): WorkflowProposalDto {
  const at = playbook.milestones.map((step) => step.onNoActions?.some((action) => action.kind === "agent") ?? false).lastIndexOf(true);
  const steps = playbook.milestones.map(draftOf).map((step, index) => index !== at ? step : { ...step, onNoActions: [...(step.onNoActions ?? []).filter((action) => action.kind !== "agent"), { kind: "comment" as const, text: "This change does not work yet." }] });
  return {
    id: "proposal-comment", title: "Comment instead of a message", state: "open", movedOn: false, attention: [],
    content: { workflow: { name: playbook.activePipelineName, maxStepEntries: playbook.maxStepEntries ?? null, changePath: playbook.changePath ?? null, ...linesOf(playbook), steps } },
  };
}

/** An agent works on GitHub after the first step, and one reads a service the
    account is not connected to yet. */
export function fixtureGitHubProposal(playbook: PlaybookDto): WorkflowProposalDto {
  const action = { kind: "agent" as const, name: "Approve and tell the team", instructions: "Approve this pull request, then send one message to the team channel in Chat with its link.", tools: [FIXTURE_SEND, "mcp__claude_ai_Chat__create_channel"], repository: true };
  const agent = {
    id: "agent-usage-checker", name: "Usage Checker", description: "Looks in the logs whether a change is used and works.",
    instructions: "Find the endpoint the change touches and count its calls and errors since the deployment.", provider: "claude", model: null, reasoning: null, permission: "read", outsideServices: ["New Relic"],
  } as const;
  const used: PlaybookMilestoneDraftDto = {
    id: "used-live", title: "Used without errors?", gate: "automatic", completeWhen: "The logs show at least one call of what this change touches since it was deployed, and no error in those calls.",
    whileWaiting: { mode: "off", instructions: "" }, retryDelaySeconds: 3_600, approver: null, deterministicCheck: null, agentReport: "off", teamAgentId: agent.id,
  };
  const steps = playbook.milestones.map(draftOf).map((step, index) => index ? step : { ...step, onYesActions: [...(step.onYesActions ?? []).filter((value) => value.kind !== "agent"), action] });
  return {
    id: "proposal-github", title: "Approve after the review, and check real usage", state: "open", movedOn: false,
    attention: [{ kind: "outsideAction", milestoneId: steps[0]!.id, milestoneTitle: steps[0]!.title, answer: "yes", actionName: action.name, instructions: action.instructions, tools: action.tools }],
    content: {
      workflow: { name: playbook.activePipelineName, maxStepEntries: playbook.maxStepEntries ?? null, changePath: playbook.changePath ?? null, ...linesOf(playbook), steps: [...steps, used] },
      teamAgents: [{ ...agent, outsideServices: [...agent.outsideServices] }], outsideTools: action.tools, outsideServices: [...agent.outsideServices],
    },
  };
}

/** "Is it used on dev, without errors?" after the dev check, answered from the logs. */
export function fixtureLogsProposal(playbook: PlaybookDto): WorkflowProposalDto {
  const agent = {
    id: "agent-usage-checker", name: "Usage Checker", description: "Looks in the logs whether a change is used and works.",
    instructions: "Look at the dev environment only. Find the endpoint the change touches and count its calls and errors since the deployment.",
    provider: "claude", model: null, reasoning: null, permission: "read", outsideTools: [FIXTURE_LOGS],
  } as const;
  const used: PlaybookMilestoneDraftDto = {
    id: "used-on-dev", title: "Used on dev, without errors?", gate: "automatic", completeWhen: "The logs of the dev environment show at least one call of what this change touches since it was deployed, and no error in those calls.",
    whileWaiting: { mode: "off", instructions: "" }, retryDelaySeconds: 3_600, approver: null, deterministicCheck: null, agentReport: "off", teamAgentId: agent.id,
  };
  return {
    id: "proposal-logs", title: "Check in the logs that a change is used", state: "open", movedOn: false,
    attention: [{ kind: "outsideTools", teamAgentId: agent.id, teamAgentName: agent.name, tools: [...agent.outsideTools] }],
    content: { workflow: { name: playbook.activePipelineName, maxStepEntries: playbook.maxStepEntries ?? null, changePath: playbook.changePath ?? null, ...linesOf(playbook), steps: playbook.milestones.flatMap((step) => step.id === "verified-dev" ? [draftOf(step), used] : [draftOf(step)]) }, teamAgents: [{ ...agent, outsideTools: [...agent.outsideTools] }] },
  };
}

/** Whether approved requests are built. */
export function fixtureBuildProposal(on: boolean): WorkflowProposalDto {
  return {
    id: "proposal-build", title: on ? "Build requests once they are approved" : "Stop building approved requests", state: "open", movedOn: false, attention: [],
    content: { requestFlow: on ? { build: { teamAgentId: "agent-code-fixer", teamAgentName: "Code Fixer", baseBranch: "main" } } : {} },
  };
}

const linesOf = (playbook: PlaybookDto | null) => playbook?.independentLines ? { independentLines: true } : {};

/** What the assistant proposes when each line should start by itself. */
export function fixtureLinesProposal(playbook: PlaybookDto): WorkflowProposalDto {
  return {
    id: "proposal-lines", title: "Let each line start by itself", state: "open", movedOn: false, attention: [],
    content: { workflow: { name: playbook.activePipelineName, maxStepEntries: playbook.maxStepEntries ?? null, changePath: playbook.changePath ?? null, independentLines: true, steps: playbook.milestones.map(draftOf) } },
  };
}

/** What the assistant proposes when it is told how changes go on. */
export function fixturePathProposal(playbook: PlaybookDto): WorkflowProposalDto {
  return {
    id: "proposal-path", title: "Each change in a second pull request", state: "open", movedOn: false, attention: [],
    content: { workflow: { name: playbook.activePipelineName, maxStepEntries: playbook.maxStepEntries ?? null, changePath: "pullRequestPerChange", ...linesOf(playbook), steps: playbook.milestones.map(draftOf) } },
  };
}

const DAY = 24 * 60 * 60_000;

/** What the server counted in a repository like this one. */
export function fixtureHistory(way: "second" | "release" | "single", now: number): ChangeHistoryDto {
  const counts = { released: 0, sameCommits: 0, sameCode: 0, picked: 0, sameTicket: 0, directPushes: 0, notFound: 0, releasePullRequests: 0, secondPullRequests: 0 };
  const hop = { fromBranch: "development", toBranch: "master", medianDelayMs: 2 * DAY, p90DelayMs: 6 * DAY, notOnLater: 4, notOnLaterExamples: [402, 398] };
  const branches = (names: readonly [string, number][]) => names.map(([name, mergedPullRequests]) => ({ name, tracked: true, mergedPullRequests }));
  const base = { countedAtEpochMs: now - DAY, sinceEpochMs: now - 91 * DAY, truncated: false };
  if (way === "single") return { ...base, sinceEpochMs: now - 40 * DAY, truncated: true, branches: branches([["main", 187]]), hops: [] };
  return way === "second"
    ? { ...base, branches: branches([["development", 92], ["master", 79]]), hops: [{ ...hop, ...counts, changes: 81, sameCode: 58, picked: 11, sameTicket: 4, directPushes: 2, notFound: 6, secondPullRequests: 73 }] }
    : { ...base, branches: branches([["development", 104], ["master", 14]]), hops: [{ ...hop, ...counts, changes: 96, released: 88, sameCode: 3, directPushes: 1, notFound: 4, releasePullRequests: 7, secondPullRequests: 3 }] };
}

const BUILD_REPLY = "This decides what follows an approval in Slack. It counts for requests made from now on; the ones there are keep the way they started with.";
const COUNTED_REPLY = "Most changes reach master in a pull request of their own: 73 of the 81 in the last 90 days, usually two days after development. Six more came as hotfixes that never were on development, and two were pushed directly.\n\nI suggest the path with a second pull request for each change. A hotfix stays possible; TermLoop then follows it as a change of its own.";
const LINES_REPLY = "Each line then starts when its own event happens: the pull request is opened, or the change reaches the branch. No line waits for another, so a change that was merged early is still checked. The steps stay as they are. Changes that already reached a branch are not checked there after the fact.";
const LOGS_REPLY = "After the check on dev, a new agent, Usage Checker, looks in the logs whether the change is used there without errors. While there are no calls yet, it looks again every hour.";
const ACT_REPLY = "After a yes at the first step, an agent finds Lee in Chat and sends one direct message with the link. It acts outside TermLoop with the two tools an admin allowed, at most once for each answer, and the pull request goes on whether it worked or not.";
const COMMENT_REPLY = "After a no at that step, TermLoop posts a comment on the pull request and no message is sent any more. The fix stays as it is.";
const GITHUB_REPLY = "After a yes at the first step, an agent approves the pull request and writes the team. At the end, a new agent, Usage Checker, looks in New Relic whether the change is used without errors. New Relic is not connected yet.";
const REQUEST = "Ask whether tests cover the change. If not, have an agent write them.";
const REPLY = "After the review, a second question asks whether tests cover what the pull request changes. If they do not, a new agent, Test Writer, writes them and pushes a commit; then the question is asked again. Nothing else moves.\n\nTest Writer may write code, so look at its instructions before you apply this.";

export type FixtureWorkflowOptions = Readonly<{
  admin: boolean;
  actor: PlaybookDecisionActorDto;
  playbookOf: (projectId: string) => PlaybookDto | null;
  putPlaybook: (playbook: PlaybookDto) => void;
  putAgents: (agents: readonly Omit<TeamAgentDto, "attachments" | "builtIn">[]) => void;
  /** What the assistant turns Build on and off in. */
  flows?: FixtureRequestFlows;
  now: () => number;
  /** How long the assistant seems to work. */
  answerAfterMs?: number;
}>;

/** The Workflow page against nothing. The assistant proposes the same change
    whatever it is asked; an admin applies it in memory. A viewer finds a
    conversation with that proposal open. */
export function fixtureWorkflow(options: FixtureWorkflowOptions): WorkflowPort {
  const { admin, actor, playbookOf, now } = options;
  const refused = { ok: false, message: "This device can only view." } as const;
  const talks = new Map<string, WorkflowAssistantDto>();
  const versions = new Map<string, (ConfigurationVersionDto & { playbook: PlaybookDto })[]>();
  let next = 1;

  /** Stands beside any conversation, as the server's own numbers do. */
  const facts = (projectId: string): Partial<WorkflowAssistantDto> => {
    switch (playbookOf(projectId)?.changePath) {
      case "pullRequestPerChange": return { changeHistory: fixtureHistory("second", now()) };
      case "singleBranch": return { changeHistory: fixtureHistory("single", now()) };
      case "releasePullRequest": return { changeHistory: fixtureHistory("release", now()), ...playbookOf(projectId)?.independentLines ? {} : { changePathMismatch: { seems: "pullRequestPerChange", branch: "master", count: 11, sinceEpochMs: now() - 19 * DAY } } };
      default: return {};
    }
  };
  const started = (projectId: string): WorkflowAssistantDto => admin ? { projectId, messages: [], ...facts(projectId) } : {
    projectId, ...facts(projectId), proposal: fixtureProposal(playbookOf(projectId)),
    messages: [
      { id: "m-1", author: "admin", actor, text: REQUEST, sentAtEpochMs: now() - 9 * 60_000 },
      { id: "m-2", author: "assistant", text: REPLY, sentAtEpochMs: now() - 7 * 60_000, proposalId: "proposal-tests" },
    ],
  };
  const talk = (projectId: string) => talks.get(projectId) ?? started(projectId);
  const put = (value: WorkflowAssistantDto): AssistantResult => { talks.set(value.projectId, value); return { ok: true, value }; };
  const keep = (playbook: PlaybookDto, summary: string, alsoChanged: string[]) => {
    const list = versions.get(playbook.projectId) ?? [];
    list.unshift({ id: `version-${next}`, target: { kind: "playbook", targetId: null }, sequence: next++, content: "", summary, sourceSessionId: null, createdAtEpochMs: now(), playbook, ...(summary ? { appliedBy: actor } : {}), ...(alsoChanged.length ? { alsoChanged } : {}) });
    versions.set(playbook.projectId, list);
  };
  const subjectOf = (subject: WorkflowSubject, projectId: string) => ({
    ...subject, name: playbookOf(projectId)?.milestones.find((step) => step.id === subject.id)?.title ?? subject.id,
  });
  const answer = (projectId: string, turnId: string) => {
    const current = talk(projectId);
    if (current.turn?.id !== turnId || current.turn.state !== "working") return;
    const playbook = playbookOf(projectId);
    const said = current.messages.at(-1)?.text ?? "";
    const proposal = options.flows && /\bbuild/i.test(said) ? fixtureBuildProposal(!options.flows.of(projectId).build) : playbook && /\bindependently\b/i.test(said) ? fixtureLinesProposal(playbook) : playbook && current.changeHistory && playbook.changePath === undefined ? fixturePathProposal(playbook) : playbook && /\bapprove\b/i.test(said) ? fixtureGitHubProposal(playbook) : playbook && /\bchat\b/i.test(said) ? fixtureActProposal(playbook) : playbook && /\bcomment instead\b/i.test(said) ? fixtureCommentProposal(playbook) : playbook?.milestones.some((step) => step.id === "verified-dev") && /\blogs\b/i.test(said) ? fixtureLogsProposal(playbook) : fixtureProposal(playbook);
    put({ ...current, turn: { ...current.turn, state: "answered" }, proposal, messages: [...current.messages, { id: `m-${next++}`, author: "assistant", text: proposal.id === "proposal-build" ? BUILD_REPLY : proposal.id === "proposal-path" ? COUNTED_REPLY : proposal.id === "proposal-github" ? GITHUB_REPLY : proposal.id === "proposal-act" ? ACT_REPLY : proposal.id === "proposal-comment" ? COMMENT_REPLY : proposal.id === "proposal-logs" ? LOGS_REPLY : proposal.id === "proposal-lines" ? LINES_REPLY : REPLY, sentAtEpochMs: now(), proposalId: proposal.id }] });
  };

  return {
    jobs: async () => ({ ok: true, value: FIXTURE_JOBS }),
    assistant: async (projectId) => ({ ok: true, value: talk(projectId) }),
    send: async (projectId, text, subject) => {
      if (!admin) return refused;
      const id = `m-${next++}`;
      const turnId = `turn-${id}`;
      setTimeout(() => answer(projectId, turnId), options.answerAfterMs ?? 2_500);
      const current = talk(projectId);
      return put({
        ...current,
        messages: [...current.messages, { id, author: "admin", actor, text, sentAtEpochMs: now(), ...(subject ? { subject: subjectOf(subject, projectId) } : {}) }],
        turn: { id: turnId, messageId: id, state: "working", startedAtEpochMs: now() },
      });
    },
    findChangePath: async (projectId) => {
      if (!admin) return refused;
      const id = `m-${next++}`;
      const wait = options.answerAfterMs ?? 2_500;
      const branch = playbookOf(projectId)?.changePath === "singleBranch" ? "main" : "master";
      setTimeout(() => {
        const current = talk(projectId);
        if (current.turn?.id !== `turn-${id}` || current.turn.state !== "waiting") return;
        const { waitReason: _reason, countsChanges: _counts, ...turn } = current.turn;
        // The one with a path that no longer fits shows a refusal.
        if (current.changePathMismatch) return void put({ ...current, turn: { ...turn, state: "failed", countsChanges: true, failure: "changesNotCounted", countFailure: "accessRefused" } });
        put({ ...current, changeHistory: fixtureHistory("second", now()), turn: { ...turn, state: "working", startedAtEpochMs: now() } });
        setTimeout(() => answer(projectId, turn.id), wait);
      }, wait);
      const current = talk(projectId);
      return put({
        ...current,
        messages: [...current.messages, { id, author: "admin", actor, text: `Find out how changes reach ${branch}.`, sentAtEpochMs: now() }],
        turn: { id: `turn-${id}`, messageId: id, state: "waiting", waitReason: "countingChanges", countsChanges: true },
      });
    },
    cancel: async (projectId, turnId) => {
      const current = talk(projectId);
      if (!admin) return refused;
      if (current.turn?.id !== turnId || (current.turn.state !== "working" && current.turn.state !== "waiting")) return { ok: false, message: refusalMessage("notRunning", ""), standing: current };
      return put({ ...current, turn: { ...current.turn, state: "cancelled" } });
    },
    apply: async (projectId, proposalId) => {
      const current = talk(projectId);
      const { proposal } = current;
      if (!admin) return refused;
      if (proposal?.id !== proposalId || proposal.state !== "open") return { ok: false, message: refusalMessage("notOpen", ""), standing: current };
      const { workflow, requestFlow, teamAgents = [] } = proposal.content;
      const before = playbookOf(projectId);
      if (requestFlow) options.flows?.build(projectId, requestFlow.build ?? null);
      if (workflow) {
        if (before && !versions.has(projectId)) keep(before, "", []);
        const steps = workflow.steps.map(({ fixerJob, ways: _ways, ...step }): PlaybookMilestoneDto => ({ ...step, ...trialsOf(before, step.id), routineId: before?.milestones.find((old) => old.id === step.id)?.routineId ?? `routine-${step.id}`, agentReport: step.agentReport ?? "off", ...(fixerJob ? { fixerJob } : {}) }));
        const { independentLines: _before, ...rest } = before ?? { projectId, revision: 0, savedPipelines: [], updatedAtEpochMs: now() };
        const playbook: PlaybookDto = { ...rest, activePipelineName: workflow.name, milestones: steps, ...(workflow.changePath ? { changePath: workflow.changePath } : {}), ...(workflow.independentLines ? { independentLines: true } : {}) };
        keep(playbook, proposal.title, teamAgents.map((agent) => `Agent ${agent.name}`));
        options.putAgents(teamAgents);
        options.putPlaybook(playbook);
      }
      return put({ ...current, proposal: { ...proposal, state: "applied", appliedBy: actor } });
    },
    discard: async (projectId, proposalId) => {
      const current = talk(projectId);
      if (!admin) return refused;
      if (current.proposal?.id !== proposalId || current.proposal.state !== "open") return { ok: false, message: refusalMessage("notOpen", ""), standing: current };
      return put({ ...current, proposal: { ...current.proposal, state: "discarded" } });
    },
    clear: async (projectId) => admin ? put({ projectId, messages: [], ...facts(projectId) }) : refused,
    versions: async (projectId) => {
      if (!admin) return refused;
      const list = versions.get(projectId) ?? [];
      return { ok: true, value: { target: { kind: "playbook", targetId: null }, activeVersionId: list[0]?.id ?? null, versions: list.map(({ playbook: _playbook, ...version }) => version), stateRevision: 1 } };
    },
    restore: async (projectId, versionId) => {
      const version = versions.get(projectId)?.find((value) => value.id === versionId);
      if (!admin) return refused;
      if (!version) return { ok: false, message: "The server no longer has it." };
      keep(version.playbook, `Restored: ${version.summary || "earlier workflow"}`, []);
      options.putPlaybook({ ...version.playbook, revision: playbookOf(projectId)?.revision ?? 0 });
      return { ok: true, value: null };
    },
  };
}
