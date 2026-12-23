import type { PlaybookJobDto, PlaybookMilestoneDto, PlaybookStepActionDto, PlaybookStepAnswer } from "@termloop/contract/current";
import { awaitedBranch, checkLabel, deterministicCheckLabel } from "./change-model.js";
import { laterBranch, type ChangePath } from "./change-path.js";
import type { FlowRelease } from "./flow-changes.js";
import type { FlowLane, FlowStop } from "./flow-path.js";
import { toolParts } from "./outside-tools.js";
import { cleanLine, cleanText } from "./untrusted.js";
import { actionName, stepActions, stepAgentAction, stepComment, stepPullRequest } from "./workflow-actions.js";
import { noTarget, stepName, targetLabel, yesTarget } from "./workflow-exits.js";
import { toolsLabel } from "./outside-tools.js";
import { agentDecides, agentName, duration, type NamedAgents } from "./workflow-facts.js";
import type { ChangeMark, ProposedFlow } from "./workflow-proposal.js";

type Steps = readonly PlaybookMilestoneDto[];

const DEFAULT_AGENT = "The default agent";

function fixerOf(step: PlaybookMilestoneDto, agents: NamedAgents): string | null {
  return agentDecides(step) && step.fixerTeamAgentId ? agentName(step.fixerTeamAgentId, agents) : null;
}

/** Whose answer a card waits for. */
export function answererName(step: PlaybookMilestoneDto, agents: NamedAgents): string {
  if (!agentDecides(step)) return "TermLoop, no agent";
  if (step.gate === "human") return cleanLine(step.approver, 80) || "A person";
  return step.teamAgentId ? agentName(step.teamAgentId, agents) : "Default agent";
}

/** Whether a yes simply goes on along the line. */
export function yesGoesOn(steps: Steps, index: number): boolean {
  const target = yesTarget(steps, index);
  return target.kind === "done" ? index === steps.length - 1 : target.kind === "step" && target.index === index + 1;
}

/** Where a yes leads that does not simply go on. */
export function jumpWords(steps: Steps, index: number): string | null {
  return yesGoesOn(steps, index) ? null : `Goes to ${targetLabel(steps, yesTarget(steps, index))}`;
}

/** What a step does beside the way after one answer, as a thing of its own. */
export type SideAction = Readonly<{
  kind: PlaybookStepActionDto["kind"];
  answer: PlaybookStepAnswer;
  title: string;
  /** Who does it, and where. */
  detail: string;
  /** The change goes no further before it is over. */
  waits: boolean;
  mark: ChangeMark | null;
}>;

/** Where an agent acts, by the services of its tools. */
function places(action: PlaybookStepActionDto): string {
  const services = [...new Set((action.tools ?? []).map((tool) => toolParts(tool).service).filter(Boolean))];
  return services.length ? `in ${services.length > 2 ? `${services[0]} and ${services.length - 1} more` : services.join(" and ")}` : "outside TermLoop";
}

export function sideActions(step: PlaybookMilestoneDto, answer: PlaybookStepAnswer, agents: NamedAgents, changed: ProposedFlow["actions"] | null): SideAction[] {
  const side = (action: PlaybookStepActionDto, mark: ChangeMark | null): SideAction => action.kind === "comment"
    ? { kind: action.kind, answer, mark, waits: false, title: "Post a comment", detail: "TermLoop, on the pull request" }
    : action.kind === "pullRequest" ? { kind: action.kind, answer, mark, waits: action.waits === true, title: actionName(action), detail: `${agentName(action.teamAgentId ?? "", agents)}, ${action.waits ? "the change waits" : "the change goes on"}` }
    : { kind: action.kind, answer, mark, waits: false, title: actionName(action), detail: `${action.teamAgentId ? agentName(action.teamAgentId, agents) : "Agent"}, ${places(action)}` };
  const known = changed?.filter((value) => value.stepId === step.id && value.answer === answer) ?? [];
  return [
    ...stepActions(step, answer).map((action) => side(action, known.find((value) => value.kind === action.kind)?.mark ?? null)),
    ...known.flatMap((value) => value.removed ? [side(value.removed, "removed")] : []),
  ];
}

export type NoWords = Readonly<{ /** Null where the label says itself when it holds. */ word: "no" | null; label: string; /** The question is asked again after it. */ back: boolean }>;

/** What follows a no, in a few words; null where a merge is only waited
    for. The step's panel says the rest. */
export function noWords(steps: Steps, index: number, agents: NamedAgents, stop: Pick<FlowStop, "kind" | "via">): NoWords | null {
  const step = steps[index]!;
  const target = noTarget(steps, index);
  const fixer = stop.kind === "card" ? fixerOf(step, agents) : null;
  if (fixer) return { word: "no", label: `${fixer} tries`, back: true };
  // Here no question was asked that a bare "no" could answer. Work a later
  // pull request misses is for a person.
  if (stop.via !== null) return { word: null, label: `If it differs: ${target.kind === "stopped" ? "stops for you" : target.kind === "stay" ? "waits for you" : `goes to ${targetLabel(steps, target)}`}`, back: false };
  if (target.kind === "stopped") return { word: "no", label: "Stops for you", back: false };
  if (target.kind !== "stay") return { word: "no", label: `Goes to ${targetLabel(steps, target)}`, back: false };
  if (stop.kind === "merge") return stepActions(step, "no").length ? { word: "no", label: "Waits, asked again", back: false } : null;
  return { word: "no", label: "Waits, asked again", back: true };
}

/** The later pull request of a change, which has to be the same change. A
    part of the merge it stands before, never a step of its own. */
export function checkWords(branch: string): Readonly<{ title: string; detail: string }> {
  return { title: `Pull request to ${branch}`, detail: "Must match the first" };
}

