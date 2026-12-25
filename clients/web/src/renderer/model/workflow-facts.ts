import type { PlaybookJobDto, PlaybookJobKind, PlaybookMilestoneDto, TeamAgentDto } from "@termloop/contract/current";
import { checkLabel, deterministicCheckLabel } from "./change-model.js";
import { accessLabel, toolsLabel } from "./outside-tools.js";
import { engineLabel, permissionLabel } from "./team-model.js";
import { recipientWords, toDeveloper } from "./developer-message.js";
import { continuedStep } from "./continued-step.js";
import { cleanLine, cleanText } from "./untrusted.js";
import { actionName, stepAgentAction, stepComment, stepPullRequest } from "./workflow-actions.js";
import { noTarget, stepLabel, targetLabel, yesTarget } from "./workflow-exits.js";

/** What a step, a Job or an agent does, as one list of facts. The read-only
    detail shows it, and a proposal is told as the facts that differ. */
export type Fact = Readonly<{
  label: string;
  text: string;
  /** Somebody's own words, shown as a block. */
  quoted?: boolean;
}>;

export const DEFAULT_AGENT = "Project default agent";
/** The server's own limit when a workflow names none. */
export const STEP_ENTRIES_DEFAULT = 3;
const RETRY_DEFAULT_SECONDS = 600;
export const TEXT_MAX = 9_300;

export type NamedAgents = readonly (Pick<TeamAgentDto, "id" | "name" | "outsideTools" | "outsideServices"> & Partial<Pick<TeamAgentDto, "provider" | "permission">>)[];

export function agentName(id: string, agents: NamedAgents): string {
  return cleanLine(agents.find((agent) => agent.id === id)?.name ?? id, 80) || "Unnamed agent";
}

/** A fact TermLoop reads itself is answered without an agent. */
export function agentDecides(step: Pick<PlaybookMilestoneDto, "deterministicCheck">): boolean {
  return step.deterministicCheck === null;
}

function optional(shown: unknown, fact: Fact): Fact[] {
  return shown ? [fact] : [];
}

export function stepFacts(steps: readonly PlaybookMilestoneDto[], index: number, agents: NamedAgents, independent = false, tracked: readonly string[] = []): Fact[] {
  const step = steps[index]!;
  const decides = agentDecides(step);
  const fixer = decides && step.fixerTeamAgentId ? agentName(step.fixerTeamAgentId, agents) : null;
  const [yes, no] = [stepComment(step, "yes"), stepComment(step, "no")];
  const { rewind } = step;
  const back = steps.findIndex((other) => other.id === rewind?.toMilestoneId);
  return [
    ...decides ? [] : [{ label: "Reads", text: checkLabel(step) ?? "" }],
    { label: decides ? "Question" : "If it cannot be read, asks", text: cleanText(step.completeWhen, TEXT_MAX), quoted: true },
    ...optional(step.gate === "human", { label: "Needs", text: `the approval of ${cleanLine(step.approver, 80) || "a person"}` }),
    { label: "Answered by", text: decides ? step.teamAgentId ? agentName(step.teamAgentId, agents) : DEFAULT_AGENT : "TermLoop, no agent" },
    ...optional(yes !== null, { label: "Comments on yes", text: cleanText(yes, 2_100), quoted: true }),
    { label: "If yes", text: leadsTo(steps, yesTarget(steps, index, independent)) },
    ...optional(fixer, { label: "Does on no", text: `${fixer}: ${cleanLine(step.fixerJob?.name, 80) || "Fix the problem"}, then it is asked again` }),
    ...optional(fixer, step.fixerJob ? { label: "Told to", text: cleanText(step.fixerJob.instructions, TEXT_MAX), quoted: true }
      : { label: "Told to", text: "Resolve what the answering agent reported, and nothing else" }),
    ...optional(no !== null, { label: fixer ? "Comments if not fixed" : "Comments on no", text: cleanText(no, 2_100), quoted: true }),
    { label: fixer ? "If not fixed" : "If no", text: leadsTo(steps, noTarget(steps, index)) },
    ...(["yes", "no"] as const).flatMap((answer) => actionFacts(steps, step, answer, agents, tracked)),
    ...pullRequestFacts(step, "yes", agents), ...pullRequestFacts(step, "no", agents),
    ...optional(step.keepWatching, { label: "Keeps watching", text: "Comes back here if CI fails, a conflict appears or a reviewer objects before the merge" }),
    ...optional(rewind, { label: "May send back", text: `to ${back >= 0 ? stepLabel(steps, back) : "a step that was removed"}, when: ${cleanLine(rewind?.when, 600)}` }),
    ...optional(step.retryDelaySeconds !== RETRY_DEFAULT_SECONDS, { label: "Asks again after", text: duration(step.retryDelaySeconds) }),
    ...optional(step.whileWaiting.mode !== "off", { label: "While waiting", text: cleanText(step.whileWaiting.instructions, TEXT_MAX), quoted: true }),
    ...optional(step.evaluatorModels, { label: "Models", text: "its own choice for this step" }),
  ];
}

