import { TermLoopControlError, type AccessDeviceScope } from "@termloop/contract/current";
import type { ControlConnection } from "../../access/access-connection.js";
import { cleanLine } from "../../model/untrusted.js";
import { cancelRefusal, startRefusal, type AgentWorkPort } from "../../state/agent-work.js";
import type { ConnectionIdentity } from "../../state/decision.js";

/** Open to a viewer. */
export const AGENT_WORK_READ_METHODS = ["agentWork.list"] as const;

/** Kept apart from the dashboard's other lists so none widens another. Only
    a full-scope connection sends them, and the daemon refuses any other. */
export const AGENT_WORK_ADMIN_METHODS = ["agentWork.start", "agentWork.cancel"] as const;

export type AgentWorkMethod = (typeof AGENT_WORK_READ_METHODS)[number] | (typeof AGENT_WORK_ADMIN_METHODS)[number];

type Live = Readonly<{ connection: ControlConnection; identity: ConnectionIdentity | null }>;

const NOT_CONNECTED = { ok: false, message: "Not connected to the TermLoop server." } as const;
const VIEW_ONLY = { ok: false, message: "This device can only view, so it cannot ask agents for work." } as const;

export function agentWorkAllowed(method: string, connectionScope: AccessDeviceScope, identity: ConnectionIdentity | null): method is AgentWorkMethod {
  return (AGENT_WORK_READ_METHODS as readonly string[]).includes(method)
    || ((AGENT_WORK_ADMIN_METHODS as readonly string[]).includes(method) && connectionScope === "full" && identity?.scope === "full");
}

function failure(error: unknown, what: string): Readonly<{ ok: false; message: string }> {
  if (!(error instanceof TermLoopControlError)) return { ok: false, message: `${what} could not be sent.` };
  if (error.code === "capabilityDenied") return { ok: false, message: "The server does not allow this device to do that." };
  if (error.code === "methodNotFound") return { ok: false, message: "This server runs an older version that takes no work requests." };
  if (error.code === "conflict") return { ok: false, message: "It moved on meanwhile. Look at it again." };
  if (error.code === undefined || error.code === "serviceBusy") return { ok: false, message: "The server did not answer. Check the list before trying again." };
  const detail = cleanLine(error.message, 600);
  return { ok: false, message: detail ? `${what} failed: ${detail}` : `${what} failed.` };
}

/** The agent work port on one live connection. */
export function daemonAgentWork(current: () => Live | null): AgentWorkPort {
  return {
    list: async (projectId) => {
      const live = current();
      if (!live) return NOT_CONNECTED;
      try {
        return { ok: true, value: (await live.connection.call("agentWork.list", { projectId })).work };
      } catch (error) {
        return failure(error, "Reading the work requests");
      }
    },
    start: async (requestId, draft) => {
      const live = current();
      if (!live) return NOT_CONNECTED;
      if (!agentWorkAllowed("agentWork.start", live.connection.scope, live.identity)) return VIEW_ONLY;
      try {
        const { accepted, refusal, work } = await live.connection.call("agentWork.start", {
          ...draft, requestId, source: "dashboard", title: draft.title.trim(), instructions: draft.instructions.trim(),
        });
        return accepted && work ? { ok: true, value: work } : { ok: false, message: startRefusal(refusal) };
      } catch (error) {
        return failure(error, "Asking for the work");
      }
    },
    cancel: async (projectId, id, expectedState) => {
      const live = current();
      if (!live) return NOT_CONNECTED;
      if (!agentWorkAllowed("agentWork.cancel", live.connection.scope, live.identity)) return VIEW_ONLY;
      try {
        const { cancelled, refusal, work } = await live.connection.call("agentWork.cancel", { projectId, id, expectedState });
        return cancelled ? { ok: true, value: work } : { ok: false, message: cancelRefusal(refusal) };
      } catch (error) {
        return failure(error, "Cancelling");
      }
    },
  };
}
