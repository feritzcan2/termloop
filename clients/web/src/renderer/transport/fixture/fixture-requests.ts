import type { Request, RequestBuild, RequestChangeResult, RequestDefinition, RequestFlow, RequestMessage, RequestPerson, RequestSummary, RequestsPort, RequestsResult } from "../../state/requests.js";
import { requestRefusal } from "../../state/requests.js";
import { FIXTURE_ADMIN } from "./fixture-data.js";
import { FIXTURE_SLACK } from "./fixture-slack.js";

const M = 60_000;
const H = 60 * M;
const D = 24 * H;

const DANA: RequestPerson = { kind: "slack", id: "U0DANA", name: "Dana Kessler" };
const MIRA: RequestPerson = { kind: "slack", id: "U0MIRA", name: "Mira Okafor" };
const SAM: RequestPerson = { kind: "slack", id: "U0SAM", name: "Sam Ortiz" };
const ADMIN: RequestPerson = { kind: "admin", id: FIXTURE_ADMIN.deviceId, name: FIXTURE_ADMIN.deviceName };

const PARTIAL_REFUNDS: RequestDefinition = {
  id: "def-partial-2", title: "Refund part of a payment", state: "open",
  goal: "A merchant can give back part of a payment, more than once, until the full amount is refunded. Today a refund always covers the whole payment, so support staff refund everything and charge the customer again.",
  acceptanceCriteria: [
    "A refund takes an amount in the payment's own currency. Leaving it out refunds what is left.",
    "The sum of all refunds never exceeds the payment. One that would is refused with the amount that is still left.",
    "Two refunds sent at the same moment cannot both pass that check.",
    "The payment shows each refund with its amount, its time and who asked for it.",
    "The receipt lists partial refunds and the remaining amount.",
  ],
  outOfScope: ["Refunds in another currency than the payment's", "Changing how fees are given back"],
  notes: "Refunds are created in the payments service, which already keeps a list of them for each payment, so the data needs no migration.",
};

const EXPORT: RequestDefinition = {
  id: "def-export", title: "Export settlements as CSV", state: "approved", decidedBy: MIRA, decidedAtEpochMs: 0,
  goal: "Finance can download the settlements of a month as one file and stops copying them by hand.",
  acceptanceCriteria: ["The settlements page offers a download for the month on screen.", "The file has one line for each settlement, with its date, amount, currency and bank reference."],
  outOfScope: [],
};

const REFERENCE: RequestDefinition = {
  id: "def-reference", title: "Bank reference on payouts", state: "approved", decidedBy: MIRA, decidedAtEpochMs: 0,
  goal: "A merchant finds a payout on the bank statement without asking support.",
  acceptanceCriteria: ["The payout page shows the reference the bank prints."],
  outOfScope: [],
};
const PULLS = "https://github.com/acme/payments-api/pull";
const builtBy = (more: Partial<RequestBuild> = {}): RequestBuild => ({ teamAgentName: "Code Fixer", baseBranch: "development", ...more });

type Spec = Readonly<Omit<Request, "projectId" | "teamAgentId" | "teamAgentName" | "source" | "createdAtEpochMs" | "updatedAtEpochMs" | "messages">> & Readonly<{ messages: readonly (Omit<RequestMessage, "id" | "sentAtEpochMs"> & Readonly<{ ago: number }>)[] }>;

const by = (person: RequestPerson) => ({ kind: "person", person } as const);
const OWNER = { kind: "agent", name: "Product Owner" } as const;

