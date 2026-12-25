import type { PlaybookMilestoneDto, PlaybookStepActionDto, PlaybookStepAnswer } from "@termloop/contract/current";
import { sideActions } from "./flow-actions.js";
import type { ChangePath } from "./change-path.js";
import { accessLabel } from "./outside-tools.js";
import { cleanText } from "./untrusted.js";
import { fixerTitle, stepActions } from "./workflow-actions.js";
import { agentName, TEXT_MAX, type Fact, type NamedAgents } from "./workflow-facts.js";
import type { ProposedFlow } from "./workflow-proposal.js";

/** One card behind a step's answer: an action, or the agent that fixes after
    a no. */
export type ActRef = Readonly<{ kind: PlaybookStepActionDto["kind"] | "fixer"; answer: PlaybookStepAnswer }>;

export type ActionDetails = Readonly<{
  title: string;
  /** Who does it, and what comes of it. */
  byline: string;
  /** What trying it does. */
  really: string;
  facts: readonly Fact[];
  /** What its agent is told or the comment says; null when a device that only
      views is not sent it. */
  told: Readonly<{ label: string; text: string | null }> | null;
}>;

export const isAct = (one: ActRef | null | undefined, other: ActRef): boolean => one?.kind === other.kind && one.answer === other.answer;

/** Null once the step does not do it any more. `before` is the step as it is,
    for what a proposal removes. */
export function actionDetails(ref: ActRef, steps: readonly PlaybookMilestoneDto[], step: PlaybookMilestoneDto, before: PlaybookMilestoneDto | undefined, changed: ProposedFlow["actions"] | null, agents: NamedAgents, path: Pick<ChangePath, "tracked">): ActionDetails | null {
  if (ref.kind === "fixer") {
    if (!step.fixerTeamAgentId) return null;
    const name = agentName(step.fixerTeamAgentId, agents);
    return {
      title: fixerTitle(step), byline: name, really: "", facts: [{ label: "Then", text: "The step is asked again" }],
      told: { label: `What ${name} is told`, text: step.fixerJob ? cleanText(step.fixerJob.instructions, TEXT_MAX) : "Resolve what the answering agent reported, and nothing else" },
    };
  }
  const side = sideActions(step, ref.answer, changed, agents, steps, path.tracked).find((action) => isAct(action, ref));
  const action = [step, before].flatMap((from) => from ? stepActions(from, ref.answer) : []).find((value) => value.kind === ref.kind);
  if (!side || !action) return null;
  const words = action.kind === "comment" ? action.text : action.instructions;
  return {
    title: side.title,
    byline: `${side.who || "TermLoop"}${side.effect ? `, ${side.effect}` : ""}`,
    really: action.kind === "comment" ? "The comment is really posted." : action.kind === "pullRequest" ? "The agent really opens a pull request." : side.recipientTitle ? `The message really goes to ${side.recipientTitle}.` : "The agent really does it.",
    facts: [
      ...side.recipientTitle ? [{ label: "Writes to", text: side.recipientTitle }] : [],
      ...side.continues ? [{ label: "Its agent", text: side.continues.text }] : [],
      ...action.kind === "agent" ? [{ label: "May use", text: accessLabel(action) }] : [],
      ...action.kind === "pullRequest" ? [{ label: "Meanwhile", text: side.waits ? "The change waits until it is merged" : "The change goes on without it" }] : [],
    ],
    told: { label: action.kind === "comment" ? "What it says" : `What ${action.teamAgentId ? side.who : "the default agent"} is told`, text: words === undefined ? null : cleanText(words, TEXT_MAX) },
  };
}
