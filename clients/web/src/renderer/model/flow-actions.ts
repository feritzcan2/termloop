import type { PlaybookMilestoneDto, PlaybookStepActionDto, PlaybookStepAnswer } from "@termloop/contract/current";
import { providerMark, serviceTools, type FlowMark, type FlowTool } from "./flow-tools.js";
import { cleanLine } from "./untrusted.js";
import { actionName, stepActions } from "./workflow-actions.js";
import { agentName, type NamedAgents } from "./workflow-facts.js";
import type { ChangeMark, ProposedFlow } from "./workflow-proposal.js";

/** What a step does after an answer, as a small card under it.
    Nothing goes on from it; whether the change waits for it is said in its lines. */
export type SideAction = Readonly<{
  kind: PlaybookStepActionDto["kind"];
  answer: PlaybookStepAnswer;
  sign: FlowMark;
  title: string;
  /** Who does it, and that it only acts. */
  lines: readonly string[];
  tools: readonly FlowTool[];
  mark: ChangeMark | null;
}>;

type Drawn = Pick<SideAction, "sign" | "title" | "lines"> & Partial<Pick<SideAction, "tools">>;

/** How each kind is drawn. A new kind needs one entry here; one without an
    entry shows only its name. */
const KINDS: Readonly<Partial<Record<string, (action: PlaybookStepActionDto, agents: NamedAgents) => Drawn>>> = {
  comment: () => ({ sign: "github", title: "Comment", lines: ["On the pull request"] }),
  agent: (action, agents) => ({
    // Only Claude acts outside TermLoop where no Team agent is named.
    sign: action.teamAgentId ? providerMark(agents.find((agent) => agent.id === action.teamAgentId)?.provider) : "claude",
    title: actionName(action),
    lines: [...action.teamAgentId ? [agentName(action.teamAgentId, agents)] : [], "Acts, no answer"],
    tools: serviceTools(action.tools ?? []),
  }),
  pullRequest: (action, agents) => ({
    sign: providerMark(agents.find((agent) => agent.id === action.teamAgentId)?.provider),
    title: actionName(action),
    lines: [agentName(action.teamAgentId ?? "", agents), `Opens a PR, the change ${action.waits ? "waits" : "goes on"}`],
  }),
};

function plain(action: PlaybookStepActionDto): Drawn {
  return { sign: "action", title: cleanLine(action.name, 80) || cleanLine(action.kind, 40) || "Action", lines: [] };
}

export function sideActions(step: PlaybookMilestoneDto, answer: PlaybookStepAnswer, agents: NamedAgents, changed: ProposedFlow["actions"] | null): SideAction[] {
  const side = (action: PlaybookStepActionDto, mark: ChangeMark | null): SideAction => ({
    tools: [], ...(KINDS[action.kind] ?? plain)(action, agents), kind: action.kind, answer, mark,
  });
  const known = changed?.filter((value) => value.stepId === step.id && value.answer === answer) ?? [];
  return [
    ...stepActions(step, answer).map((action) => side(action, known.find((value) => value.kind === action.kind)?.mark ?? null)),
    ...known.flatMap((value) => value.removed ? [side(value.removed, "removed")] : []),
  ];
}