/** The pull request an agent opens after one answer. */
function pullRequestFacts(step: PlaybookMilestoneDto, answer: "yes" | "no", agents: NamedAgents): Fact[] {
  const action = stepPullRequest(step, answer);
  if (!action) return [];
  return [
    { label: `Opens a pull request on ${answer}`, text: `${agentName(action.teamAgentId ?? "", agents)}: ${actionName(action)}` },
    { label: "Meanwhile", text: action.waits ? "The change waits until it is merged" : "The change goes on without it" },
    told(`Told to for it on ${answer}`, action.instructions),
  ];
}

/** What an agent does outside TermLoop after one answer. */
function actionFacts(steps: readonly PlaybookMilestoneDto[], step: PlaybookMilestoneDto, answer: "yes" | "no", agents: NamedAgents, tracked: readonly string[]): Fact[] {
  const action = stepAgentAction(step, answer);
  if (!action) return [];
  const continues = continuedStep(action, steps, tracked);
  return [
    ...optional(toDeveloper(action), { label: `Writes on ${answer} to`, text: capitalized(recipientWords(action)) }),
    { label: `Acts outside TermLoop on ${answer}`, text: `${action.teamAgentId ? agentName(action.teamAgentId, agents) : "Claude"}: ${actionName(action)}` },
    ...optional(continues, { label: `Its agent on ${answer}`, text: continues?.text ?? "" }),
    { label: `May use on ${answer}`, text: accessLabel(action) },
    told(`Told to on ${answer}`, action.instructions),
  ];
}

/** A device that only views is not sent what an agent is told to do. */
function told(label: string, instructions: string | undefined): Fact {
  return instructions === undefined ? { label, text: "Only an admin can read this" } : { label, text: cleanText(instructions, TEXT_MAX), quoted: true };
}

function leadsTo(...where: Parameters<typeof targetLabel>): string {
  return capitalized(targetLabel(...where));
}

/** For words that also stand inside a sentence. */
export function capitalized(text: string): string {
  return text.charAt(0).toUpperCase() + text.slice(1);
}

/** "10 minutes", or "10 min" where there is little room. */
export function duration(seconds: number, short = false): string {
  const [value, unit] = seconds % 3_600 === 0 ? [seconds / 3_600, "hour"] : seconds % 60 === 0 ? [seconds / 60, "minute"] : [seconds, "second"];
  return short ? `${value} ${unit === "hour" ? "h" : unit.slice(0, 3)}` : `${value} ${unit}${value === 1 ? "" : "s"}`;
}

const JOB_KINDS: Record<PlaybookJobKind, string> = { ask: "Ask", do: "Do", wait: "Wait", tell: "Tell", act: "Act outside TermLoop", pullRequest: "Open a pull request" };

/** What a Job says, in its own words. */
function jobText(job: PlaybookJobDto): string {
  if (job.kind === "wait" && job.deterministicCheck) return `${deterministicCheckLabel(job.deterministicCheck)}.`;
  if ((job.kind === "act" || job.kind === "pullRequest") && job.instructions === undefined) return "Only an admin can read this";
  return cleanText(job.question ?? job.instructions ?? job.text, TEXT_MAX);
}

export function jobFacts(job: PlaybookJobDto, agents: NamedAgents): Fact[] {
  return [
    { label: "Kind", text: JOB_KINDS[job.kind] },
    { label: job.kind === "ask" ? "Question" : job.kind === "wait" ? "Reads" : job.kind === "tell" ? "Comment" : "Told to", text: jobText(job), quoted: true },
    ...optional(job.kind === "act", { label: "May use", text: toolsLabel(job.tools ?? []) }),
    ...optional(job.teamAgentId, { label: "Agent", text: agentName(job.teamAgentId ?? "", agents) }),
  ];
}

export function agentFacts(agent: Pick<TeamAgentDto, "description" | "provider" | "model" | "reasoning" | "permission" | "instructions" | "outsideTools" | "outsideServices">): Fact[] {
  const access = accessLabel({ tools: agent.outsideTools, outsideServices: agent.outsideServices });
  return [
    { label: "Permission", text: permissionLabel(agent.permission) },
    ...optional(access, { label: "Reads outside TermLoop with", text: access }),
    { label: "Engine", text: engineLabel(agent) },
    { label: "Description", text: cleanLine(agent.description, 240) },
    { label: "Instructions", text: cleanText(agent.instructions, TEXT_MAX), quoted: true },
  ];
}
