import { TermLoopControlError, type AccessDeviceScope, type ParamsFor, type ResultFor } from "@termloop/contract/current";
import type { ControlConnection } from "../../access/access-connection.js";
import { cleanLine } from "../../model/untrusted.js";
import type { ConnectionIdentity } from "../../state/decision.js";
import { agentChoices } from "../../state/server-readiness.js";
import type { TeamPort, TeamResult } from "../../state/team.js";

/** The Team pages' one read open to a viewer. */
export const TEAM_READ_METHODS = ["agent.capabilityList"] as const;

/** The Team pages' other methods, kept apart from the dashboard's reads and
    its other writes so no list widens another. Only a connection the daemon
    reported as full scope sends any of them, and the daemon refuses every
    one for a read-only device. */
export const TEAM_ADMIN_METHODS = [
  "agent.authStatusList",
  "playbook.evaluationHistory",
  "teamAgent.create",
  "teamAgent.update",
  "teamAgent.delete",
] as const;

export type TeamMethod = (typeof TEAM_READ_METHODS)[number] | (typeof TEAM_ADMIN_METHODS)[number];

type Live = Readonly<{ connection: ControlConnection; identity: ConnectionIdentity | null }>;

function fullScope(connectionScope: AccessDeviceScope, identity: ConnectionIdentity | null): boolean {
  return connectionScope === "full" && identity?.scope === "full";
}

export function teamAllowed(method: string, connectionScope: AccessDeviceScope, identity: ConnectionIdentity | null): method is TeamMethod {
  return (TEAM_READ_METHODS as readonly string[]).includes(method)
    || ((TEAM_ADMIN_METHODS as readonly string[]).includes(method) && fullScope(connectionScope, identity));
}

class TeamRefused extends Error {
  constructor(method: string) {
    super(`the dashboard does not send ${method} on this connection`);
    this.name = "TeamRefused";
  }
}

function send<M extends TeamMethod>(live: Live, method: M, params: ParamsFor<M>): Promise<ResultFor<M>> {
  return teamAllowed(method, live.connection.scope, live.identity)
    ? live.connection.call(method, params)
    : Promise.reject(new TeamRefused(method));
}

/** What a refused call means for the person. The daemon's own message for a
    refused agent edit is fixed copy written for them. */
function teamFailure(error: unknown, what: string): Readonly<{ ok: false; message: string; conflict?: boolean }> {
  if (error instanceof TeamRefused) return { ok: false, message: "This device can only view." };
  if (error instanceof TermLoopControlError) {
    if (error.code === "capabilityDenied") return { ok: false, message: "The server does not allow this device to do that." };
    if (error.code === "conflict") return { ok: false, conflict: true, message: "Someone changed the agents meanwhile. Nothing was saved." };
    if (error.code === "notFound") return { ok: false, message: "The server no longer has this agent." };
    if (error.code === undefined || error.code === "serviceBusy") return { ok: false, message: "The server did not answer. Check the agent before trying again." };
    const detail = cleanLine(error.message, 600);
    return { ok: false, message: detail ? `${what} failed: ${detail}` : `${what} failed.` };
  }
  return { ok: false, message: `${what} could not be sent.` };
}

/** The Team port on one live connection. `onChanged` asks the dashboard to
    reload after a write, or after one lost to a newer list. */
export function daemonTeam(current: () => Live | null, onChanged: () => void): TeamPort {
  const attempt = async <T>(what: string, run: (live: Live) => Promise<T>): Promise<TeamResult<T>> => {
    const live = current();
    if (!live) return { ok: false, message: "Not connected to the TermLoop server." };
    try {
      return { ok: true, value: await run(live) };
    } catch (error) {
      return teamFailure(error, what);
    }
  };
  const write = async <T>(what: string, run: (live: Live) => Promise<T>): Promise<TeamResult<T>> => {
    const result = await attempt(what, run);
    onChanged();
    return result;
  };
  return {
    runtimes: () => attempt("Reading the agent programs", async (live) => {
      const signInKnown = fullScope(live.connection.scope, live.identity);
      const [capabilities, auth] = await Promise.all([
        send(live, "agent.capabilityList", {}),
        signInKnown ? send(live, "agent.authStatusList", {}).catch(() => null) : null,
      ]);
      return { agents: agentChoices(capabilities, auth), signInKnown };
    }),
    runs: (projectIds) => attempt("Reading the runs", async (live) => {
      const entries = [];
      for (const projectId of projectIds) entries.push(...(await send(live, "playbook.evaluationHistory", { projectId })).entries);
      return entries.sort((left, right) => right.startedAtEpochMs - left.startedAtEpochMs);
    }),
    save: (id, draft, expectedRevision) => write("Saving the agent", (live) => id === null
      ? send(live, "teamAgent.create", { ...draft, permission: "read", expectedRevision })
      : send(live, "teamAgent.update", { id, ...draft, permission: "read", expectedRevision })),
    remove: (id, expectedRevision) => write("Deleting the agent", async (live) => {
      await send(live, "teamAgent.delete", { id, expectedRevision });
      return null;
    }),
  };
}