function specs(now: number): readonly Spec[] {
  return [
    {
      id: "req-reminders", title: "Remind customers before their card expires", state: "waitingForPerson", requestedBy: DANA,
      messages: [
        { ago: 52 * M, author: by(DANA), text: "Can we remind customers before their card expires? We lose a lot of subscriptions every month because of it." },
        {
          ago: 38 * M, author: OWNER, delivery: "delivered", text: "The Payments API already stores the expiry month of every saved card, and there is a mail template for failed charges that a reminder could follow. Three things decide how big this becomes.",
          questions: ["How long before the card expires should the reminder go out, and only once or again?", "Should customers without an active subscription get it too?", "Is an e-mail enough, or do you also want a notice in the customer portal?"],
        },
      ],
    },
    {
      id: "req-partial-refunds", title: "Refund part of a payment", state: "waitingForApproval", requestedBy: SAM, definition: PARTIAL_REFUNDS, build: builtBy(),
      messages: [
        { ago: 3 * D, author: by(SAM), text: "Merchants keep asking for partial refunds. Today we refund everything and charge again, which is a mess." },
        { ago: 3 * D - 9 * M, author: OWNER, delivery: "delivered", text: "Refunds always take the full amount of the payment today. Two questions before I write it down.", questions: ["May a payment be refunded several times, until nothing is left?", "Should the receipt show partial refunds?"] },
        { ago: 2 * D, author: by(SAM), text: "Yes, several times. And yes, on the receipt with the remaining amount." },
        { ago: 2 * D - 6 * M, author: OWNER, delivery: "delivered", definitionId: "def-partial-1", startedOver: true, text: "Thanks, that settles it. The definition is ready for approval." },
        { ago: 5 * H, author: by(MIRA), text: "What happens when two people refund at the same time? Please cover that." },
        { ago: 5 * H - 4 * M, author: OWNER, delivery: "failed", definitionId: PARTIAL_REFUNDS.id, text: "Good point. Two refunds at the same moment could both pass the check today. I added a criterion for it." },
      ],
    },
    {
      id: "req-webhook", title: "Tell merchants when a webhook keeps failing", state: "failed", failure: "agentStopped", detail: "The usage limit of the agent's account was reached.", requestedBy: MIRA,
      messages: [{ ago: 7 * H, author: by(MIRA), text: "Merchants only notice a broken webhook when orders are missing. Could we tell them?" }],
    },
    {
      id: "req-statement", title: "Let merchants choose the text on card statements", state: "working", requestedBy: DANA,
      messages: [
        { ago: 26 * M, author: by(DANA), text: "Customers do not recognise the charge on their statement. Could a merchant choose the text?" },
        { ago: 19 * M, author: OWNER, delivery: "delivered", text: "The text is the same for every merchant today and is set where the charge is created.", questions: ["Is one text for each merchant enough, or one for each product?"] },
        { ago: 2 * M, author: by(DANA), text: "One per merchant is enough." },
      ],
    },
    {
      id: "req-search", title: "Search payments by order number", state: "waitingForAgent", requestedBy: SAM,
      messages: [{ ago: M, author: by(SAM), text: "Search payments by order number\nSupport only has the order number from the customer and cannot find the payment with it." }],
    },
    {
      id: "req-export", title: "Export settlements as CSV", state: "approved", requestedBy: SAM, definition: { ...EXPORT, decidedAtEpochMs: now - 4 * D },
      messages: [
        { ago: 5 * D, author: by(SAM), text: "Finance copies settlements by hand every month. Can they get a file?" },
        { ago: 5 * D - 12 * M, author: OWNER, delivery: "delivered", definitionId: EXPORT.id, text: "The settlements page already loads everything a file needs, so there is nothing to ask. The definition is ready for approval." },
      ],
    },
    ...([
      ["reference", "Show the bank reference on payouts", 40 * M, { workId: "work-refund-reason", state: "working" }],
      ["holidays", "Say when a payout moves because of a bank holiday", 90 * M, { workId: "work-holidays", state: "queued", waitReason: "projectLimit" }],
      ["receipts", "Send receipts in the customer's language", 6 * H, { workId: "work-receipts", state: "failed", failure: "timedOut" }],
      ["limits", "Show how much of the monthly limit is used", 2 * D, { workId: "work-retry-header", state: "pushedAndOpened", pullRequestNumber: 1190, pullRequestUrl: `${PULLS}/1190` }],
    ] as const).map(([id, title, ago, build]): Spec => ({
      id: `req-${id}`, title, state: "approved", requestedBy: DANA, build: builtBy(build), definition: { ...REFERENCE, id: `def-${id}`, title, decidedAtEpochMs: now - ago },
      messages: [
        { ago: ago + 3 * H, author: by(DANA), text: `${title}\nSupport is asked about this every week.` },
        { ago: ago + 2 * H, author: OWNER, delivery: "delivered", definitionId: `def-${id}`, text: "The definition is ready for approval." },
      ],
    })),
    {
      id: "req-crypto", title: "Accept crypto", state: "cancelled", requestedBy: DANA,
      messages: [{ ago: 9 * D, author: by(DANA), text: "Accept crypto" }],
    },
  ];
}

export function fixtureRequests(now: number): readonly Request[] {
  return specs(now).map(({ messages, ...spec }) => {
    const last = messages.at(-1)!;
    return {
      ...spec, projectId: "proj-payments", teamAgentId: "agent-product-owner", teamAgentName: "Product Owner",
      source: { kind: "slack" as const, channelId: "C0IDEAS", channelName: "payments-ideas", permalink: `https://acme.slack.com/archives/C0IDEAS/p17${spec.id.length}0000` },
      createdAtEpochMs: now - messages[0]!.ago, updatedAtEpochMs: spec.definition?.decidedAtEpochMs ?? now - last.ago,
      messages: messages.map(({ ago, ...message }, index) => ({ ...message, id: `${spec.id}-${index + 1}`, sentAtEpochMs: now - ago })),
    };
  }).sort((left, right) => right.updatedAtEpochMs - left.updatedAtEpochMs);
}