/** How many changes stand at a step. */
export function countWords(here: number, needs: number, word: "here" | "waiting"): Readonly<{ here: string; needs: string | null }> {
  return { here: `${here} ${word}`, needs: needs ? `${needs} ${needs === 1 ? "needs" : "need"} you` : null };
}

/** What a release pull request carries, in one line. */
export function releaseWords(release: FlowRelease): Readonly<{ title: string; detail: string }> {
  const count = release.carries.length + release.unlisted;
  const ready = release.carries.filter((change) => change.ready).length;
  return {
    title: `Release PR #${release.number}${release.draft ? ", draft" : ""}`,
    detail: `${release.complete ? "" : "At least "}${count} ${count === 1 ? "change" : "changes"}, ${ready} ready`,
  };
}

/** Who answers a step and where both answers lead, for a screen reader. */
export function saidOf(steps: Steps, index: number, agents: NamedAgents): string {
  const step = steps[index]!;
  const fixer = fixerOf(step, agents);
  const comment = (answer: "yes" | "no") => stepComment(step, answer) === null ? "" : "posts a comment on the pull request, then ";
  return `${answeredBy(step, agents)} If yes: ${comment("yes")}${targetLabel(steps, yesTarget(steps, index))}.${outside(step, "yes", agents)} If no: ${fixer ? `${fixer} pushes a commit and the question is asked again. If it is still no: ` : ""}${comment("no")}${targetLabel(steps, noTarget(steps, index))}.${outside(step, "no", agents)}`;
}

/** What an agent does beside the way after one answer, as a sentence. */
function outside(step: PlaybookMilestoneDto, answer: PlaybookStepAnswer, agents: NamedAgents): string {
  const action = stepAgentAction(step, answer);
  const opened = stepPullRequest(step, answer);
  const opens = opened ? ` After a ${answer}, ${agentName(opened.teamAgentId ?? "", agents)} does "${actionName(opened)}" and TermLoop opens a pull request with it; ${!opened.waits ? "the change does not wait for it" : answer === "no" ? "the change waits until it is merged, then the question is asked again" : "the change waits until it is merged"}.` : "";
  return opens + (action ? ` After a ${answer}, ${action.teamAgentId ? agentName(action.teamAgentId, agents) : "Claude"} does "${actionName(action)}" outside TermLoop; the change does not wait for it.` : "");
}

/** What its agent reads beside the repository and the pull request. */
function readsOutside(step: PlaybookMilestoneDto, agents: NamedAgents): string {
  const tools = agents.find((agent) => agent.id === step.teamAgentId)?.outsideTools ?? [];
  return tools.length ? ` It also reads outside TermLoop, with ${toolsLabel(tools)}.` : "";
}

function answeredBy(step: PlaybookMilestoneDto, agents: NamedAgents): string {
  const check = checkLabel(step);
  if (check) return `${check}: TermLoop reads it, no agent.`;
  const agent = step.teamAgentId ? agentName(step.teamAgentId, agents) : DEFAULT_AGENT.toLowerCase();
  return `${step.gate === "human" ? `Needs the approval of ${cleanLine(step.approver, 80) || "a person"}. ` : ""}Answered by ${agent}.${readsOutside(step, agents)}`;
}

/** What a step does, as somebody would tell it. `attempts` is how often its
    fixer may try, where that is known. */
export function stepStory(steps: Steps, index: number, agents: NamedAgents, attempts: number | null, path: ChangePath): string {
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

  const yes = yesTarget(steps, index);
  const says = (answer: "yes" | "no") => stepComment(step, answer) === null ? "" : "a comment is posted on the pull request, then ";
  const onYes = `Yes: ${says("yes")}${yes.kind === "done" ? "the change is done" : `it ${yesGoesOn(steps, index) ? "goes on" : "goes"} to ${targetLabel(steps, yes)}`}.${outside(step, "yes", agents)}`;

  const target = noTarget(steps, index);
  const ends = `${says("no")}${target.kind === "stopped" ? "it stops and waits for you" : target.kind === "stay" ? `it waits and is asked again${branch === null ? ` after ${every}` : ""}` : `it goes to ${targetLabel(steps, target)}`}`;
  if (later !== null) return ended(`${who} ${onYes} If work is missing: ${target.kind === "stay" ? `${says("no")}it waits for you` : ends}. If the agent cannot tell: it waits for you.${outside(step, "no", agents)}`);
  const fixer = fixerOf(step, agents);
  const job = cleanLine(step.fixerJob?.name, 80);
  const onNo = !fixer ? `No: ${ends}.`
    : attempts === 0 ? `No: ${ends}. ${fixer} would fix it, but fixing is turned off in the run environment.`
    : `No: ${fixer} ${job ? `does "${job}"` : "fixes the problem"} and pushes a commit, then the question is asked again. ${attempts === null ? "If that does not help," : `If it is still no after ${attempts} ${attempts === 1 ? "try" : "tries"},`} ${ends}.`;
  return ended(`${who} ${onYes} ${onNo}${outside(step, "no", agents)}`);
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

/** The Jobs that make sense behind a step: no question that is already asked,
    nothing about a branch the change has reached, and nothing about an open
    pull request once it is merged. */
export function jobsAfter(jobs: readonly PlaybookJobDto[], steps: Steps, index: number, lanes: readonly FlowLane[], stops: readonly FlowStop[]): AddOffer[] {
  const step = steps[index]!;
  const name = stepName(step);
  const open = lanes[stops[index]!.lane]?.kind !== "branch";
  const taken = new Set(steps.flatMap((other) => [other.checkId, other.fixerJob?.jobId]));
  const reached = new Set([...stops.slice(0, index + 1).map((stop) => stop.branch)]);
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
