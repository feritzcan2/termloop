import type { PlaybookDto, PlaybookJobDto, PlaybookMilestoneDto, PlaybookPullRequestNeed, PlaybookStepActionDto, PlaybookStepAnswer, TeamAgentDto, WorkflowProposalAttentionDto, WorkflowProposalContentDto, WorkflowProposalDto } from "@termloop/contract/current";
import { pathWords } from "./change-path.js";
import { recipientWords, toDeveloper } from "./developer-message.js";
import { serviceName } from "./flow-tools.js";
import { accessLabel, READING_TOOLS_ONLY, toolParts, toolsLabel } from "./outside-tools.js";
import { permissionLabel } from "./team-model.js";
import type { ProposedBuild } from "./request-flow.js";
import { cleanLine } from "./untrusted.js";
import { agentFacts, jobFacts, stepFacts, STEP_ENTRIES_DEFAULT, type Fact, type NamedAgents } from "./workflow-facts.js";
import { wayTexts, withWays } from "./step-learning.js";
import { actionName, stepActions, stepAgentAction, stepPullRequest } from "./workflow-actions.js";
import { stepName, yesTarget } from "./workflow-exits.js";

export type ChangeMark = "added" | "changed" | "removed";

export const MARK_WORDS: Record<ChangeMark, string> = { added: "Added", changed: "Changed", removed: "Removed" };

/** One thing a proposal changes, with everything it says about it. */
export type ProposalChange = Readonly<{
  key: string;
  mark: ChangeMark;
  what: "Step" | "Job" | "Agent" | "Workflow" | "Requests";
  title: string;
  /** `before` only where something else was there. */
  facts: readonly (Fact & Readonly<{ before?: string }>)[];
}>;

/** A proposal drawn on the workflow it would change. */
export type ProposedFlow = Readonly<{
  /** The workflow once it is applied. */
  playbook: PlaybookDto;
  /** Its steps, and the removed ones where they were. Every exit that would
      depend on the order names its step. */
  drawn: readonly PlaybookMilestoneDto[];
  marks: ReadonlyMap<string, ChangeMark>;
  /** `<step>:yes` and `<step>:no` for answers that lead somewhere new. */
  newExits: ReadonlySet<string>;
  /** What a step that stays does otherwise beside the way. */
  actions: readonly ChangedAction[];
  /** Steps that differ in nothing but that. */
  onlyActs: ReadonlySet<string>;
}>;

export type ChangedAction = Readonly<{
  stepId: string; answer: PlaybookStepAnswer; kind: PlaybookStepActionDto["kind"]; mark: ChangeMark;
  /** What it did, where the proposal has it no longer. */
  removed: PlaybookStepActionDto | null;
}>;

/** What the proposal is compared with. */
export type ProposalBase = Readonly<{ projectId: string; playbook: PlaybookDto | null; agents: readonly TeamAgentDto[]; jobs: readonly PlaybookJobDto[]; /** What it does to Build. */ build?: ProposedBuild | null; /** The branches the Project follows, in order. */ tracked?: readonly string[] }>;

function differing(before: readonly Fact[], after: readonly Fact[]): (Fact & { before?: string })[] {
  const old = new Map(before.map((fact) => [fact.label, fact]));
  const kept = new Set(after.map((fact) => fact.label));
  return [
    ...after.flatMap((fact) => {
      const known = old.get(fact.label);
      return known?.text === fact.text ? [] : [known ? { ...fact, before: known.text } : fact];
    }),
    ...before.filter((fact) => !kept.has(fact.label)).map((fact) => ({ ...fact, text: "", before: fact.text })),
  ];
}

