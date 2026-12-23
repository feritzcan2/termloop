import type { PlaybookJobDto, PlaybookMilestoneDto } from "@termloop/contract/current";
import { awaitedBranch, checkLabel, deterministicCheckLabel } from "./change-model.js";
import { laterBranch, type ChangePath } from "./change-path.js";
import type { FlowLane, FlowStop } from "./flow-path.js";
import { cleanLine, cleanText } from "./untrusted.js";
import { actionName, actsLine, stepAgentAction, stepComment } from "./workflow-actions.js";
import { noTarget, stepName, targetLabel, yesTarget } from "./workflow-exits.js";
import { agentDecides, agentName, duration, type NamedAgents } from "./workflow-facts.js";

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

function yesNote(steps: Steps, index: number): string[] {
  const comments = stepComment(steps[index]!, "yes") !== null;
  const jumps = yesGoesOn(steps, index) ? null : `goes to ${targetLabel(steps, yesTarget(steps, index))}`;
  return [...comments || jumps ? [`Yes: ${[comments ? "posts a comment" : null, jumps].filter(Boolean).join(", ")}`] : [], ...acts(steps[index]!, "yes")];
}

function acts(step: PlaybookMilestoneDto, answer: "yes" | "no"): string[] {
  const line = actsLine(step, answer);
  return line === null ? [] : [line];
}

/** The lower half of a card. */
export function cardNotes(steps: Steps, index: number, lane: FlowLane | undefined): string[] {
  const step = steps[index]!;
  return [
    ...yesNote(steps, index),
    ...step.keepWatching ? ["Keeps watching until the merge"] : [],
    // Where a no only waits, the box below says this.
    ...lane?.kind === "branch" && agentDecides(step) && step.gate !== "human" && noTarget(steps, index).kind !== "stay" ? [`Not there yet: waits ${duration(step.retryDelaySeconds, true)}`] : [],
  ];
}

export type NoWords = Readonly<{ lines: readonly string[]; /** The question is asked again after it. */ back: boolean; /** It ends with a person. */ stops: boolean }>;

/** What happens on a no, in the box below a card. */
export function noWords(steps: Steps, index: number, agents: NamedAgents): NoWords {
  const step = steps[index]!;
  const target = noTarget(steps, index);
  const fixer = fixerOf(step, agents);
  const comment = stepComment(step, "no") === null ? [] : [fixer ? "Not fixed: posts a comment" : "Posts a comment"];
  const goes = target.kind === "stopped" ? "stops and waits for you" : target.kind === "stay" ? `waits ${duration(step.retryDelaySeconds, true)}` : `goes to ${targetLabel(steps, target)}`;
  const capital = goes.charAt(0).toUpperCase() + goes.slice(1);
  if (!fixer) return { lines: [...comment, capital, ...acts(step, "no")], back: target.kind === "stay", stops: target.kind === "stopped" };
  const job = cleanLine(step.fixerJob?.name, 80);
  return {
    lines: [job ? `${fixer}: ${job}` : `${fixer} fixes the problem`, ...comment, ...target.kind === "stay" ? [] : [comment.length ? `Then ${goes}` : `Not fixed: ${goes}`], ...acts(step, "no")],
    back: true, stops: false,
  };
}

/** What a later pull request has to be, where a merge passes one. It is a
    part of that step, never one of its own. */
export function checkWords(steps: Steps, index: number, path: ChangePath): Readonly<{ title: string; notes: readonly string[] }> {
  const target = noTarget(steps, index);
  const comments = stepComment(steps[index]!, "no") === null ? "" : "posts a comment, then ";
  return {
    title: `Same change as on ${path.tracked[0]}?`,
    notes: [
      "Identical code: TermLoop decides",
      "Otherwise: an agent compares",
      ...target.kind === "stay" && !comments ? ["Work missing or unclear: waits for you"] : [
        `Work missing: ${comments}${target.kind === "step" || target.kind === "done" ? `goes to ${targetLabel(steps, target)}` : "waits for you"}`,
        "Unclear: waits for you",
      ],
      ...acts(steps[index]!, "no"),
    ],
  };
}

