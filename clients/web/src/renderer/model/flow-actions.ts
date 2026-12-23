import type { PlaybookMilestoneDto, PlaybookStepActionDto, PlaybookStepAnswer } from "@termloop/contract/current";
import { providerMark, serviceTools, type FlowMark, type FlowTool } from "./flow-tools.js";
import { cleanLine } from "./untrusted.js";
import { actionName, stepActions } from "./workflow-actions.js";
import { agentName, type NamedAgents } from "./workflow-facts.js";
import type { ChangeMark, ProposedFlow } from "./workflow-proposal.js";

/** What a step does after an answer, as a node of its own. Nothing goes on
    from it; whether the change waits for it is said in its lines. */
export type SideAction = Readonly<{
  kind: PlaybookStepActionDto["kind"];
  answer: PlaybookStepAnswer;
  /** An agent is drawn as one; what TermLoop does itself is a small square. */
  form: "agent" | "own";
  sign: FlowMark;
  title: string;
  /** Who does it, and that it only acts. */
  lines: readonly string[];
  tools: readonly FlowTool[];
  /** Said on a dashed line back to the start, for one that begins a new
      change there. */
  back: string | null;
  mark: ChangeMark | null;
}>;

type Drawn = Pick<SideAction, "form" | "sign" | "title" | "lines"> & Partial<Pick<SideAction, "tools" | "back">>;

/** How each kind is drawn. A new kind needs one entry here; one without an
    entry is a plain node with its name. */
const KINDS: Readonly<Partial<Record<string, (action: PlaybookStepActionDto, agents: NamedAgents) => Drawn>>> = {
  comment: () => ({ form: "own", sign: "github", title: "Comment", lines: ["on the pull request"] }),
  agent: (action, agents) => ({
    form: "agent",
    // Only Claude acts outside TermLoop where no Team agent is named.
    sign: action.teamAgentId ? providerMark(agents.find((agent) => agent.id === action.teamAgentId)?.provider) : "claude",
    title: actionName(action),
    lines: [...action.teamAgentId ? [agentName(action.teamAgentId, agents)] : [], "Acts, no answer"],
    tools: serviceTools(action.tools ?? []),
  }),
  pullRequest: (action, agents) => ({
    form: "agent",
    sign: providerMark(agents.find((agent) => agent.id === action.teamAgentId)?.provider),
    title: actionName(action),
    lines: [agentName(action.teamAgentId ?? "", agents), `Opens a PR, the change ${action.waits ? "waits" : "goes on"}`],
    back: "opens a new pull request",
  }),
};

function plain(action: PlaybookStepActionDto): Drawn {
  return { form: "own", sign: "action", title: cleanLine(action.name, 80) || cleanLine(action.kind, 40) || "Action", lines: [] };
}

export function sideActions(step: PlaybookMilestoneDto, answer: PlaybookStepAnswer, agents: NamedAgents, changed: ProposedFlow["actions"] | null): SideAction[] {
  const side = (action: PlaybookStepActionDto, mark: ChangeMark | null): SideAction => ({
    tools: [], back: null, ...(KINDS[action.kind] ?? plain)(action, agents), kind: action.kind, answer, mark,
  });
  const known = changed?.filter((value) => value.stepId === step.id && value.answer === answer) ?? [];
  return [
    ...stepActions(step, answer).map((action) => side(action, known.find((value) => value.kind === action.kind)?.mark ?? null)),
    ...known.flatMap((value) => value.removed ? [side(value.removed, "removed")] : []),
  ];
}