export function proposedFlow(proposal: WorkflowProposalDto, base: ProposalBase): ProposedFlow | null {
  const { workflow } = proposal.content;
  if (!workflow) return null;
  const before = base.playbook?.milestones ?? [];
  const steps = workflow.steps.map(({ fixerJob, ways, ...step }): PlaybookMilestoneDto => ({
    ...step, ...trialsAfter(before.find((old) => old.id === step.id)?.trials, ways), routineId: before.find((old) => old.id === step.id)?.routineId ?? "", agentReport: step.agentReport ?? "off", ...(fixerJob ? { fixerJob } : {}),
  }));
  const playbook: PlaybookDto = {
    ...unsaid(base.playbook) ?? { projectId: base.projectId, revision: 0, savedPipelines: [], updatedAtEpochMs: 0 },
    activePipelineName: workflow.name, milestones: steps, ...(workflow.maxStepEntries === null ? {} : { maxStepEntries: workflow.maxStepEntries }), ...(workflow.changePath ? { changePath: workflow.changePath } : {}), ...(workflow.independentLines ? { independentLines: true } : {}),
  };

  const agents = agentsAfter(proposal, base.agents);
  const [aloneBefore, alone] = [base.playbook?.independentLines ?? false, workflow.independentLines ?? false];
  const drawn: PlaybookMilestoneDto[] = steps.map((step, index) => {
    const yes = yesTarget(steps, index, alone);
    return { ...step, onYes: yes.kind === "step" ? { kind: "goTo", milestoneId: steps[yes.index]!.id } : step.onYes ?? { kind: "done" } };
  });
  const marks = new Map<string, ChangeMark>();
  const newExits = new Set<string>();
  const actions: ChangedAction[] = [];
  const onlyActs = new Set<string>();
  before.forEach((old, index) => {
    if (steps.some((step) => step.id === old.id)) return;
    marks.set(old.id, "removed");
    const { onYes: _yes, onNo: _no, onYesActions: _yesActions, onNoActions: _noActions, fixerTeamAgentId: _fixer, ...bare } = old;
    drawn.splice(drawn.findIndex((step) => step.id === before[index - 1]?.id) + 1, 0, bare);
  });
  steps.forEach((step, index) => {
    const at = before.findIndex((old) => old.id === step.id);
    if (at < 0) { marks.set(step.id, "added"); newExits.add(`${step.id}:yes`).add(`${step.id}:no`); return; }
    if (stepChanges(before, at, steps, index, base, agents).length) {
      marks.set(step.id, "changed");
      const still = (list: readonly PlaybookMilestoneDto[]) => list.map(({ onYesActions: _yes, onNoActions: _no, ...rest }): PlaybookMilestoneDto => rest);
      if (before[at]!.title === step.title && !stepChanges(still(before), at, still(steps), index, base, agents).length) onlyActs.add(step.id);
    }
    if (leadsTo(before, at, aloneBefore) !== leadsTo(steps, index, alone)) newExits.add(`${step.id}:yes`);
    const old = before[at]!;
    const did = (value: PlaybookMilestoneDto) => JSON.stringify([value.onNo ?? null, value.fixerTeamAgentId ?? null]);
    if (did(old) !== did(step)) newExits.add(`${step.id}:no`);
    actions.push(...changedActions(old, step));
  });
  return { playbook, drawn, marks, newExits, actions, onlyActs };
}

function trialsAfter(...of: Parameters<typeof withWays>): Pick<PlaybookMilestoneDto, "trials"> {
  const trials = withWays(...of);
  return trials ? { trials } : {};
}

const ways = (step: PlaybookMilestoneDto): Fact[] => wayTexts(step).map((way) => ({ ...way, quoted: true }));

function changedActions(old: PlaybookMilestoneDto, step: PlaybookMilestoneDto): ChangedAction[] {
  const kinds = [...new Set([old, step].flatMap((value) => [...stepActions(value, "yes"), ...stepActions(value, "no")]).map((action) => action.kind))];
  return (["yes", "no"] as const).flatMap((answer) => kinds.flatMap((kind): ChangedAction[] => {
    const [was, is] = [old, step].map((value) => stepActions(value, answer).find((action) => action.kind === kind));
    if (JSON.stringify(was) === JSON.stringify(is)) return [];
    return [{ stepId: step.id, answer, kind, mark: !was ? "added" : is ? "changed" : "removed", removed: is ? null : was ?? null }];
  }));
}

/** The playbook without what a proposal says anew: absent there means not
    set. */
