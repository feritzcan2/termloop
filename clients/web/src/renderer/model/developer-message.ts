import type { DeveloperContactDto, PlaybookActionRunDto, PlaybookDto, PlaybookStepActionDto } from "@termloop/contract/current";
import type { ActionRunView } from "./action-model.js";
import type { ChangeView } from "./change-model.js";
import type { ChangePath } from "./change-path.js";
import { changeLabel } from "./flow-changes.js";
import { serviceName, serviceTools } from "./flow-tools.js";
import { namedChange } from "./line-changes.js";
import { cleanLine } from "./untrusted.js";
import { stepActions } from "./workflow-actions.js";

/** An action that writes to whoever opened the pull request. No workflow
    names a person. */

const GITHUB = "GitHub";
export const MESSAGE_NAME = "Message the developer";

export function toDeveloper(action: Pick<PlaybookStepActionDto, "kind" | "recipient">): boolean {
  return action.kind === "agent" && action.recipient === "developer";
}

export function messagesDevelopers(playbook: PlaybookDto | null): boolean {
  return playbook?.milestones.some((step) => [...stepActions(step, "yes"), ...stepActions(step, "no")].some(toDeveloper)) ?? false;
}

const on = (service: string) => service === GITHUB ? "on the pull request" : null;

/** Whom it writes to and where: "whoever opened the pull request, via
    Slack". A card has room for a shorter `who`. */
export function recipientWords({ tools = [], outsideServices = [] }: Pick<PlaybookStepActionDto, "tools" | "outsideServices">, who = "whoever opened the pull request"): string {
  const services = [...new Set(serviceTools(tools, outsideServices).map(({ name }) => serviceName(name)))];
  // It goes there only where no other service is named.
  const others = services.filter((service) => service !== GITHUB);
  return `${who}, ${others.length ? `via ${others.join(" or ")}` : on(GITHUB)}`;
}

export type SentTo = Readonly<{ name: string; /** "in Slack", or "on the pull request". */ where: string }>;

export function sentTo({ sentTo: to }: Pick<PlaybookActionRunDto, "sentTo">): SentTo | null {
  if (!to) return null;
  const service = to.service && serviceName(to.service);
  return { name: cleanLine(to.name, 120) || cleanLine(to.login, 100), where: service ? on(service) ?? `in ${service}` : "" };
}

/** "Sent to Dana Kaya in Slack". */
export function sentWords({ name, where }: SentTo): string {
  return `Sent to ${name}${where ? ` ${where}` : ""}`;
}

/** One message behind the number on a card. */
export type SentMessage = Readonly<{ key: string; taskId: string; to: SentTo; change: string; atEpochMs: number }>;

/** The messages one card counts, the newest first: the latest of each
    change. */
export function messagesSent(changes: readonly ChangeView[], stepId: string, answer: ActionRunView["answer"], path: Pick<ChangePath, "kind">): readonly SentMessage[] {
  return changes.filter((change) => !change.off).flatMap((change): SentMessage[] => {
    const run = change.steps.find((step) => step.milestoneId === stepId)?.actions.find((value) => value.kind === "agent" && value.answer === answer);
    return run?.sentTo ? [{ key: run.key, taskId: change.taskId, to: run.sentTo, change: namedChange(changeLabel(change, path), change.title), atEpochMs: run.atEpochMs }] : [];
  }).sort((left, right) => right.atEpochMs - left.atEpochMs);
}

/** "Slack: Dana Kaya", for each service that is known. */
export function contactWords(contacts: readonly DeveloperContactDto[] | undefined): string {
  return (contacts ?? []).map(({ service, name }) => `${serviceName(service)}: ${cleanLine(name, 120)}`).join(", ");
}
