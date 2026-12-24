import type { PlaybookJobDto, PlaybookMilestoneDto, PlaybookStepAnswer } from "@termloop/contract/current";
import { awaitedBranch, checkLabel, deterministicCheckLabel } from "./change-model.js";
import { laterBranch, type ChangePath } from "./change-path.js";
import { recipientWords, toDeveloper } from "./developer-message.js";
import { cleanLine, cleanText } from "./untrusted.js";
import { actionName, stepAgentAction, stepComment, stepPullRequest } from "./workflow-actions.js";
import { noTarget, stepName, targetLabel, yesTarget } from "./workflow-exits.js";
import { startsLine } from "./workflow-lines.js";
import { accessLabel } from "./outside-tools.js";
import { agentDecides, agentName, capitalized, duration, type NamedAgents } from "./workflow-facts.js";

type Steps = readonly PlaybookMilestoneDto[];

const DEFAULT_AGENT = "The default agent";

export function fixerOf(step: PlaybookMilestoneDto, agents: NamedAgents): string | null {
  return agentDecides(step) && step.fixerTeamAgentId ? agentName(step.fixerTeamAgentId, agents) : null;
}

/** Whether a yes simply goes on along the line. */
export function yesGoesOn(steps: Steps, index: number, independent = false): boolean {
  const target = yesTarget(steps, index, independent);
  return target.kind === "done" ? index === steps.length - 1 : target.kind === "lineDone" ? !steps[index + 1] || startsLine(steps[index + 1]!) : target.kind === "step" && target.index === index + 1;
}

/** Who answers a step and where both answers lead, for a screen reader. */
export function saidOf(steps: Steps, index: number, agents: NamedAgents, independent = false): string {
  const step = steps[index]!;
  const fixer = fixerOf(step, agents);
  const comment = (answer: "yes" | "no") => stepComment(step, answer) === null ? "" : "posts a comment on the pull request, then ";
  return `${answeredBy(step, agents)} If yes: ${comment("yes")}${targetLabel(steps, yesTarget(steps, index, independent))}.${outside(step, "yes", agents)} If no: ${fixer ? `${fixer} pushes a commit and the question is asked again. If it is still no: ` : ""}${comment("no")}${targetLabel(steps, noTarget(steps, index))}.${outside(step, "no", agents)}`;
}

/** What an agent does beside the way after one answer, as a sentence. */
function outside(step: PlaybookMilestoneDto, answer: PlaybookStepAnswer, agents: NamedAgents): string {
  const action = stepAgentAction(step, answer);
  const opened = stepPullRequest(step, answer);
  const opens = opened ? ` After a ${answer}, ${agentName(opened.teamAgentId ?? "", agents)} does "${actionName(opened)}" and TermLoop opens a pull request with it; ${!opened.waits ? "the change does not wait for it" : answer === "no" ? "the change waits until it is merged, then the question is asked again" : "the change waits until it is merged"}.` : "";
  if (action && toDeveloper(action)) return `${opens} After a ${answer}, "${actionName(action)}" goes to ${recipientWords(action)}; the change does not wait for it.`;
  return opens + (action ? ` After a ${answer}, ${action.teamAgentId ? agentName(action.teamAgentId, agents) : "Claude"} does "${actionName(action)}" ${action.repository ? "with the repository and GitHub" : "outside TermLoop"}; the change does not wait for it.` : "");
}

/** What its agent reads beside the repository and the pull request. */
function readsOutside(step: PlaybookMilestoneDto, agents: NamedAgents): string {
  const agent = agents.find((value) => value.id === step.teamAgentId);
  const access = accessLabel({ tools: agent?.outsideTools, outsideServices: agent?.outsideServices });
  return access ? ` It also reads outside TermLoop, with ${access}.` : "";
}

function answeredBy(step: PlaybookMilestoneDto, agents: NamedAgents): string {
  const check = checkLabel(step);
  if (check) return `${check}: TermLoop reads it, no agent.`;
  const agent = step.teamAgentId ? agentName(step.teamAgentId, agents) : DEFAULT_AGENT.toLowerCase();
  return `${step.gate === "human" ? `Needs the approval of ${cleanLine(step.approver, 80) || "a person"}. ` : ""}Answered by ${agent}.${readsOutside(step, agents)}`;
}

/** What a step does, as somebody would tell it: who finds the answer, and
    what follows each. */
export type StepStory = Readonly<{ who: string; yes: string; no: string; /** What follows where it cannot be told. */ unclear: string | null }>;

/** Who answers a step and how often, in a few words. */
export function stepByline(step: PlaybookMilestoneDto, agents: NamedAgents, path: ChangePath): string {
  const every = duration(step.retryDelaySeconds);
  if (laterBranch(step, path) !== null || !agentDecides(step)) return `TermLoop looks every ${every}`;
  if (step.gate === "human") return `${cleanLine(step.approver, 80) || "A person"} approves`;
  return `${step.teamAgentId ? agentName(step.teamAgentId, agents) : DEFAULT_AGENT}, looks again after ${every}`;
}