function unsaid(playbook: PlaybookDto | null): Omit<PlaybookDto, "changePath" | "maxStepEntries" | "independentLines"> | null {
  if (!playbook) return null;
  const { changePath: _path, maxStepEntries: _entries, independentLines: _lines, ...rest } = playbook;
  return rest;
}

/** Which step a yes leads to, by id, so a mere renumbering is no change. */
function leadsTo(steps: readonly PlaybookMilestoneDto[], index: number, independent: boolean): string {
  const target = yesTarget(steps, index, independent);
  return target.kind === "step" ? steps[target.index]!.id : target.kind;
}

function agentsAfter(proposal: WorkflowProposalDto, agents: readonly TeamAgentDto[]): NamedAgents {
  return [...proposal.content.teamAgents ?? [], ...agents];
}

function stepChanges(before: readonly PlaybookMilestoneDto[], at: number, steps: readonly PlaybookMilestoneDto[], index: number, { agents, tracked }: ProposalBase, agentsThen: ReturnType<typeof agentsAfter>) {
  // Compared without the places of steps that share a name, which also move
  // when a step before them is added.
  const numbered = (list: readonly PlaybookMilestoneDto[], place: number, names: typeof agentsThen) => stepFacts(list, place, names, false, tracked).map((fact) => fact.quoted ? fact : { ...fact, text: fact.text.replace(/ \(step \d+\)/, "") });
  const changed = [
    ...differing(numbered(before, at, agents), numbered(steps, index, agentsThen)),
    ...differing(ways(before[at]!), ways(steps[index]!)),
  ];
  // A step that goes on to whatever comes next did not change itself.
  return before[at]!.onYes || steps[index]!.onYes ? changed : changed.filter((fact) => fact.label !== "If yes");
}

/** Everything the proposal contains, in the order it is read. */
export function proposalChanges(proposal: WorkflowProposalDto, base: ProposalBase): ProposalChange[] {
  const { workflow, jobs = [], removedJobIds = [], teamAgents = [] } = proposal.content;
  const names = agentsAfter(proposal, base.agents);
  const flow = proposedFlow(proposal, base);
  const before = base.playbook?.milestones ?? [];
  const changes: ProposalChange[] = [];
  const put = (what: ProposalChange["what"], id: string, title: string, mark: ChangeMark, facts: ProposalChange["facts"]) => changes.push({ key: `${what}:${id}`, what, title, mark, facts });

  for (const step of flow?.drawn ?? []) {
    const mark = flow!.marks.get(step.id);
    if (!mark) continue;
    const steps = flow!.playbook.milestones;
    const [at, index] = [before.findIndex((old) => old.id === step.id), steps.findIndex((other) => other.id === step.id)];
    const facts = mark === "added" ? [{ label: "Comes", text: index ? `after ${stepName(steps[index - 1]!)}` : "first" }, ...stepFacts(steps, index, names, workflow?.independentLines, base.tracked)] : mark === "removed" ? [] : stepChanges(before, at, steps, index, base, names);
    // The title is no fact of its own.
    const renamed = mark === "changed" && before[at]!.title !== step.title;
    put("Step", step.id, stepName(step), mark, renamed ? [{ label: "Name", text: stepName(step), before: stepName(before[at]!) }, ...facts] : facts);
  }
  if (workflow && flow) {
    const facts: (Fact & { before?: string })[] = [];
    const [was, is] = [base.playbook?.maxStepEntries ?? STEP_ENTRIES_DEFAULT, workflow.maxStepEntries ?? STEP_ENTRIES_DEFAULT];
    if (was !== is) facts.push({ label: "A step is entered at most", text: times(is), before: times(was) });
    const [pathWas, pathIs] = [pathWords(base.playbook?.changePath), pathWords(workflow.changePath)];
    if (pathWas !== pathIs) facts.push({ label: "How changes reach the next branch", text: pathIs, ...(base.playbook ? { before: pathWas } : {}) });
    const [aloneWas, aloneIs] = [base.playbook?.independentLines ?? false, workflow.independentLines ?? false];
    if (aloneWas !== aloneIs) facts.push({ label: "Lines", text: linesWords(aloneIs), ...(base.playbook ? { before: linesWords(aloneWas) } : {}) });
    const common = (steps: readonly PlaybookMilestoneDto[], others: readonly PlaybookMilestoneDto[]) => steps.filter((step) => others.some((other) => other.id === step.id));
    const [order, now] = [common(before, flow.playbook.milestones), common(flow.playbook.milestones, before)];
    if (order.some((step, index) => step.id !== now[index]!.id)) facts.push({ label: "Order", text: now.map(stepName).join(", "), before: order.map(stepName).join(", ") });
    if (!base.playbook) put("Workflow", "workflow", cleanLine(workflow.name, 120), "added", facts);
    else if (facts.length) put("Workflow", "workflow", "The whole workflow", "changed", facts);
  }
  for (const agent of teamAgents) {
    const old = base.agents.find((value) => value.id === agent.id);
    const facts = old ? differing([{ label: "Name", text: cleanLine(old.name, 80) }, ...agentFacts(old)], [{ label: "Name", text: cleanLine(agent.name, 80) }, ...agentFacts(agent)]) : agentFacts(agent);
    put("Agent", agent.id, cleanLine(agent.name, 80), old ? "changed" : "added", facts);
  }
  for (const job of jobs) {
    const old = base.jobs.find((value) => value.id === job.id);
    const facts = old ? differing([{ label: "Name", text: cleanLine(old.name, 80) }, ...jobFacts(old, base.agents)], [{ label: "Name", text: cleanLine(job.name, 80) }, ...jobFacts(job, names)]) : jobFacts(job, names);
    put("Job", job.id, cleanLine(job.name, 80), old ? "changed" : "added", facts);
  }
  if (base.build) {
    const { mark, build, before } = base.build;
    const facts = (value: NonNullable<typeof before>) => [{ label: "Agent", text: value.teamAgentName }, { label: "Starts from", text: value.baseBranch }];
    put("Requests", "build", "Build after the approval", mark, mark === "removed" ? [] : differing(before ? facts(before) : [], facts(build)));
  }
  for (const id of removedJobIds) put("Job", id, cleanLine(base.jobs.find((job) => job.id === id)?.name ?? id, 80), "removed", []);
  return changes;
}

