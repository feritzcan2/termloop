import { TermLoopControlError, type AccessDeviceScope, type PlaybookDto } from "@termloop/contract/current";
import type { ControlConnection } from "../../access/access-connection.js";
import { cleanLine } from "../../model/untrusted.js";
import { namingRemovedActions } from "../../model/workflow-actions.js";
import type { ConnectionIdentity } from "../../state/decision.js";
import type { ChecksResult, WorkflowPort } from "../../state/workflow.js";
import { updatePlaybook } from "./project-settings.js";

/** Open to a viewer. */
export const WORKFLOW_READ_METHODS = ["playbookCheck.list"] as const;

/** Kept apart from the dashboard's other lists so none widens another. Only
    a full-scope connection sends them, and the daemon refuses any other. */
export const WORKFLOW_ADMIN_METHODS = ["playbook.get", "playbook.update", "playbookCheck.save", "playbookCheck.delete"] as const;

export type WorkflowMethod = (typeof WORKFLOW_READ_METHODS)[number] | (typeof WORKFLOW_ADMIN_METHODS)[number];

type Live = Readonly<{ connection: ControlConnection; identity: ConnectionIdentity | null }>;

const NOT_CONNECTED = { ok: false, message: "Not connected to the TermLoop server." } as const;
const VIEW_ONLY = { ok: false, message: "This device can only view, so it cannot change the workflow." } as const;

export function workflowAllowed(method: string, connectionScope: AccessDeviceScope, identity: ConnectionIdentity | null): method is WorkflowMethod {
  return (WORKFLOW_READ_METHODS as readonly string[]).includes(method)
    || ((WORKFLOW_ADMIN_METHODS as readonly string[]).includes(method) && connectionScope === "full" && identity?.scope === "full");
}

function failureMessage(error: unknown, what: string): string {
  if (!(error instanceof TermLoopControlError)) return `${what} could not be sent.`;
  if (error.code === "capabilityDenied") return "The server does not allow this device to do that.";
  if (error.code === "methodNotFound") return "This server runs an older version without saved Checks.";
  if (error.code === "conflict") return "The server was busy with other changes. Nothing was saved; try again.";
  if (error.code === "notFound") return "The server no longer has it.";
  if (error.code === undefined || error.code === "serviceBusy") return "The server did not answer. Reload before trying again: it may have been saved.";
  const detail = cleanLine(error.message, 600);
  return detail ? `${what} failed: ${detail}` : `${what} failed.`;
}

function checksFailure(error: unknown, what: string): ChecksResult<never> {
  return error instanceof TermLoopControlError && error.code === "conflict"
    ? { ok: false, conflict: true, message: "Someone changed the Checks meanwhile. Nothing was saved. Look at them again." }
    : { ok: false, message: failureMessage(error, what) };
}

/** The Workflow port on one live connection. `onChanged` asks the dashboard
    to reload after an attempt to save the steps. */
export function daemonWorkflow(current: () => Live | null, onChanged: () => void): WorkflowPort {
  const list = (live: Live, projectId: string) => live.connection.call("playbookCheck.list", { projectId });
  /** One change of the Checks, and the list as it is afterwards. */
  const change = async (projectId: string, what: string, method: WorkflowMethod, run: (live: Live) => Promise<unknown>) => {
    const live = current();
    if (!live) return NOT_CONNECTED;
    if (!workflowAllowed(method, live.connection.scope, live.identity)) return VIEW_ONLY;
    try {
      await run(live);
    } catch (error) {
      return checksFailure(error, what);
    }
    try {
      return { ok: true, value: await list(live, projectId) } as const;
    } catch {
      return { ok: false, message: "It was changed, but the Checks could not be read again. Reload the page." } as const;
    }
  };
  return {
    checks: async (projectId) => {
      const live = current();
      if (!live) return NOT_CONNECTED;
      try {
        return { ok: true, value: await list(live, projectId) };
      } catch (error) {
        return checksFailure(error, "Reading the Checks");
      }
    },
    save: async (draft) => {
      const live = current();
      if (!live) return NOT_CONNECTED;
      if (!workflowAllowed("playbook.update", live.connection.scope, live.identity)) return VIEW_ONLY;
      const edited = (playbook: PlaybookDto): PlaybookDto => ({
        ...playbook,
        milestones: namingRemovedActions(playbook.milestones, draft.milestones),
        ...(draft.maxStepEntries === undefined ? {} : { maxStepEntries: draft.maxStepEntries }),
      });
      try {
        return await updatePlaybook(live.connection, draft.projectId, draft.revision, edited);
      } catch (error) {
        const refusal = error instanceof TermLoopControlError ? error.playbookExit : undefined;
        return refusal
          ? { ok: false, message: "The server refused this workflow. Nothing was saved.", refusal }
          : { ok: false, message: failureMessage(error, "Saving the workflow") };
      } finally {
        onChanged();
      }
    },
    saveCheck: (projectId, expectedRevision, draft) => change(projectId, "Saving the Check", "playbookCheck.save",
      (live) => live.connection.call("playbookCheck.save", { ...draft, projectId, expectedRevision })),
    deleteCheck: (projectId, expectedRevision, id) => change(projectId, "Deleting the Check", "playbookCheck.delete",
      (live) => live.connection.call("playbookCheck.delete", { projectId, id, expectedRevision })),
  };
}
