import type { PlaybookJobDto, PlaybookJobKind, PlaybookMilestoneDto, TeamAgentDto } from "@termloop/contract/current";
import { checkLabel, deterministicCheckLabel } from "./change-model.js";
import { engineLabel, permissionLabel } from "./team-model.js";
import { cleanLine, cleanText } from "./untrusted.js";
import { stepComment } from "./workflow-actions.js";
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
const TEXT_MAX = 9_300;

export type NamedAgents = readonly Pick<TeamAgentDto, "id" | "name">[];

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

export function stepFacts(steps: readonly PlaybookMilestoneDto[], index: number, agents: NamedAgents): Fact[] {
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
    { label: "If yes", text: leadsTo(steps, yesTarget(steps, index)) },
    ...optional(fixer, { label: "Does on no", text: `${fixer}: ${cleanLine(step.fixerJob?.name, 80) || "Fix the problem"}, then it is asked again` }),
    ...optional(fixer && step.fixerJob, { label: "Told to", text: cleanText(step.fixerJob?.instructions, TEXT_MAX), quoted: true }),
    ...optional(no !== null, { label: fixer ? "Comments if not fixed" : "Comments on no", text: cleanText(no, 2_100), quoted: true }),
    { label: fixer ? "If not fixed" : "If no", text: leadsTo(steps, noTarget(steps, index)) },
    ...optional(step.keepWatching, { label: "Keeps watching", text: "Comes back here if CI fails, a conflict appears or a reviewer objects before the merge" }),
    ...optional(rewind, { label: "May send back", text: `to ${back >= 0 ? stepLabel(steps, back) : "a step that was removed"}, when: ${cleanLine(rewind?.when, 600)}` }),
    ...optional(step.retryDelaySeconds !== RETRY_DEFAULT_SECONDS, { label: "Asks again after", text: duration(step.retryDelaySeconds) }),
    ...optional(step.whileWaiting.mode !== "off", { label: "While waiting", text: cleanText(step.whileWaiting.instructions, TEXT_MAX), quoted: true }),
    ...optional(step.evaluatorModels, { label: "Models", text: "its own choice for this step" }),
  ];
}

function leadsTo(...where: Parameters<typeof targetLabel>): string {
  return capitalized(targetLabel(...where));
}

/** For words that also stand inside a sentence. */
export function capitalized(text: string): string {
  return text.charAt(0).toUpperCase() + text.slice(1);
}

function duration(seconds: number): string {
  const [value, unit] = seconds % 3_600 === 0 ? [seconds / 3_600, "hour"] : seconds % 60 === 0 ? [seconds / 60, "minute"] : [seconds, "second"];
  return `${value} ${unit}${value === 1 ? "" : "s"}`;
}

export const JOB_KINDS: Record<PlaybookJobKind, Readonly<{ word: string; hint: string }>> = {
  ask: { word: "Ask", hint: "An agent answers a question. It changes nothing." },
  do: { word: "Do", hint: "An agent changes the pull request after a no." },
  wait: { word: "Wait", hint: "TermLoop reads the answer itself, no agent." },
  tell: { word: "Tell", hint: "TermLoop comments on the pull request." },
};

/** What a Job says, in its own words. */
export function jobText(job: PlaybookJobDto): string {
  if (job.kind === "wait" && job.deterministicCheck) return `${deterministicCheckLabel(job.deterministicCheck)}.`;
  return cleanText(job.question ?? job.instructions ?? job.text, TEXT_MAX);
}

export function jobFacts(job: PlaybookJobDto, agents: NamedAgents): Fact[] {
  return [
    { label: "Kind", text: JOB_KINDS[job.kind].word },
    { label: job.kind === "ask" ? "Question" : job.kind === "wait" ? "Reads" : job.kind === "tell" ? "Comment" : "Told to", text: jobText(job), quoted: true },
    ...optional(job.teamAgentId, { label: "Agent", text: agentName(job.teamAgentId ?? "", agents) }),
  ];
}

export function agentFacts(agent: Pick<TeamAgentDto, "description" | "provider" | "model" | "reasoning" | "permission" | "instructions">): Fact[] {
  return [
    { label: "Permission", text: permissionLabel(agent.permission) },
    { label: "Engine", text: engineLabel(agent) },
    { label: "Description", text: cleanLine(agent.description, 240) },
    { label: "Instructions", text: cleanText(agent.instructions, TEXT_MAX), quoted: true },
  ];
}