function linesWords(independent: boolean): string {
  return independent ? "Each starts by itself and waits for no other" : "One chain, each waits for the one before";
}

function times(count: number): string {
  return `${count} ${count === 1 ? "time" : "times"} by one change`;
}

const PULL_REQUEST_NEEDS: Record<PlaybookPullRequestNeed, string> = {
  runEnvironment: "a prepared environment",
  githubConnection: "a GitHub App or access token that may write",
};

/** What applying allows agents that is not allowed yet, one line for each
    service. */
export function appliedAccess({ outsideTools = [], outsideServices = [] }: WorkflowProposalContentDto): readonly string[] {
  const services = new Map<string, string[]>();
  for (const { service, tool } of outsideTools.map(toolParts)) services.set(service, [...services.get(service) ?? [], tool.replace(/[_-]+/g, " ")]);
  return [
    ...[...services].map(([service, tools]) => `${service ? `${serviceName(service)}: ` : ""}${tools.join(", ")}`),
    ...outsideServices.map((service) => `Everything in ${serviceName(service)}, once it is connected`),
  ];
}

export type ProposalAttention = WorkflowProposalAttentionDto & Readonly<{ /** Its agent works with the repository and GitHub. */ repository?: boolean; /** Whom it writes to and where, for a message to the developer. */ recipient?: string }>;

/** What the server points at, and every new or changed action that works on
    GitHub or writes to the developer, whether or not the server points at it. */
