import { TermLoopControlError, type AccessDeviceScope, type ParamsFor, type ResultFor } from "@termloop/contract/current";
import type { ControlConnection } from "../../access/access-connection.js";
import { cleanLine } from "../../model/untrusted.js";
import type { ConnectionIdentity } from "../../state/decision.js";
import { REQUESTS_LISTED, requestRefusal, type RequestChangeResult, type RequestsPort, type RequestsResult } from "../../state/requests.js";

/** Open to a viewer. */
export const REQUEST_READ_METHODS = ["request.list", "request.get", "requestFlow.get"] as const;

/** Kept apart from the dashboard's other lists so none widens another. Only
    a full-scope connection sends them, and the daemon refuses any other. */
export const REQUEST_ADMIN_METHODS = ["request.decide", "request.cancel", "request.retry"] as const;

export type RequestMethod = (typeof REQUEST_READ_METHODS)[number] | (typeof REQUEST_ADMIN_METHODS)[number];

type Live = Readonly<{ connection: ControlConnection; identity: ConnectionIdentity | null }>;

export function requestAllowed(method: string, connectionScope: AccessDeviceScope, identity: ConnectionIdentity | null): method is RequestMethod {
  return (REQUEST_READ_METHODS as readonly string[]).includes(method)
    || ((REQUEST_ADMIN_METHODS as readonly string[]).includes(method) && connectionScope === "full" && identity?.scope === "full");
}

function failureMessage(error: unknown, what: string): string {
  if (!(error instanceof TermLoopControlError)) return `${what} could not be sent.`;
  if (error.code === "capabilityDenied") return "The server does not allow this device to do that.";
  if (error.code === "methodNotFound") return "This server runs an older version without requests.";
  if (error.code === "notFound") return "The server no longer has this request.";
  if (error.code === "conflict") return "The request moved on meanwhile. Look at it again.";
  if (error.code === undefined || error.code === "serviceBusy") return "The server did not answer. Look at the request before trying again.";
  const detail = cleanLine(error.message, 600);
  return detail ? `${what} failed: ${detail}` : `${what} failed.`;
}

/** The requests port on one live connection. */
export function daemonRequests(current: () => Live | null): RequestsPort {
  const call = async <M extends RequestMethod>(what: string, method: M, params: ParamsFor<M>): Promise<RequestsResult<ResultFor<M>>> => {
    const live = current();
    if (!live) return { ok: false, message: "Not connected to the TermLoop server." };
    if (!requestAllowed(method, live.connection.scope, live.identity)) return { ok: false, message: "This device can only view." };
    try {
      return { ok: true, value: await live.connection.call(method, params) };
    } catch (error) {
      return { ok: false, message: failureMessage(error, what) };
    }
  };
  const acted = (result: RequestsResult<ResultFor<"request.decide">>): RequestChangeResult => {
    if (!result.ok) return result;
    const { request, refusal } = result.value;
    return request && refusal === undefined ? { ok: true, value: request } : { ok: false, message: requestRefusal(refusal), ...(request ? { standing: request } : {}) };
  };
  return {
    list: async (projectId) => {
      const result = await call("Reading the requests", "request.list", { projectId, limit: REQUESTS_LISTED });
      return result.ok ? { ok: true, value: result.value.requests } : result;
    },
    get: async (requestId) => {
      const result = await call("Reading the request", "request.get", { requestId });
      return result.ok ? { ok: true, value: result.value.request } : result;
    },
    flow: async (projectId) => {
      const result = await call("Reading the way of requests", "requestFlow.get", { projectId });
      return result.ok ? { ok: true, value: result.value.flow } : result;
    },
    decide: async (requestId, definitionId, decision, text) => acted(await call(decision === "approve" ? "Approving" : "Asking for a change", "request.decide", { requestId, definitionId, decision, ...(text === undefined ? {} : { text: text.trim() }) })),
    cancel: async (requestId) => acted(await call("Cancelling", "request.cancel", { requestId })),
    retry: async (requestId) => acted(await call("Trying again", "request.retry", { requestId })),
  };
}
