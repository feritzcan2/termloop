import { TermLoopControlError, type AccessDeviceScope, type DeveloperListResult } from "@termloop/contract/current";
import type { ControlConnection } from "../../access/access-connection.js";
import { cleanLine } from "../../model/untrusted.js";
import type { ConnectionIdentity } from "../../state/decision.js";
import type { DevelopersPort } from "../../state/developers.js";
import type { SetupResult } from "../../state/project-setup.js";

/** The methods this port sends, and only on a connection the daemon
    reported as full scope. */
export function switchAllowed(connectionScope: AccessDeviceScope, identity: ConnectionIdentity | null): boolean {
  return connectionScope === "full" && identity?.scope === "full";
}

function switchFailure(error: unknown, refused: string): string {
  if (!(error instanceof TermLoopControlError)) return "The change could not be sent.";
  if (error.code === "capabilityDenied") return `The server does not allow this device to ${refused}.`;
  if (error.code === "methodNotFound") return "This server is older and cannot do this yet.";
  if (error.code === "notFound") return "The server does not know this developer any more.";
  if (error.code === undefined || error.code === "serviceBusy") return "The server did not answer. Check the list before trying again.";
  const detail = cleanLine(error.message, 600);
  return detail ? `The server refused it: ${detail}` : "The server refused it.";
}

/** The developers port on one live connection. `onChanged` asks the dashboard
    to reload after an attempt. */
export function daemonDevelopers(
  current: () => Readonly<{ connection: ControlConnection; identity: ConnectionIdentity | null }> | null,
  onChanged: () => void,
): DevelopersPort {
  const send = async (refused: string, call: (connection: ControlConnection) => Promise<DeveloperListResult>): Promise<SetupResult<DeveloperListResult>> => {
    const live = current();
    if (!live) return { ok: false, message: "Not connected to the TermLoop server." };
    if (!switchAllowed(live.connection.scope, live.identity)) return { ok: false, message: `This device can only view, so it cannot ${refused}.` };
    try {
      return { ok: true, value: await call(live.connection) };
    } catch (error) {
      return { ok: false, message: switchFailure(error, refused) };
    } finally {
      onChanged();
    }
  };
  return {
    setEnabled: (projectId, login, enabled) => send("turn developers on or off", (connection) => connection.call("developer.setEnabled", { projectId, login, enabled })),
    setContact: (projectId, login, service, name) => send("change a contact", (connection) => connection.call("developer.contactSet", { projectId, login, service, ...name === null ? {} : { name } })),
  };
}