/** An approved request of a Project whose run environment is not set up. */
export function fixtureHeldRequest(now: number): Request {
  const like = fixtureRequests(now).find((request) => request.id === "req-holidays")!;
  const title = "Find products by their supplier's number";
  return { ...like, id: "req-supplier", projectId: "proj-catalog", title, definition: { ...like.definition!, id: "def-supplier", title }, messages: [], build: { teamAgentName: "Code Fixer", baseBranch: "main", waitReason: "runEnvironmentMissing" } };
}

/** What new requests of a Project go through; the assistant changes it. */
export type FixtureRequestFlows = Readonly<{ of: (projectId: string) => RequestFlow; build: (projectId: string, build: RequestFlow["build"] | null) => void }>;

export function fixtureRequestFlows(): FixtureRequestFlows {
  const builds = new Map<string, NonNullable<RequestFlow["build"]>>([["proj-payments", { teamAgentId: "agent-code-fixer", teamAgentName: "Code Fixer", baseBranch: "development" }]]);
  return {
    of: (projectId) => {
      const build = builds.get(projectId);
      const channels = FIXTURE_SLACK.links.filter((link) => link.projectId === projectId).map(({ channelId, channelName, approvers }) => ({ channelId, channelName, approverNames: approvers.map(({ name }) => name) }));
      return { projectId, agentName: "Product Owner", channels, ...(build ? { build } : {}) };
    },
    build: (projectId, build) => { if (build) builds.set(projectId, build); else builds.delete(projectId); },
  };
}

/** Requests in memory. Nothing answers them, so one given back to the agent
    stays with it. */
export function fixtureRequestsPort(admin: boolean, now: () => number, flows: FixtureRequestFlows = fixtureRequestFlows()): RequestsPort {
  let requests = [...fixtureRequests(now()), fixtureHeldRequest(now())];
  const settle = <T>(value: T) => new Promise<T>((resolve) => setTimeout(() => resolve(value), 200));
  const missing = { ok: false, message: "The server no longer has this request." } as const;
  const act = (id: string, open: (request: Request) => boolean, change: (request: Request) => Partial<Request>): Promise<RequestChangeResult> => {
    const known = requests.find((request) => request.id === id);
    if (!admin) return settle({ ok: false, message: "This device can only view." });
    if (!known) return settle(missing);
    if (!open(known)) return settle({ ok: false, message: requestRefusal("notOpen"), standing: known });
    const { failure: _failure, detail: _detail, ...rest } = known;
    const next: Request = { ...rest, ...change(known), updatedAtEpochMs: now() };
    requests = [next, ...requests.filter((request) => request !== known)];
    return settle({ ok: true, value: next });
  };
  const summary = ({ messages: _messages, definition: _definition, failure: _failure, detail: _detail, ...rest }: Request): RequestSummary => rest;
  return {
    list: (projectId): Promise<RequestsResult<readonly RequestSummary[]>> => settle({ ok: true, value: requests.filter((request) => request.projectId === projectId).map(summary) }),
    get: (id) => {
      const request = requests.find((value) => value.id === id);
      return settle<RequestsResult<Request>>(request ? { ok: true, value: request } : missing);
    },
    flow: (projectId) => settle({ ok: true, value: flows.of(projectId) }),
    decide: (id, definitionId, decision, text) => act(id, (request) => request.state === "waitingForApproval" && request.definition?.id === definitionId, (request) => decision === "approve"
      ? { state: "approved", ...(request.build ? { build: { ...request.build, workId: `work-${id}`, state: "queued" } } : {}), definition: { ...request.definition!, state: "approved", decidedBy: ADMIN, decidedAtEpochMs: now() } }
      : { state: "waitingForAgent", messages: [...request.messages, { id: `${id}-${request.messages.length + 1}`, author: by(ADMIN), text: text ?? "", sentAtEpochMs: now() }] }),
    cancel: (id) => act(id, (request) => request.state !== "approved" && request.state !== "cancelled", () => ({ state: "cancelled" })),
    retry: (id) => act(id, (request) => request.state === "failed" || request.build?.state === "failed" || request.build?.state === "cancelled", ({ state, build }) => state === "failed" ? { state: "waitingForAgent" } : { build: builtBy({ workId: build!.workId!, state: "queued" }) }),
  };
}
