import type { PlaybookDto, PlaybookMilestoneDto } from "@termloop/contract/current";
import { awaitedBranch } from "./change-model.js";
import { laterBranch, type ChangePath } from "./change-path.js";
import { answeringReach, writingReach, type Reach, type ReachPlace } from "./agent-reach.js";
import { fixerTitle } from "./workflow-actions.js";
import { sideActions, type SideAction } from "./flow-actions.js";
import { answeringTools, foldedTools, type FlowTool } from "./flow-tools.js";
import { fixerOf, saidOf, yesGoesOn } from "./flow-words.js";
import { cleanLine } from "./untrusted.js";
import { noTarget, stepLabel, stepName, yesTarget, type ExitTarget } from "./workflow-exits.js";
import { agentDecides, agentName, type NamedAgents } from "./workflow-facts.js";
import { firstStep, workflowLines, type WorkflowLine } from "./workflow-lines.js";
import type { ChangeMark, ProposedFlow } from "./workflow-proposal.js";

/** Where an answer leads. `to` is the step it names, so it can be pointed at;
    `fixer` tries first, and the rest is what follows when that fails. */
export type ExitWords = Readonly<{ answer: "yes" | "no"; text: string; fixer: Readonly<{ name: string; job: string; provider: string | undefined; reach: Reach }> | null; to: Readonly<{ id: string; title: string }> | null; /** New in a proposal. */ fresh: boolean }>;

type Asked = Readonly<{
  step: PlaybookMilestoneDto;
  mark: ChangeMark | null;
  /** For a screen reader: who answers, and where yes and no lead. */
  said: string;
  exits: readonly ExitWords[];
  actions: readonly SideAction[];
  /** A yes simply goes on to what is drawn next. */
  goesOn: boolean;
}>;

export type CardView = Asked & Readonly<{ title: string; who: string; /** Who that is: a Team agent by name, any agent, a person, or TermLoop itself. */ face: "named" | "agent" | "person" | "termloop"; /** The program a Team agent runs on. */ provider: string | undefined; tools: readonly FlowTool[]; /** Null for a person and for TermLoop itself. */ reach: Reach | null }>;

export type LineRow = Readonly<{
  line: WorkflowLine;
  /** Null for the pull request being opened. */
  event: Asked | null;
  cards: readonly CardView[];
}>;

export type LinesInput = Readonly<{
  /** The workflow there will be: where answers lead is said about it. */
  playbook: PlaybookDto;
  proposed: ProposedFlow | null;
  agents: NamedAgents;
  path: ChangePath;
  place: ReachPlace;
  /** How often a fixer may try; null or absent while that is not known. */
  attempts?: number | null;
}>;

