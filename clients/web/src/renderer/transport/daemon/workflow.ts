import { TermLoopControlError, type AccessDeviceScope, type ParamsFor, type ResultFor, type WorkflowAssistantResult } from "@termloop/contract/current";
import type { ControlConnection } from "../../access/access-connection.js";
import { cleanLine } from "../../model/untrusted.js";
import type { ConnectionIdentity } from "../../state/decision.js";
import { refusalMessage, type AssistantResult, type WorkflowPort, type WorkflowResult } from "../../state/workflow.js";

/** Open to a viewer. */
export const WORKFLOW_READ_METHODS = ["playbookJob.list", "workflowAssistant.get"] as const;

/** Kept apart from the dashboard's other lists so none widens another. Only
    a full-scope connection sends them, and the daemon refuses any other. */
export const WORKFLOW_ADMIN_METHODS = [
  "workflowAssistant.send", "workflowAssistant.findChangePath", "workflowAssistant.cancel", "workflowAssistant.apply", "workflowAssistant.discard", "workflowAssistant.clear",
  "configuration.versionList", "configuration.versionRestore",
] as const;

export type WorkflowMethod = (typeof WORKFLOW_READ_METHODS)[number] | (typeof WORKFLOW_ADMIN_METHODS)[number];

type Live = Readonly<{ connection: ControlConnection; identity: ConnectionIdentity | null }>;

const NOT_CONNECTED = { ok: false, message: "Not connected to the TermLoop server." } as const;
const VIEW_ONLY = { ok: false, message: "This device can only view." } as const;

export function workflowAllowed(method: string, connectionScope: AccessDeviceScope, identity: ConnectionIdentity | null): method is WorkflowMethod {
  return (WORKFLOW_READ_METHODS as readonly string[]).includes(method)
    || ((WORKFLOW_ADMIN_METHODS as readonly string[]).includes(method) && connectionScope === "full" && identity?.scope === "full");
}

function failureMessage(error: unknown, what: string): string {
  if (!(error instanceof TermLoopControlError)) return `${what} could not be sent.`;
  if (error.code === "capabilityDenied") return "The server does not allow this device to do that.";
  if (error.code === "methodNotFound") return "This server runs an older version without the assistant.";
  if (error.code === "conflict") return "The server changed meanwhile. Nothing was done; look again.";
  if (error.code === "notFound") return "The server no longer has it.";
  if (error.code === undefined || error.code === "serviceBusy") return "The server did not answer. Reload before trying again: it may have been done.";
  const detail = cleanLine(error.message, 600);
  return detail ? `${what} failed: ${detail}` : `${what} failed.`;
}

/** The Workflow port on one live connection. `onChanged` asks the dashboard
    to reload after something that may have changed the workflow. */
export function daemonWorkflow(current: () => Live | null, onChanged: () => void): WorkflowPort {
  const call = async <M extends WorkflowMethod>(what: string, method: M, params: ParamsFor<M>): Promise<WorkflowResult<ResultFor<M>>> => {
    const live = current();
    if (!live) return NOT_CONNECTED;
    if (!workflowAllowed(method, live.connection.scope, live.identity)) return VIEW_ONLY;
    try {
      return { ok: true, value: await live.connection.call(method, params) };
    } catch (error) {
      return { ok: false, message: failureMessage(error, what) };
    }
  };
  const answered = (result: WorkflowResult<WorkflowAssistantResult>): AssistantResult => {
    if (!result.ok) return result;
    const { accepted, refusal, detail, assistant } = result.value;
    return accepted ? { ok: true, value: assistant } : { ok: false, message: refusalMessage(refusal, cleanLine(detail, 600)), standing: assistant };
  };
  return {
    jobs: async (projectId) => {
      const result = await call("Reading the Jobs", "playbookJob.list", { projectId });
      return result.ok ? { ok: true, value: result.value.jobs } : result;
    },
    assistant: async (projectId) => {
      const result = await call("Reading the conversation", "workflowAssistant.get", { projectId });
      return result.ok ? { ok: true, value: result.value.assistant } : result;
    },
    send: async (projectId, text, subject) => answered(await call("The message", "workflowAssistant.send", { projectId, text, ...(subject ? { subject: { kind: subject.kind, id: subject.id } } : {}) })),
    findChangePath: async (projectId) => answered(await call("The request", "workflowAssistant.findChangePath", { projectId })),
    cancel: async (projectId, turnId) => answered(await call("Cancelling", "workflowAssistant.cancel", { projectId, turnId })),
    apply: async (projectId, proposalId) => {
      const result = answered(await call("Applying", "workflowAssistant.apply", { projectId, proposalId }));
      onChanged();
      return result;
    },
    discard: async (projectId, proposalId) => answered(await call("Discarding", "workflowAssistant.discard", { projectId, proposalId })),
    clear: async (projectId) => answered(await call("Clearing", "workflowAssistant.clear", { projectId })),
    versions: (projectId) => call("Reading the versions", "configuration.versionList", { projectId, kind: "playbook", targetId: null }),
    restore: async (projectId, versionId, activeVersionId) => {
      const result = await call("Restoring", "configuration.versionRestore", { projectId, versionId, expectedActiveVersionId: activeVersionId });
      onChanged();
      return result.ok ? { ok: true, value: null } : result;
    },
  };
}
