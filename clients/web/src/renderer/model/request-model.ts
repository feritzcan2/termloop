import type { Request, RequestBuild, RequestMessage, RequestPerson, RequestSummary } from "../state/requests.js";
import type { SlackPerson } from "../state/slack.js";
import type { NextActor } from "./next-actor.js";
import { builderName, requestPart } from "./request-flow.js";
import { personName } from "./slack-model.js";
import { cleanLine } from "./untrusted.js";
import { waitNeedsPerson } from "./work-model.js";

export type RequestTone = "waiting" | "evaluating" | "passed" | "blocked" | "pending" | "off";
export type RequestGroup = "person" | "agent" | "over";

/** Where a request stands. `actor` is who it waits for, or null once it is
    over. */
export type RequestStanding = Readonly<{ tone: RequestTone; label: string; group: RequestGroup; actor: NextActor | null }>;

/** "Ana", "Ana or Ben", "Ana, Ben or 2 others". */
function anyOf(names: readonly string[]): string {
  if (names.length > 3) return `${names.slice(0, 2).join(", ")} or ${names.length - 2} others`;
  return names.length > 1 ? `${names.slice(0, -1).join(", ")} or ${names.at(-1)}` : names[0] ?? "";
}

/** `approvers`: who may approve in the request's channel, null when that is
    not known. A dashboard admin always may. */
export function requestStanding(request: RequestSummary, approvers: readonly SlackPerson[] | null): RequestStanding {
  const person = (what: string): RequestStanding => ({ tone: "waiting", label: `Waits for ${what}`, group: "person", actor: { kind: "person", label: `${what[0]!.toUpperCase()}${what.slice(1)}` } });
  switch (request.state) {
    case "waitingForPerson":
      return person(`an answer from ${personName(request.requestedBy)}`);
    case "waitingForApproval":
      return person(`approval by ${anyOf([...(approvers ?? []).map(personName), "an admin"])}`);
    case "failed":
      return { tone: "blocked", label: "Failed", group: "person", actor: { kind: "person", label: "Failed: an admin can try again" } };
    case "waitingForAgent":
      return { tone: "pending", label: "Waits for the agent", group: "agent", actor: { kind: "agent", label: "Waits for the agent" } };
    case "working":
      return { tone: "evaluating", label: "Agent at work", group: "agent", actor: { kind: "agent", label: "Agent at work" } };
    case "approved":
      return request.build ? buildStanding(request.build) : { tone: "passed", label: "Approved", group: "over", actor: null };
    case "cancelled":
      return { tone: "off", label: "Cancelled", group: "over", actor: null };
    default:
      return { tone: "pending", label: "Unknown", group: "agent", actor: { kind: "agent", label: "Unknown" } };
  }
}

function buildStanding(build: RequestBuild): RequestStanding {
  switch (build.state) {
    case undefined: case "queued":
      if (waitNeedsPerson(build.waitReason)) return { tone: "waiting", label: "Approved, but the build cannot start", group: "person", actor: { kind: "person", label: "The build cannot start yet" } };
      return { tone: "pending", label: "Approved, waits to be built", group: "agent", actor: { kind: "agent", label: "Waits to be built" } };
    case "preparing": case "working":
      return { tone: "evaluating", label: `${builderName(build)} is building it`, group: "agent", actor: { kind: "agent", label: "Being built" } };
    case "failed":
      return { tone: "blocked", label: "The build failed", group: "person", actor: { kind: "person", label: "Build failed: an admin can try again" } };
    case "pushedAndOpened":
      return { tone: "passed", label: "Pull request opened", group: "over", actor: null };
    case "nothingToSubmit":
      return { tone: "passed", label: "Built, nothing to change", group: "over", actor: null };
    case "cancelled":
      return { tone: "off", label: "Build cancelled", group: "over", actor: null };
    default:
      return { tone: "pending", label: "Approved", group: "over", actor: null };
  }
}

const GROUPS: readonly Readonly<{ id: RequestGroup; label: string }>[] = [
  { id: "person", label: "Waiting for a person" },
  { id: "agent", label: "With the agent" },
  { id: "over", label: "Finished" },
];

/** What waits for a person first; each group as the server ordered it. */
export function requestGroups<T extends Readonly<{ standing: RequestStanding }>>(requests: readonly T[]) {
  return GROUPS.map((group) => ({ ...group, requests: requests.filter((request) => request.standing.group === group.id) })).filter((group) => group.requests.length);
}

export function requestTitle(request: Readonly<{ title: string }>): string {
  return cleanLine(request.title, 200) || "Untitled request";
}

/** Whether an agent has the request now, so that it soon changes. */
export function agentHasIt(request: RequestSummary): boolean {
  const part = requestPart(request);
  return part === "agent" || part === "building";
}

const FAILURES: Record<NonNullable<Request["failure"]>, string> = {
  agentUnavailable: "No agent on the server could take it.",
  agentCouldNotStart: "The agent could not be started.",
  signInMissing: "The agent never began to work, usually because nobody is signed in to its account on the server.",
  agentStopped: "The agent stopped with an error, usually its sign-in or usage limit.",
  noAnswer: "The agent ended without an answer.",
  timedOut: "The agent took too long.",
  serverRestarted: "The server restarted while the agent was working.",
};

export function requestFailure(request: Pick<Request, "failure">): string {
  return (request.failure && FAILURES[request.failure]) ?? "The agent could not finish.";
}

/** Whether the server's Runtimes page can explain the failure. */
export function failureNeedsRuntimes(request: Request): boolean {
  return request.failure === "agentUnavailable" || request.failure === "agentCouldNotStart" || request.failure === "signInMissing" || request.failure === "agentStopped";
}

export function personLabel(person: RequestPerson): string {
  return person.kind === "admin" ? `${personName(person)} (admin)` : personName(person);
}

export function messageAuthor(message: RequestMessage): string {
  const { author } = message;
  // A kind this page does not know has neither.
  return author.kind === "person" ? personLabel(author.person) : cleanLine(author.name, 100) || "Agent";
}
