import { TermLoopControlError, type AccessDeviceScope, type ParamsFor, type ResultFor } from "@termloop/contract/current";
import type { ControlConnection } from "../../access/access-connection.js";
import { cleanLine } from "../../model/untrusted.js";
import type { ConnectionIdentity } from "../../state/decision.js";
import { sameRunEnvironment, warmRefusal, type RunEnvironmentPort, type RunEnvironmentResult } from "../../state/run-environment.js";

/** Open to a viewer, like the rest of a Project's settings. */
export const RUN_ENVIRONMENT_READ_METHODS = ["project.runEnvironmentGet"] as const;

/** Kept apart from the dashboard's other lists so none widens another. Only
    a full-scope connection sends it, and the daemon refuses it for any other. */
export const RUN_ENVIRONMENT_ADMIN_METHODS = ["project.runEnvironmentSet", "project.runCacheWarm", "project.runEnvironmentDetect", "project.runEnvironmentSetUp", "project.runEnvironmentSetUpCancel"] as const;

export type RunEnvironmentMethod = (typeof RUN_ENVIRONMENT_READ_METHODS)[number] | (typeof RUN_ENVIRONMENT_ADMIN_METHODS)[number];

type Live = Readonly<{ connection: ControlConnection; identity: ConnectionIdentity | null }>;

const NOT_CONNECTED = { ok: false, message: "Not connected to the TermLoop server." } as const;

type SetUpMethod = "project.runEnvironmentDetect" | "project.runEnvironmentSetUp" | "project.runEnvironmentSetUpCancel";

const TOO_OLD = { ok: false, message: "This server runs an older version that cannot set it up by itself." } as const;

export function runEnvironmentAllowed(method: string, connectionScope: AccessDeviceScope, identity: ConnectionIdentity | null): method is RunEnvironmentMethod {
  return (RUN_ENVIRONMENT_READ_METHODS as readonly string[]).includes(method)
    || ((RUN_ENVIRONMENT_ADMIN_METHODS as readonly string[]).includes(method) && connectionScope === "full" && identity?.scope === "full");
}

function failure(error: unknown, what: string): Readonly<{ ok: false; message: string }> {
  if (!(error instanceof TermLoopControlError)) return { ok: false, message: `${what} could not be sent.` };
  if (error.code === "capabilityDenied") return { ok: false, message: "The server does not allow this device to do that." };
  if (error.code === "methodNotFound") return { ok: false, message: "This server runs an older version that cannot run commands for agents." };
  if (error.code === "conflict") return { ok: false, message: "The settings changed on the server meanwhile. Nothing was saved; try again." };
  if (error.code === undefined || error.code === "serviceBusy") return { ok: false, message: "The server did not answer. Check the settings before trying again." };
  const detail = cleanLine(error.message, 600);
  return { ok: false, message: detail ? `${what} failed: ${detail}` : `${what} failed.` };
}

/** The run environment port on one live connection. */
export function daemonRunEnvironment(current: () => Live | null): RunEnvironmentPort {
  /** Null when the server does not know the method. */
  const forSetUp = async <M extends SetUpMethod>(method: M, params: ParamsFor<M>, what: string): Promise<RunEnvironmentResult<ResultFor<M>> | null> => {
    const live = current();
    if (!live) return NOT_CONNECTED;
    if (!runEnvironmentAllowed(method, live.connection.scope, live.identity)) return { ok: false, message: "This device can only view, so it cannot set up the run environment." };
    try {
      return { ok: true, value: await live.connection.call(method, params) };
    } catch (error) {
      return error instanceof TermLoopControlError && error.code === "methodNotFound" ? null : failure(error, what);
    }
  };
  return {
    read: async (projectId) => {
      const live = current();
      if (!live) return NOT_CONNECTED;
      try {
        const { configuration, runtime, cache, setUp } = await live.connection.call("project.runEnvironmentGet", { projectId });
        return { ok: true, value: { configuration, runtime, ...(cache ? { cache } : {}), ...(setUp ? { setUp } : {}) } };
      } catch (error) {
        return failure(error, "Reading the run environment");
      }
    },
    save: async (base, next) => {
      const live = current();
      if (!live) return NOT_CONNECTED;
      const { connection, identity } = live;
      if (!runEnvironmentAllowed("project.runEnvironmentSet", connection.scope, identity)) return { ok: false, message: "This device can only view, so it cannot change settings." };
      try {
        // The revision moves with every change on the server, so it is read
        // again; what must not have changed is this configuration.
        const saved = await connection.call("project.runEnvironmentGet", { projectId: next.projectId });
        if (!sameRunEnvironment(saved.configuration, base)) return { ok: false, message: "Someone else changed the run environment meanwhile. Nothing was saved; reload the page to see it." };
        const result = await connection.call("project.runEnvironmentSet", { expectedRevision: saved.stateRevision, configuration: next });
        return { ok: true, value: result.configuration };
      } catch (error) {
        return failure(error, "Saving the run environment");
      }
    },
    warmCache: async (projectId) => {
      const live = current();
      if (!live) return NOT_CONNECTED;
      const { connection, identity } = live;
      if (!runEnvironmentAllowed("project.runCacheWarm", connection.scope, identity)) return { ok: false, message: "This device can only view, so it cannot warm the cache." };
      try {
        const { started, reason } = await connection.call("project.runCacheWarm", { projectId });
        return started ? { ok: true, value: null } : { ok: false, message: warmRefusal(reason) ?? "The server did not start it." };
      } catch (error) {
        return failure(error, "Warming the cache");
      }
    },
    detect: async (projectId) => {
      const found = await forSetUp("project.runEnvironmentDetect", { projectId }, "Looking at the repository");
      // A server from before does not know the method.
      return found ?? { ok: true, value: null };
    },
    setUp: async (projectId, proposalHash) => await forSetUp("project.runEnvironmentSetUp", { projectId, proposalHash }, "Setting it up") ?? TOO_OLD,
    cancelSetUp: async (projectId) => await forSetUp("project.runEnvironmentSetUpCancel", { projectId }, "Cancelling the setup") ?? TOO_OLD,
  };
}
