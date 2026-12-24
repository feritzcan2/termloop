import type { WorkflowProposalContentDto } from "@termloop/contract/current";
import type { RequestFlow, RequestSummary } from "../state/requests.js";
import { channelLabel, personName } from "./slack-model.js";
import { cleanLine } from "./untrusted.js";
import { waitNeedsPerson, workWaitLabel } from "./work-model.js";
import { waitRemedy, type WaitRemedy } from "./wait-remedy.js";

/** The steps every request goes through. The last only where a Project has
    approved requests built. */
export type RequestStep = "define" | "approve" | "build";

/** The open requests of one step that wait for the same thing. */
export const REQUEST_PARTS = ["answer", "agent", "failed", "approval", "building", "buildHeld", "buildFailed"] as const;
export type RequestPart = (typeof REQUEST_PARTS)[number];

type Part = Readonly<{ step: RequestStep; /** Behind the number on a card. */ word: string; /** Over the list of them. */ label: string; tone?: "ask" | "run" | "error" }>;

export const PARTS: Record<RequestPart, Part> = {
  answer: { step: "define", word: "to answer", label: "Requests that wait for an answer", tone: "ask" },
  agent: { step: "define", word: "with the agent", label: "Requests the agent is defining" },
  failed: { step: "define", word: "failed", label: "Requests the agent could not define", tone: "error" },
  approval: { step: "approve", word: "to approve", label: "Requests that wait for approval", tone: "ask" },
  building: { step: "build", word: "under way", label: "Requests that are being built", tone: "run" },
  buildHeld: { step: "build", word: "cannot start", label: "Requests whose build cannot start yet", tone: "ask" },
  buildFailed: { step: "build", word: "failed", label: "Requests whose build failed", tone: "error" },
};

/** What an open request waits for, or null once it is over or in a state this
    page does not know. */
export function requestPart({ state, build }: Pick<RequestSummary, "state" | "build">): RequestPart | null {
  switch (state) {
    case "waitingForPerson": return "answer";
    case "waitingForAgent": case "working": return "agent";
    case "failed": return "failed";
    case "waitingForApproval": return "approval";
    case "approved":
      if (!build) return null;
      if ((!build.state || build.state === "queued") && waitNeedsPerson(build.waitReason)) return "buildHeld";
      return build.state === "failed" ? "buildFailed" : !build.state || build.state === "queued" || build.state === "preparing" || build.state === "working" ? "building" : null;
    default: return null;
  }
}

export type StepCount = Readonly<{ part: RequestPart; count: number }>;

export function requestCounts(requests: readonly RequestSummary[]): Readonly<{ open: number; steps: Record<RequestStep, readonly StepCount[]> }> {
  const parts = requests.map(requestPart);
  const of = (step: RequestStep) => REQUEST_PARTS.filter((part) => PARTS[part].step === step)
    .map((part) => ({ part, count: parts.filter((value) => value === part).length })).filter(({ count }) => count);
  return { open: parts.filter((part) => part !== null).length, steps: { define: of("define"), approve: of("approve"), build: of("build") } };
}

/** Why builds cannot start, each reason once. */
export function heldReasons(requests: readonly RequestSummary[]): readonly Readonly<{ text: string; remedy: WaitRemedy | null }>[] {
  const reasons = new Set(requests.filter((request) => requestPart(request) === "buildHeld").map((request) => request.build?.waitReason));
  return [...reasons].map((reason) => ({ text: workWaitLabel(reason), remedy: waitRemedy(reason) }));
}

/** Who may approve, one line for all channels, or one for each group of
    channels with the same people. */
export function approverLines({ channels }: RequestFlow): readonly Readonly<{ channels: string | null; who: string }>[] {
  const groups = new Map<string, string[]>();
  for (const { channelName, approverNames } of channels) {
    const names = approverNames.map((name) => personName({ name }));
    const who = names.length ? `${names.join(", ")} or an admin` : "An admin";
    groups.set(who, [...groups.get(who) ?? [], channelLabel(channelName)]);
  }
  if (groups.size < 2) return [{ channels: null, who: [...groups.keys()][0] ?? "An admin" }];
  return [...groups].map(([who, names]) => ({ channels: names.join(", "), who }));
}

export function builderName(build: Readonly<{ teamAgentName: string }>): string {
  return cleanLine(build.teamAgentName, 100) || "Unnamed agent";
}

/** Who builds: the agent new requests get, or, once Build is off, the ones
    that still build earlier requests. Null where nothing is built. */
export function builders(flow: RequestFlow, requests: readonly RequestSummary[]): string | null {
  if (flow.build) return builderName(flow.build);
  const still = requests.flatMap((request) => {
    const part = requestPart(request);
    return request.build && part && PARTS[part].step === "build" ? [builderName(request.build)] : [];
  });
  return still.length ? [...new Set(still)].join(", ") : null;
}

/** What a proposal does to Build. */
export type ProposedBuild = Readonly<{ mark: "added" | "changed" | "removed"; build: Build; before: Build | null }>;
type Build = Readonly<{ teamAgentName: string; baseBranch: string }>;

/** Null where the proposal leaves Build as it is. `flow` is null while it is
    not known. */
export function proposedBuild(content: WorkflowProposalContentDto, flow: RequestFlow | null): ProposedBuild | null {
  if (!content.requestFlow) return null;
  const { build } = content.requestFlow;
  const clean = (value: Build): Build => ({ teamAgentName: builderName(value), baseBranch: cleanLine(value.baseBranch, 255) });
  const before = flow?.build ? clean(flow.build) : null;
  if (!build) {
    // Not knowing what is there must not hide that Build is turned off.
    const was = before ?? (flow ? null : clean({ teamAgentName: "", baseBranch: "" }));
    return was && { mark: "removed", build: was, before: was };
  }
  const after = clean(build);
  if (!before) return { mark: "added", build: after, before };
  return flow?.build?.teamAgentId === build.teamAgentId && before.baseBranch === after.baseBranch ? null : { mark: "changed", build: after, before };
}

/** What applying it means, in words. */
export function proposedBuildLabel({ mark, build }: ProposedBuild): string {
  const what = mark === "removed" ? "New requests end with their approval, and nothing is built from them."
    : `New requests are built once a person approves them: ${build.teamAgentName} writes the code from ${build.baseBranch}, and TermLoop opens a pull request, which it never merges.`;
  return `${what} Requests made before stay as they are.`;
}
