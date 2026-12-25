import { TermLoopControlError, type AccessDeviceScope, type ParamsFor, type ResultFor } from "@termloop/contract/current";
import type { ControlConnection } from "../../access/access-connection.js";
import { cleanLine } from "../../model/untrusted.js";
import type { ConnectionIdentity } from "../../state/decision.js";
import type { AgentSetupPort } from "../../state/agent-setup.js";
import { agentChoices } from "../../state/server-readiness.js";
import type { TeamPort, TeamResult } from "../../state/team.js";

/** The one read of the agent and server pages open to a viewer. */
export const TEAM_READ_METHODS = ["agent.capabilityList"] as const;

/** Their other reads and few writes, kept apart from the
    dashboard's own so no list widens another. Only a connection the daemon
    reported as full scope sends any of them, and the daemon refuses every
    one for a read-only device. */
export const TEAM_ADMIN_METHODS = [
  "agent.authStatusList",
  "agent.install",
  "agent.authStart",
  "agent.authGet",
  "agent.authCancel",
  "agent.authSubmitCode",
  "outsideTool.list",
  "outsideTool.update",
  "playbook.actionRunAgain",
  "playbook.checkAgain",
  "playbook.tryStep",
  "playbook.tryAction",
  "playbook.stepTrialSet",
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

/** What a refused call means for the person. */
function teamFailure(error: unknown, what: string): Readonly<{ ok: false; message: string }> {
  if (error instanceof TeamRefused) return { ok: false, message: "This device can only view." };
  if (error instanceof TermLoopControlError) {
    if (error.code === "capabilityDenied") return { ok: false, message: "The server does not allow this device to do that." };
    if (error.code === "methodNotFound") return { ok: false, message: "This server runs an older version without this." };
    if (error.code === "conflict") return { ok: false, message: "Somebody changed this meanwhile. Nothing was saved; check again." };
    if (error.code === "notFound") return { ok: false, message: "The server no longer has it." };
    if (error.code === undefined || error.code === "serviceBusy") return { ok: false, message: "The server did not answer." };
    const detail = cleanLine(error.message, 600);
    return { ok: false, message: detail ? `${what} failed: ${detail}` : `${what} failed.` };
  }
  return { ok: false, message: `${what} could not be sent.` };
}

/** How the server marks what it says about a setup. The rest is a sentence
    written for the person. */
const SETUP_REFUSAL = "terminal failed: ";

/** Setting up agent programs. The code is only passed on. */
function daemonAgentSetup(attempt: <T>(what: string, run: (live: Live) => Promise<T>) => Promise<TeamResult<T>>): AgentSetupPort {
  const step = async <T>(what: string, run: (live: Live) => Promise<T>): Promise<TeamResult<T>> => {
    const result = await attempt(what, run);
    const said = result.ok ? -1 : result.message.indexOf(SETUP_REFUSAL);
    return result.ok || said < 0 ? result : { ok: false, message: result.message.slice(said + SETUP_REFUSAL.length) };
  };
  return {
    start: ({ agentId, accountId }, action) => action === "install"
      ? step("Installing it", (live) => send(live, "agent.install", { agentId, accountId }))
      : step("Signing in", (live) => send(live, "agent.authStart", { agentId, accountId })),
    read: ({ agentId, accountId, operationId }) => step("Following the setup", (live) => send(live, "agent.authGet", { agentId, accountId, operationId })),
    cancel: ({ agentId, accountId, operationId }) => step("Cancelling", (live) => send(live, "agent.authCancel", { agentId, accountId, operationId })),
    submitCode: ({ agentId, accountId, operationId }, code) => step("Sending the code", (live) => send(live, "agent.authSubmitCode", { agentId, accountId, operationId, code })),
  };
}

/** The Team port on one live connection. */
export function daemonTeam(current: () => Live | null): TeamPort {
  const attempt = async <T>(what: string, run: (live: Live) => Promise<T>): Promise<TeamResult<T>> => {
    const live = current();
    if (!live) return { ok: false, message: "Not connected to the TermLoop server." };
    try {
      return { ok: true, value: await run(live) };
    } catch (error) {
      return teamFailure(error, what);
    }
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
    agentSetup: daemonAgentSetup(attempt),
    outsideTools: (refresh) => attempt("Reading the tools", (live) => send(live, "outsideTool.list", refresh ? { refresh } : {})),
    allowOutsideTools: (allowed, expectedRevision, allowedServices) => attempt("Saving the tools", (live) => send(live, "outsideTool.update", { allowed: [...allowed], expectedRevision, ...(allowedServices ? { allowedServices: [...allowedServices] } : {}) })),
    checkAgain: (projectId, taskId, milestoneId) => attempt("Trying it again", async (live) => {
      await send(live, "playbook.checkAgain", { projectId, taskId, milestoneId });
      return null;
    }),
    tryStep: (projectId, taskId, milestoneId) => attempt("Running the trial", async (live) => {
      await send(live, "playbook.tryStep", { projectId, taskId, milestoneId });
      return null;
    }),
    tryAction: (projectId, taskId, milestoneId, answer, kind) => attempt("Running the trial", async (live) => {
      await send(live, "playbook.tryAction", { projectId, taskId, milestoneId, answer, kind });
      return null;
    }),
    setStepTrial: (projectId, milestoneId, action, on) => attempt(on ? "Turning the trial on" : "Turning the trial off", async (live) => {
      await send(live, "playbook.stepTrialSet", { projectId, milestoneId, ...action ?? {}, on });
      return null;
    }),
    actAgain: (projectId, actionRunId) => attempt("Trying it again", async (live) => {
      await send(live, "playbook.actionRunAgain", { projectId, actionRunId });
      return null;
    }),
  };
}
