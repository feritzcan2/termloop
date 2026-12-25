import { TermLoopControlError, type AccessDeviceScope } from "@termloop/contract/current";
import type { ControlConnection } from "../../access/access-connection.js";
import { cleanLine } from "../../model/untrusted.js";
import type { ConnectionIdentity } from "../../state/decision.js";
import { agentRules, sameAgentRules, type RunEnvironmentPort } from "../../state/run-environment.js";

/** Open to a viewer, like the rest of a Project's settings. */
export const RUN_ENVIRONMENT_READ_METHODS = ["project.runEnvironmentGet"] as const;

/** Kept apart from the dashboard's other lists so none widens another. Only
    a full-scope connection sends it, and the daemon refuses it for any other. */
export const RUN_ENVIRONMENT_ADMIN_METHODS = ["project.runEnvironmentSet", "project.runEnvironmentRetry", "project.agentDockerSet"] as const;

export type RunEnvironmentMethod = (typeof RUN_ENVIRONMENT_READ_METHODS)[number] | (typeof RUN_ENVIRONMENT_ADMIN_METHODS)[number];

type Live = Readonly<{ connection: ControlConnection; identity: ConnectionIdentity | null }>;

const NOT_CONNECTED = { ok: false, message: "Not connected to the TermLoop server." } as const;

const VIEWER = { ok: false, message: "This device can only view, so it cannot change settings." } as const;

export function runEnvironmentAllowed(method: string, connectionScope: AccessDeviceScope, identity: ConnectionIdentity | null): method is RunEnvironmentMethod {
  return (RUN_ENVIRONMENT_READ_METHODS as readonly string[]).includes(method)
    || ((RUN_ENVIRONMENT_ADMIN_METHODS as readonly string[]).includes(method) && connectionScope === "full" && identity?.scope === "full");
}

function failure(error: unknown, what: string): Readonly<{ ok: false; message: string }> {
  if (!(error instanceof TermLoopControlError)) return { ok: false, message: `${what} could not be sent.` };
  if (error.code === "capabilityDenied") return { ok: false, message: "The server does not allow this device to do that." };
  if (error.code === "methodNotFound") return { ok: false, message: "This server runs an older version that cannot do that." };
  if (error.code === "conflict") return { ok: false, message: "The settings changed on the server meanwhile. Nothing was saved; try again." };
  if (error.code === undefined || error.code === "serviceBusy") return { ok: false, message: "The server did not answer. Check the settings before trying again." };
  const detail = cleanLine(error.message, 600);
  return { ok: false, message: detail ? `${what} failed: ${detail}` : `${what} failed.` };
}

/** The run environment port on one live connection. */
export function daemonRunEnvironment(current: () => Live | null): RunEnvironmentPort {
  return {
    read: async (projectId) => {
      const live = current();
      if (!live) return NOT_CONNECTED;
      try {
        const { configuration, runtime, automation, setUp, agentDocker, cache } = await live.connection.call("project.runEnvironmentGet", { projectId });
        return { ok: true, value: { configuration, runtime, ...(automation ? { automation } : {}), ...(setUp ? { setUp } : {}), ...(agentDocker ? { agentDocker } : {}), ...(cache ? { cache } : {}) } };
      } catch (error) {
        return failure(error, "Reading how far the Project is");
      }
    },
    retry: async (projectId, takeOver) => {
      const live = current();
      if (!live) return NOT_CONNECTED;
      if (!runEnvironmentAllowed("project.runEnvironmentRetry", live.connection.scope, live.identity)) return VIEWER;
      try {
        return { ok: true, value: await live.connection.call("project.runEnvironmentRetry", { projectId, ...(takeOver ? { takeOver } : {}) }) };
      } catch (error) {
        return failure(error, "Trying again");
      }
    },
    setAgentDocker: async (projectId, on) => {
      const live = current();
      if (!live) return NOT_CONNECTED;
      if (!runEnvironmentAllowed("project.agentDockerSet", live.connection.scope, live.identity)) return VIEWER;
      try {
        return { ok: true, value: (await live.connection.call("project.agentDockerSet", { projectId, on })).agentDocker };
      } catch (error) {
        return failure(error, "Changing this");
      }
    },
    saveRules: async (projectId, base, next) => {
      const live = current();
      if (!live) return NOT_CONNECTED;
      const { connection, identity } = live;
      if (!runEnvironmentAllowed("project.runEnvironmentSet", connection.scope, identity)) return VIEWER;
      try {
        // The revision moves with every change on the server, so it is read
        // again; what must not have changed are these rules.
        const { configuration: saved, stateRevision } = await connection.call("project.runEnvironmentGet", { projectId });
        if (!sameAgentRules(agentRules(saved), base)) return { ok: false, message: "Someone else changed this meanwhile. Nothing was saved; reload the page to see it." };
        // Only what must be sent: the server keeps the rest as it has it, and
        // so goes on to look after an environment it made itself.
        const { enabled, image, network, memoryMb, cpus, commandTimeoutSeconds, totalSeconds, setupCommands } = saved;
        const result = await connection.call("project.runEnvironmentSet", { expectedRevision: stateRevision, configuration: { projectId, enabled, image, network, memoryMb, cpus, commandTimeoutSeconds, totalSeconds, setupCommands, ...next } });
        return { ok: true, value: result.configuration };
      } catch (error) {
        return failure(error, "Saving");
      }
    },
  };
}
