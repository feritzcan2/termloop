import { TermLoopControlError } from "@termloop/contract/current";
import type { ControlConnection } from "../../access/access-connection.js";
import { cleanLine } from "../../model/untrusted.js";
import type { RunsPort, RunsResult } from "../../state/runs.js";

/** Both open to a viewer, and the only methods this port sends. */
export const RUN_METHODS = ["agentRun.list", "agentRun.get"] as const;

type Live = Readonly<{ connection: ControlConnection }>;

function failure(error: unknown): Readonly<{ ok: false; message: string }> {
  if (!(error instanceof TermLoopControlError)) return { ok: false, message: "The runs could not be read." };
  if (error.code === "capabilityDenied") return { ok: false, message: "The server does not allow this device to do that." };
  if (error.code === "methodNotFound") return { ok: false, message: "This server runs an older version that does not list runs." };
  if (error.code === "notFound") return { ok: false, message: "The server has no such run. It keeps the newest ones only." };
  if (error.code === undefined || error.code === "serviceBusy") return { ok: false, message: "The server did not answer." };
  const detail = cleanLine(error.message, 600);
  return { ok: false, message: detail ? `Reading the runs failed: ${detail}` : "Reading the runs failed." };
}

/** The runs on one live connection. */
export function daemonRuns(current: () => Live | null): RunsPort {
  const attempt = async <T>(read: (connection: ControlConnection) => Promise<T>): Promise<RunsResult<T>> => {
    const live = current();
    if (!live) return { ok: false, message: "Not connected to the TermLoop server." };
    try {
      return { ok: true, value: await read(live.connection) };
    } catch (error) {
      return failure(error);
    }
  };
  return {
    list: ({ projectId, agentId, taskId, result }, page) => attempt((connection) => connection.call("agentRun.list", {
      ...page, ...(projectId ? { projectId } : {}), ...(agentId ? { teamAgentId: agentId } : {}), ...(taskId ? { taskId } : {}), ...(result ? { result } : {}),
    })),
    get: (run) => attempt((connection) => connection.call("agentRun.get", run)),
  };
}
