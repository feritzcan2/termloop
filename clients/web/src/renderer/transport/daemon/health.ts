import { TermLoopControlError } from "@termloop/contract/current";
import type { ControlConnection } from "../../access/access-connection.js";
import { cleanLine } from "../../model/untrusted.js";
import type { HealthPort } from "../../state/health.js";

type Live = Readonly<{ connection: ControlConnection }>;

function failure(error: unknown): string {
  if (!(error instanceof TermLoopControlError)) return "The server's health could not be read.";
  if (error.code === "capabilityDenied") return "The server does not allow this device to do that.";
  if (error.code === "methodNotFound") return "This server runs an older version that does not measure its health.";
  if (error.code === undefined || error.code === "serviceBusy") return "The server did not answer.";
  const detail = cleanLine(error.message, 600);
  return detail ? `Reading the server's health failed: ${detail}` : "Reading the server's health failed.";
}

/** The server's health on one live connection. Open to a viewer. */
export function daemonHealth(current: () => Live | null): HealthPort {
  return {
    get: async (span) => {
      const live = current();
      if (!live) return { ok: false, message: "Not connected to the TermLoop server." };
      try {
        return { ok: true, value: await live.connection.call("serverHealth.get", { span }) };
      } catch (error) {
        return { ok: false, message: failure(error) };
      }
    },
  };
}