/** `attempts` is how often its fixer may try, where that is known. */
export function stepStory(steps: Steps, index: number, agents: NamedAgents, attempts: number | null, path: ChangePath, independent = false): StepStory {
  const step = steps[index]!;
  const every = duration(step.retryDelaySeconds);
  const branch = awaitedBranch(step);
  const agent = step.teamAgentId ? agentName(step.teamAgentId, agents) : DEFAULT_AGENT;
  const later = laterBranch(step, path);
  const who = later !== null ? `TermLoop looks every ${every} whether the change has reached ${later}. It gets there in its own pull request to ${later}, which has to be the same change as on ${path.tracked[0]}. TermLoop decides that when the code is identical or all of it was cherry-picked; otherwise an agent compares the two. This check is built in.`
    : branch !== null ? `TermLoop looks every ${every} whether the change has reached ${branch}. No agent runs.`
    : !agentDecides(step) ? `TermLoop reads this itself every ${every}: ${checkLabel(step)}. No agent runs.`
    : step.gate === "human" ? `${cleanLine(step.approver, 80) || "A person"} has to approve. ${agent} reads whether that happened.`
    : `${agent} answers.${readsOutside(step, agents)} While it cannot tell yet, it looks again after ${every}.`;

  const yes = yesTarget(steps, index, independent);
  const says = (answer: "yes" | "no") => stepComment(step, answer) === null ? "" : "a comment is posted on the pull request, then ";
  const onYes = `${says("yes")}${yes.kind === "done" ? "the change is done" : yes.kind === "lineDone" ? "this line is finished" : `it ${yesGoesOn(steps, index, independent) ? "goes on" : "goes"} to ${targetLabel(steps, yes)}`}.${outside(step, "yes", agents)}`;

  const target = noTarget(steps, index);
  const ends = `${says("no")}${target.kind === "stopped" ? "it stops and waits for you" : target.kind === "stay" ? `it waits and is asked again${branch === null ? ` after ${every}` : ""}` : `it goes to ${targetLabel(steps, target)}`}`;
  const told = (no: string, unclear: string | null = null): StepStory => ({ who: ended(who), yes: ended(capitalized(onYes)), no: ended(capitalized(no)), unclear });
  if (later !== null) return told(`${target.kind === "stay" ? `${says("no")}it waits for you` : ends}.${outside(step, "no", agents)}`, "It waits for you.");
  const fixer = fixerOf(step, agents);
  const job = cleanLine(step.fixerJob?.name, 80);
  const onNo = !fixer ? `${ends}.`
    : attempts === 0 ? `${ends}. ${fixer} would fix it, but fixing is turned off in the Project's settings.`
    : `${fixer} ${job ? `does "${job}"` : "fixes the problem"} and pushes a commit, then the question is asked again. ${attempts === null ? "If that does not help," : `If it is still no after ${attempts} ${attempts === 1 ? "try" : "tries"},`} ${ends}.`;
  return told(`${onNo}${outside(step, "no", agents)}`);
}

/** A name may end a sentence with a sign of its own. */
function ended(text: string): string {
  return text.replace(/([?!])\.(?= |$)/g, "$1");
}

export type AddOffer = Readonly<{ id: string; name: string; hint: string; request: string }>;

/** The start of a request to put something behind a step. */
export function addRequest(step: PlaybookMilestoneDto): string {
  return `After "${stepName(step)}", `;
}

/** The start of a request about what a no should lead to. */
export function noRequest(step: PlaybookMilestoneDto): string {
  return `When "${stepName(step)}" says no, `;
}

/** The Jobs that make sense behind a step: no question that is already asked,
    nothing about a branch the change has reached, and nothing about an open
    pull request once it is merged. */
export function jobsAfter(jobs: readonly PlaybookJobDto[], steps: Steps, index: number): AddOffer[] {
  const step = steps[index]!;
  const name = stepName(step);
  const taken = new Set(steps.flatMap((other) => [other.checkId, other.fixerJob?.jobId]));
  const reached = new Set(steps.slice(0, index + 1).flatMap((other) => awaitedBranch(other) ?? []));
  const open = !reached.size;
  return jobs.flatMap((job): AddOffer[] => {
    const title = cleanLine(job.name, 120) || "Untitled Job";
    const offer = (hint: string, request: string) => [{ id: job.id, name: title, hint, request }];
    if (taken.has(job.id)) return [];
    switch (job.kind) {
      case "ask": return offer(cleanLine(cleanText(job.question, 400).replace(/\s+/g, " "), 160), `${addRequest(step)}ask "${title}".`);
      case "wait": {
        const check = job.deterministicCheck;
        const branch = check ? awaitedBranch({ deterministicCheck: check }) : null;
        if (branch === null ? !open : reached.has(branch)) return [];
        return offer(`${check ? deterministicCheckLabel(check) : "Waits"}. No agent.`, `${addRequest(step)}wait for "${title}".`);
      }
      case "do": return open && agentDecides(step) && !step.fixerTeamAgentId ? offer("An agent does it on a no, then it is asked again.", `When "${name}" says no, have an agent do "${title}" and ask again.`) : [];
      case "tell": return stepComment(step, "yes") === null ? offer("Posts a comment on the pull request.", `When "${name}" says yes, post "${title}" on the pull request.`) : [];
      case "act": return stepAgentAction(step, "yes") === null ? offer("An agent does it outside TermLoop, on a yes.", `When "${name}" says yes, have an agent do "${title}".`) : [];
      case "pullRequest": return stepPullRequest(step, "no") === null ? offer("An agent writes code and TermLoop opens a pull request, on a no.", `When "${name}" says no, have an agent do "${title}" in a pull request of its own.`) : [];
      default: return [];
    }
  });
}
