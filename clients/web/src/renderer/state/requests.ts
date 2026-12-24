import type { ParamsFor, ResultFor } from "@termloop/contract/current";

/** What people asked for in Slack, and the definition an agent wrote of it.
    Everyone reads them; only a full-scope connection decides. */

export type RequestSummary = ResultFor<"request.list">["requests"][number];
export type Request = ResultFor<"request.get">["request"];
/** Only on a request that is built once it is approved; that was settled when
    it was made. */
export type RequestBuild = NonNullable<Request["build"]>;
/** What a new request of a Project goes through. Without `build` it ends with
    the approval. */
export type RequestFlow = ResultFor<"requestFlow.get">["flow"];
export type RequestMessage = Request["messages"][number];
export type RequestDefinition = NonNullable<Request["definition"]>;
export type RequestPerson = Request["requestedBy"];
export type RequestDecision = ParamsFor<"request.decide">["decision"];

export type RequestsResult<T> = Readonly<{ ok: true; value: T }> | Readonly<{ ok: false; message: string }>;

/** What came of an action. A refusal can come with the request as it is now. */
export type RequestChangeResult = Readonly<{ ok: true; value: Request }> | Readonly<{ ok: false; message: string; standing?: Request }>;

/** As many as the server lists at once. */
export const REQUESTS_LISTED = 200;
export const CHANGE_TEXT_MAX_BYTES = 4_096;

export interface RequestsPort {
  /** Newest activity first. */
  list(projectId: string): Promise<RequestsResult<readonly RequestSummary[]>>;
  get(requestId: string): Promise<RequestsResult<Request>>;
  flow(projectId: string): Promise<RequestsResult<RequestFlow>>;
  /** `definitionId` is the definition the person read; the server refuses any
      other. `text` is sent with "change" only. */
  decide(requestId: string, definitionId: string, decision: RequestDecision, text?: string): Promise<RequestChangeResult>;
  cancel(requestId: string): Promise<RequestChangeResult>;
  /** Only after a failure of the agent, or a build that failed or was
      cancelled. */
  retry(requestId: string): Promise<RequestChangeResult>;
}

/** Why the server did not do it. */
export function requestRefusal(refusal: ResultFor<"request.decide">["refusal"]): string {
  switch (refusal) {
    case "notOpen":
      return "The request moved on meanwhile. Nothing was done.";
    case "definitionReplaced":
      return "The agent wrote a new definition meanwhile. Read that one first; nothing was done.";
    case "busy":
      return "The agent is working on this request. Try again when it is done.";
    case "agentUnavailable":
      return "No agent on the server can take this request now.";
    default:
      return "The server refused it.";
  }
}

/** What keeps a wanted change from being sent, or null. */
export function changeTextProblem(text: string): string | null {
  if (!text.trim()) return "Say what should change.";
  return new TextEncoder().encode(text.trim()).length > CHANGE_TEXT_MAX_BYTES ? "This text is too long." : null;
}