/** The workflow as rows, the steps a proposal removes among them. */
export function lineRows({ playbook, proposed, agents, path, place, attempts = null }: LinesInput): readonly LineRow[] {
  const steps = playbook.milestones;
  const independent = playbook.independentLines ?? false;
  const drawn = proposed?.drawn ?? steps;
  const removed = new Set([...proposed?.marks ?? []].flatMap(([id, mark]) => mark === "removed" ? [id] : []));
  const lines = workflowLines(drawn, path, removed);
  const placeOf = (id: string) => steps.findIndex((step) => step.id === id);

  const asked = (step: PlaybookMilestoneDto): Asked => {
    const index = placeOf(step.id);
    // What it does beside the way is marked there.
    const mark = proposed?.onlyActs.has(step.id) ? null : proposed?.marks.get(step.id) ?? null;
    // Nothing leads out of a step that would go.
    if (index < 0) return { step, mark, said: "Removed by the proposal.", exits: [], actions: [], goesOn: false };
    const yes = yesTarget(steps, index, independent);
    const goesOn = yesGoesOn(steps, index, independent);
    const fresh = (answer: "yes" | "no") => mark !== "added" && (proposed?.newExits.has(`${step.id}:${answer}`) ?? false);
    const changed = proposed?.actions ?? null;
    return {
      step, mark, goesOn, said: saidOf(steps, index, agents, independent),
      exits: [...goesOn ? [] : [yesWords(steps, yes, fresh("yes"))], ...noWords(steps, index, agents, path, fresh("no"), attempts, place)],
      actions: (["yes", "no"] as const).flatMap((answer) => sideActions(step, answer, changed, agents, drawn, path.tracked, place)),
    };
  };
  const card = (step: PlaybookMilestoneDto): CardView => {
    const agent = agents.find((value) => value.id === step.teamAgentId);
    const own = !agentDecides(step);
    const agentWho = step.teamAgentId ? agentName(step.teamAgentId, agents) : "Default agent";
    return {
      ...asked(step), title: stepName(step),
      who: own ? "Read by TermLoop" : step.gate === "human" ? `Approval: ${cleanLine(step.approver, 80) || "a person"}` : agentWho,
      face: own ? "termloop" : step.gate === "human" ? "person" : step.teamAgentId ? "named" : "agent",
      provider: own ? undefined : agent?.provider,
      tools: own ? [] : foldedTools(answeringTools(agent)),
      reach: own || step.gate === "human" ? null : answeringReach(agent?.permission, place),
    };
  };
  return lines.map((line): LineRow => ({
    line, event: line.start === null ? null : asked(drawn[line.first]!), cards: drawn.slice(firstStep(line), line.end).map(card),
  }));
}

function named(steps: readonly PlaybookMilestoneDto[], target: Extract<ExitTarget, { kind: "step" }>): NonNullable<ExitWords["to"]> {
  return { id: steps[target.index]!.id, title: stepLabel(steps, target.index) };
}

function yesWords(steps: readonly PlaybookMilestoneDto[], target: ExitTarget, fresh: boolean): ExitWords {
  const said = (text: string, to: ExitWords["to"] = null): ExitWords => ({ answer: "yes", text, fixer: null, to, fresh });
  return target.kind === "step" ? said("goes to", named(steps, target)) : target.kind === "missing" ? said("leads to a step that was removed") : said(target.kind === "lineDone" ? "ends this line" : "the change is done");
}

/** What a no does; nothing for a merge that is only waited for. */
function noWords(steps: readonly PlaybookMilestoneDto[], index: number, agents: NamedAgents, path: ChangePath, fresh: boolean, attempts: number | null, place: ReachPlace): readonly ExitWords[] {
  const step = steps[index]!;
  const target = noTarget(steps, index);
  const said = (text: string, to: ExitWords["to"] = null): ExitWords => ({ answer: "no", text, fixer: null, to, fresh });
  if (laterBranch(step, path) !== null) return [said(target.kind === "stay" ? "if it differs from the first pull request, waits for you" : "if it differs from the first pull request,", target.kind === "step" ? named(steps, target) : null)];
  const merge = awaitedBranch(step) !== null;
  const name = fixerOf(step, agents);
  const fixer = name === null ? null : { name, job: fixerTitle(step), provider: agents.find((agent) => agent.id === step.fixerTeamAgentId)?.provider, reach: writingReach(place) };
  const fixed = (text: string, to: ExitWords["to"] = null): ExitWords => ({ ...said(text, to), fixer });
  const tries = attempts ? `${attempts} ${attempts === 1 ? "try" : "tries"}` : null;
  switch (target.kind) {
    // Asking again later is no way of its own; the details tell when.
    case "stay": return merge || !fixer ? [] : [fixed(`then it is asked again${tries ? `, at most ${tries}` : ""}`)];
    case "stopped": return [fixed(fixer ? `else it stops${tries ? ` after ${tries}` : ""}` : "stops")];
    case "missing": return [said("leads to a step that was removed")];
    default: return target.kind === "step" ? [fixed(`${fixer ? "else " : ""}${target.index <= index ? "back to" : "on to"}`, named(steps, target))] : [];
  }
}
