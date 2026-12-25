import type { PlaybookMilestoneDto, PlaybookStepActionDto, PlaybookStepAnswer } from "@termloop/contract/current";
import { serviceTools, type FlowTool } from "./flow-tools.js";
import { MESSAGE_NAME, recipientWords, toDeveloper } from "./developer-message.js";
import { continuedStep, type ContinuedStep } from "./continued-step.js";
import { actionReach, type Reach, type ReachPlace } from "./agent-reach.js";
import { cleanLine } from "./untrusted.js";
import { agentName, type NamedAgents } from "./workflow-facts.js";
import { actionName, stepActions } from "./workflow-actions.js";
import type { ChangeMark, ProposedFlow } from "./workflow-proposal.js";

/** What a step has done after an answer, drawn as a card on that answer's
    way. What comes next does not depend on it. */
export type SideAction = Readonly<{
  kind: PlaybookStepActionDto["kind"];
  answer: PlaybookStepAnswer;
  title: string;
  /** The agent that does it; empty for what TermLoop does itself. */
  who: string;
  /** The program a Team agent runs on. */
  provider: string | undefined;
  /** What comes of it, and whether the change waits for that. */
  effect: string;
  tools: readonly FlowTool[];
  reach: Reach | null;
  /** The step its agent goes on from; null when it starts fresh. */
  continues: ContinuedStep | null;
  /** Whom a message goes to and where, for one to the developer. */
  recipient: string | null;
  /** The same as a full sentence part, where there is room. */
  recipientTitle: string | null;
  /** The change goes on only once its pull request landed. */
  waits: boolean;
  mark: ChangeMark | null;
}>;

type Told = Pick<SideAction, "title"> & Partial<Pick<SideAction, "effect" | "tools" | "recipient" | "recipientTitle" | "waits">>;

/** How each kind is told. A new kind needs one entry here; one without an
    entry shows only its name. */
const KINDS: Readonly<Partial<Record<string, (action: PlaybookStepActionDto) => Told>>> = {
  comment: () => ({ title: "Comment on the pull request" }),
  agent: (action) => toDeveloper(action) ? { title: cleanLine(action.name, 80) || MESSAGE_NAME, recipient: `To ${recipientWords(action, "the PR author")}`, recipientTitle: recipientWords(action) } : ({ title: actionName(action), tools: serviceTools(action.tools ?? [], action.outsideServices) }),
  pullRequest: (action) => ({ title: actionName(action), effect: action.waits ? "opens a PR and waits" : "opens a PR", waits: action.waits ?? false }),
};

const BY_AGENT: ReadonlySet<string> = new Set(["agent", "pullRequest"]);

function plain(action: PlaybookStepActionDto): Told {
  return { title: cleanLine(action.name, 80) || cleanLine(action.kind, 40) || "Action" };
}

export function sideActions(step: PlaybookMilestoneDto, answer: PlaybookStepAnswer, changed: ProposedFlow["actions"] | null, agents: NamedAgents, steps: readonly PlaybookMilestoneDto[] = [], tracked: readonly string[] = [], place: ReachPlace = null): SideAction[] {
  const side = (action: PlaybookStepActionDto, mark: ChangeMark | null): SideAction => ({
    effect: "", tools: [], recipient: null, recipientTitle: null, waits: false, who: BY_AGENT.has(action.kind) ? action.teamAgentId ? agentName(action.teamAgentId, agents) : "Default agent" : "", provider: agents.find((agent) => agent.id === action.teamAgentId)?.provider, ...(KINDS[action.kind] ?? plain)(action), kind: action.kind, answer, mark, reach: actionReach(action, place), continues: continuedStep(action, steps, tracked),
  });
  const known = changed?.filter((value) => value.stepId === step.id && value.answer === answer) ?? [];
  return [
    ...stepActions(step, answer).map((action) => side(action, known.find((value) => value.kind === action.kind)?.mark ?? null)),
    ...known.flatMap((value) => value.removed ? [side(value.removed, "removed")] : []),
  ];
}
