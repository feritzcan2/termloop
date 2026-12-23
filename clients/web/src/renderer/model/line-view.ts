import type { PlaybookDto, PlaybookMilestoneDto } from "@termloop/contract/current";
import { awaitedBranch } from "./change-model.js";
import { laterBranch, type ChangePath } from "./change-path.js";
import { sideActions, type SideAction } from "./flow-actions.js";
import { answeringTools, foldedTools, providerMark, type FlowMark, type FlowTool } from "./flow-tools.js";
import { fixerOf, saidOf, yesGoesOn } from "./flow-words.js";
import { cleanLine } from "./untrusted.js";
import { noTarget, stepLabel, stepName, yesTarget, type ExitTarget } from "./workflow-exits.js";
import { agentDecides, agentName, type NamedAgents } from "./workflow-facts.js";
import { firstStep, workflowLines, type WorkflowLine } from "./workflow-lines.js";
import type { ChangeMark, ProposedFlow } from "./workflow-proposal.js";

/** Where an answer leads, as a line under a card. `to` is the step it names,
    so it can be pointed at. */
export type ExitWords = Readonly<{ answer: "yes" | "no"; text: string; to: Readonly<{ id: string; title: string }> | null; /** New in a proposal. */ fresh: boolean }>;

/** The agent that changes the pull request after a no. */
export type FixerView = Readonly<{ sign: FlowMark; title: string; who: string }>;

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

export type CardView = Asked & Readonly<{ sign: FlowMark; title: string; who: string; tools: readonly FlowTool[]; fixer: FixerView | null }>;

export type LineRow = Readonly<{
  line: WorkflowLine;
  /** Null for the pull request being opened. */
  event: Asked | null;
  cards: readonly CardView[];
  /** What follows its last step. `joins`: the next line, in a workflow that
      is one chain. */
  end: Readonly<{ kind: "finish" | "joins"; text: string }>;
}>;

export type LinesInput = Readonly<{
  /** The workflow there will be: where answers lead is said about it. */
  playbook: PlaybookDto;
  proposed: ProposedFlow | null;
  agents: NamedAgents;
  path: ChangePath;
  /** Whether the Project has somewhere to run commands. */
  environment: boolean;
}>;

/** The workflow as rows, the steps a proposal removes among them. */
export function lineRows({ playbook, proposed, agents, path, environment }: LinesInput): readonly LineRow[] {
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
      exits: [...goesOn ? [] : [yesWords(steps, yes, fresh("yes"))], ...noWords(steps, index, agents, path, fresh("no"))],
      actions: [...sideActions(step, "yes", agents, changed), ...sideActions(step, "no", agents, changed)],
    };
  };
  const card = (step: PlaybookMilestoneDto): CardView => {
    const agent = agents.find((value) => value.id === step.teamAgentId);
    const own = !agentDecides(step);
    const fixer = placeOf(step.id) < 0 ? null : fixerOf(step, agents);
    const agentWho = step.teamAgentId ? agentName(step.teamAgentId, agents) : "Default agent";
    return {
      ...asked(step), title: stepName(step),
      sign: own ? step.deterministicCheck?.kind === "pullRequestChecksPassing" ? "checks" : "github" : step.gate === "human" ? "person" : step.teamAgentId ? providerMark(agent?.provider) : "agent",
      who: own ? "Read by TermLoop" : step.gate === "human" ? `Approval: ${cleanLine(step.approver, 80) || "a person"}` : agentWho,
      tools: own ? [] : foldedTools(answeringTools(agent, environment)),
      fixer: fixer === null ? null : { sign: providerMark(agents.find((value) => value.id === step.fixerTeamAgentId)?.provider), title: cleanLine(step.fixerJob?.name, 80) || "Fix the problem", who: fixer },
    };
  };
  return lines.map((line, at): LineRow => {
    const next = lines[at + 1];
    return {
      line, event: line.start === null ? null : asked(drawn[line.first]!),
      cards: drawn.slice(firstStep(line), line.end).map(card),
      end: independent || !next ? { kind: "finish", text: independent ? "Finished" : "Done" } : { kind: "joins", text: `then waits until ${next.branch} is reached` },
    };
  });
}

function named(steps: readonly PlaybookMilestoneDto[], target: Extract<ExitTarget, { kind: "step" }>): NonNullable<ExitWords["to"]> {
  return { id: steps[target.index]!.id, title: stepLabel(steps, target.index) };
}

function yesWords(steps: readonly PlaybookMilestoneDto[], target: ExitTarget, fresh: boolean): ExitWords {
  const said = (text: string, to: ExitWords["to"] = null): ExitWords => ({ answer: "yes", text, to, fresh });
  return target.kind === "step" ? said("goes to", named(steps, target)) : target.kind === "missing" ? said("leads to a step that was removed") : said(target.kind === "lineDone" ? "ends this line" : "the change is done");
}

/** What a no does; nothing for a merge that is only waited for. */
function noWords(steps: readonly PlaybookMilestoneDto[], index: number, agents: NamedAgents, path: ChangePath, fresh: boolean): readonly ExitWords[] {
  const step = steps[index]!;
  const target = noTarget(steps, index);
  const said = (text: string, to: ExitWords["to"] = null): ExitWords => ({ answer: "no", text, to, fresh });
  if (laterBranch(step, path) !== null) return [said(target.kind === "stay" ? "if it differs from the first pull request, waits for you" : "if it differs from the first pull request,", target.kind === "step" ? named(steps, target) : null)];
  const merge = awaitedBranch(step) !== null;
  const fixed = fixerOf(step, agents) !== null;
  switch (target.kind) {
    case "stay": return merge ? [] : [said(fixed ? "a fix is tried, then it is asked again" : "waits, then is asked again")];
    case "stopped": return [said(fixed ? "a fix is tried, else it stops, needs you" : "stops, needs you")];
    case "missing": return [said("leads to a step that was removed")];
    default: return target.kind === "step" ? [said(`${fixed ? "a fix is tried, else " : ""}${target.index <= index ? "back to" : "on to"}`, named(steps, target))] : [];
  }
}
