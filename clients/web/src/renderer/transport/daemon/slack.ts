import { TermLoopControlError, type AccessDeviceScope, type ParamsFor, type ResultFor } from "@termloop/contract/current";
import type { ControlConnection } from "../../access/access-connection.js";
import { cleanLine } from "../../model/untrusted.js";
import type { ConnectionIdentity } from "../../state/decision.js";
import type { SlackPort, SlackResult, SlackStatus } from "../../state/slack.js";

/** Open to a viewer. */
export const SLACK_READ_METHODS = ["slack.status"] as const;

/** Kept apart from the dashboard's other lists so none widens another. Only
    a full-scope connection sends them, and the daemon refuses any other. */
export const SLACK_ADMIN_METHODS = ["slack.connect", "slack.disconnect", "slack.channels", "slack.people", "slack.linkPut", "slack.linkRemove"] as const;

export type SlackMethod = (typeof SLACK_READ_METHODS)[number] | (typeof SLACK_ADMIN_METHODS)[number];

type Live = Readonly<{ connection: ControlConnection; identity: ConnectionIdentity | null }>;

export function slackAllowed(method: string, connectionScope: AccessDeviceScope, identity: ConnectionIdentity | null): method is SlackMethod {
  return (SLACK_READ_METHODS as readonly string[]).includes(method)
    || ((SLACK_ADMIN_METHODS as readonly string[]).includes(method) && connectionScope === "full" && identity?.scope === "full");
}

function failureMessage(error: unknown, what: string): string {
  if (!(error instanceof TermLoopControlError)) return `${what} could not be sent.`;
  if (error.code === "capabilityDenied") return "The server does not allow this device to do that.";
  if (error.code === "methodNotFound") return "This server runs an older version without Slack.";
  if (error.code === undefined || error.code === "serviceBusy") return "The server did not answer. Check the state here before trying again.";
  const detail = cleanLine(error.message, 600);
  return detail ? `${what} failed: ${detail}` : `${what} failed.`;
}

/** The Slack port on one live connection. */
export function daemonSlack(current: () => Live | null): SlackPort {
  const call = async <M extends SlackMethod>(what: string, method: M, params: ParamsFor<M>): Promise<SlackResult<ResultFor<M>>> => {
    const live = current();
    if (!live) return { ok: false, message: "Not connected to the TermLoop server." };
    if (!slackAllowed(method, live.connection.scope, live.identity)) return { ok: false, message: "This device can only view." };
    try {
      return { ok: true, value: await live.connection.call(method, params) };
    } catch (error) {
      return { ok: false, message: failureMessage(error, what) };
    }
  };
  const changed = (result: SlackResult<ResultFor<"slack.connect">>): SlackResult<SlackStatus> => result.ok ? { ok: true, value: result.value.status } : result;
  return {
    status: () => call("Reading the Slack connection", "slack.status", {}),
    connect: async (botToken, appToken) => changed(await call("Connecting Slack", "slack.connect", { botToken: botToken.trim(), appToken: appToken.trim() })),
    disconnect: async () => changed(await call("Disconnecting Slack", "slack.disconnect", {})),
    channels: (query) => call("Reading the channels", "slack.channels", query.trim() ? { query: query.trim() } : {}),
    people: (channelId) => call("Reading the people", "slack.people", { channelId }),
    putLink: async (projectId, channelId, approverIds) => changed(await call("Saving the channel", "slack.linkPut", { projectId, channelId, approverIds: [...approverIds] })),
    removeLink: async (channelId) => changed(await call("Removing the channel", "slack.linkRemove", { channelId })),
  };
}