/** What a merge waits for, beside its curve. */
export function mergeWords(steps: Steps, index: number, stop: FlowStop, lanes: readonly FlowLane[], path: ChangePath): Readonly<{ title: string; notes: readonly string[] }> {
  const step = steps[index]!;
  const onward = lanes[stop.from]?.kind === "branch" && stop.via === null;
  const target = noTarget(steps, index);
  const comments = stepComment(step, "no") !== null;
  return {
    title: !onward ? `Waits for the merge to ${stop.branch}` : path.kind === "releasePullRequest" ? `Waits for the release to ${stop.branch}` : `Waits for the change to reach ${stop.branch}`,
    notes: [
      `Looks every ${duration(step.retryDelaySeconds, true)}`,
      ...yesNote(steps, index),
      ...stop.via !== null || (target.kind === "stay" && !comments) ? [] : [`No: ${[comments ? "posts a comment" : null, target.kind === "stay" ? null : target.kind === "stopped" ? "stops and waits for you" : `goes to ${targetLabel(steps, target)}`].filter(Boolean).join(", ")}`],
      ...stop.via === null ? acts(step, "no") : [],
    ],
  };
}

/** Who answers a step and where both answers lead, for a screen reader. */
export function saidOf(steps: Steps, index: number, agents: NamedAgents): string {
  const step = steps[index]!;
  const fixer = fixerOf(step, agents);
  const comment = (answer: "yes" | "no") => stepComment(step, answer) === null ? "" : "posts a comment on the pull request, then ";
  return `${answeredBy(step, agents)} If yes: ${comment("yes")}${targetLabel(steps, yesTarget(steps, index))}. If no: ${fixer ? `${fixer} pushes a commit and the question is asked again. If it is still no: ` : ""}${comment("no")}${targetLabel(steps, noTarget(steps, index))}.${outside(step, agents)}`;
}

/** What agents do outside TermLoop beside it, as sentences. */
function outside(step: PlaybookMilestoneDto, agents: NamedAgents): string {
  return (["yes", "no"] as const).flatMap((answer) => {
    const action = stepAgentAction(step, answer);
    return action ? [` After a ${answer}, ${action.teamAgentId ? agentName(action.teamAgentId, agents) : "Claude"} does "${actionName(action)}" outside TermLoop; the change does not wait for it.`] : [];
  }).join("");
}

function answeredBy(step: PlaybookMilestoneDto, agents: NamedAgents): string {
  const check = checkLabel(step);
  if (check) return `${check}: TermLoop reads it, no agent.`;
  const agent = step.teamAgentId ? agentName(step.teamAgentId, agents) : DEFAULT_AGENT.toLowerCase();
  return `${step.gate === "human" ? `Needs the approval of ${cleanLine(step.approver, 80) || "a person"}. ` : ""}Answered by ${agent}.`;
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
    : `${agent} answers. While it cannot tell yet, it looks again after ${every}.`;

  const yes = yesTarget(steps, index);
  const says = (answer: "yes" | "no") => stepComment(step, answer) === null ? "" : "a comment is posted on the pull request, then ";
  const onYes = `Yes: ${says("yes")}${yes.kind === "done" ? "the change is done" : `it ${yesGoesOn(steps, index) ? "goes on" : "goes"} to ${targetLabel(steps, yes)}`}.`;

  const target = noTarget(steps, index);
  const ends = `${says("no")}${target.kind === "stopped" ? "it stops and waits for you" : target.kind === "stay" ? "it waits and is asked again" : `it goes to ${targetLabel(steps, target)}`}`;
  if (later !== null) return ended(`${who} ${onYes} If work is missing: ${target.kind === "stay" ? `${says("no")}it waits for you` : ends}. If the agent cannot tell: it waits for you.${outside(step, agents)}`);
  const fixer = fixerOf(step, agents);
  const job = cleanLine(step.fixerJob?.name, 80);
  const onNo = !fixer ? `No: ${ends}.`
    : attempts === 0 ? `No: ${ends}. ${fixer} would fix it, but fixing is turned off in the run environment.`
    : `No: ${fixer} ${job ? `does "${job}"` : "fixes the problem"} and pushes a commit, then the question is asked again. ${attempts === null ? "If that does not help," : `If it is still no after ${attempts} ${attempts === 1 ? "try" : "tries"},`} ${ends}.`;
  return ended(`${who} ${onYes} ${onNo}${outside(step, agents)}`);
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
      default: return [];
    }
  });
}