export function proposalAttention(proposal: WorkflowProposalDto, playbook: PlaybookDto | null): readonly ProposalAttention[] {
  const told: ProposalAttention[] = [...proposal.attention];
  for (const step of proposal.content.workflow?.steps ?? []) for (const answer of ["yes", "no"] as const) {
    const action = stepAgentAction(step, answer);
    if (!action?.repository && !(action && toDeveloper(action))) continue;
    const also = { ...action.repository ? { repository: true } : {}, ...toDeveloper(action) ? { recipient: recipientWords(action) } : {} };
    const at = told.findIndex((value) => value.kind === "outsideAction" && value.milestoneId === step.id && value.answer === answer);
    if (at >= 0) { told[at] = { ...told[at]!, ...also }; continue; }
    const before = playbook?.milestones.find((value) => value.id === step.id);
    if (before && JSON.stringify(stepAgentAction(before, answer)) === JSON.stringify(action)) continue;
    const agent = proposal.content.teamAgents?.find((value) => value.id === action.teamAgentId)?.name;
    told.push({ kind: "outsideAction", milestoneId: step.id, milestoneTitle: step.title, answer, actionName: actionName(action), ...(agent ? { teamAgentName: agent } : {}), ...also });
  }
  return told;
}

/** What a proposal adds that wants a prepared environment: "write" where nothing
    starts without it, "run" where agents would only read. Null when it adds
    neither, so what stood there before is not warned about again. */
export function environmentUse(content: WorkflowProposalContentDto, playbook: PlaybookDto | null, agents: readonly Pick<TeamAgentDto, "id" | "permission">[], build: ProposedBuild | null): "write" | "run" | null {
  const permission = (id: string | null | undefined) => (content.teamAgents?.find((agent) => agent.id === id) ?? agents.find((agent) => agent.id === id))?.permission;
  const steps = (content.workflow?.steps ?? []).map((step) => ({ step, before: playbook?.milestones.find((value) => value.id === step.id) }));
  const writes = steps.some(({ step, before }) => step.fixerTeamAgentId && step.fixerTeamAgentId !== before?.fixerTeamAgentId
    || (["yes", "no"] as const).some((answer) => stepPullRequest(step, answer) && !(before && stepPullRequest(before, answer))));
  if (writes || build && build.mark !== "removed") return "write";
  return steps.some(({ step, before }) => step.teamAgentId !== before?.teamAgentId && permission(step.teamAgentId) === "run") ? "run" : null;
}

/** What must not be overlooked before applying, one line each. */
export function attentionLabel(attention: ProposalAttention): string {
  if (attention.kind === "publicComment") {
    return `Comments in public on the pull request when "${cleanLine(attention.milestoneTitle, 120) || "a step"}" is answered ${attention.answer ?? "yes or no"}.`;
  }
  if (attention.kind === "outsideAction") {
    if (attention.recipient) return `Writes to ${attention.recipient}, when "${cleanLine(attention.milestoneTitle, 120) || "a step"}" is answered ${attention.answer ?? "yes or no"}.`;
    const access = accessLabel(attention);
    return `Acts outside TermLoop when "${cleanLine(attention.milestoneTitle, 120) || "a step"}" is answered ${attention.answer ?? "yes or no"}: ${cleanLine(attention.teamAgentName, 80) || "Claude"} does "${cleanLine(attention.actionName, 80)}"${access ? ` with ${access}` : ""}.${attention.repository ? " Everyone who can see the repository sees what it does." : ""}`;
  }
  const name = cleanLine(attention.teamAgentName, 80) || "An agent";
  if (attention.kind === "opensPullRequest") {
    const needs = (attention.needs ?? []).map((need) => PULL_REQUEST_NEEDS[need]);
    return `Opens pull requests by itself when "${cleanLine(attention.milestoneTitle, 120) || "a step"}" is answered ${attention.answer ?? "yes or no"}: ${name} does "${cleanLine(attention.actionName, 80)}", and the change ${attention.waits ? "waits until that pull request is merged" : "goes on without it"}. Everyone who can see the repository can see them. TermLoop never merges them.${needs.length ? ` It cannot work yet: this Project needs ${needs.join(" and ")}.` : ""}`;
  }
  if (attention.kind === "outsideTools") return `${name} may read outside TermLoop when it answers a step${attention.tools?.length ? `, with ${toolsLabel(attention.tools)}` : ""}. ${READING_TOOLS_ONLY}`;
  const may = attention.to === "write" ? "write code and have it pushed to pull requests" : "run commands on a pull request's code";
  return attention.from ? `${name} may now ${may}. Before: ${permissionLabel(attention.from)}.` : `New agent ${name} may ${may}.`;
}
