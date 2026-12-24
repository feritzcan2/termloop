import type { SlackLink, SlackPerson, SlackStatus } from "../state/slack.js";
import { cleanLine, httpsUrl } from "./untrusted.js";

/** An https address on slack.com or a workspace below it, or null for
    anything else. */
export function slackUrl(value: string | null | undefined): string | null {
  const href = httpsUrl(value);
  if (!href) return null;
  const { hostname, port } = new URL(href);
  return !port && (hostname === "slack.com" || hostname.endsWith(".slack.com")) ? href : null;
}

export function channelLabel(name: string): string {
  return `#${cleanLine(name, 100).replace(/^#+/, "") || "unnamed"}`;
}

export function personName(person: Readonly<{ name: string }>): string {
  return cleanLine(person.name, 100) || "Somebody";
}

/** The bot as it is mentioned in Slack. */
export function botMention(status: SlackStatus | null): string {
  const name = cleanLine(status?.botName, 100).replace(/^@+/, "");
  return name ? `@${name}` : "the bot";
}

export type SlackStanding = Readonly<{ label: string; tone: "passed" | "waiting" | "blocked" }>;

export function slackStanding(status: SlackStatus): SlackStanding {
  switch (status.state) {
    case "connected":
      return { label: "Connected", tone: "passed" };
    case "connecting":
      return { label: "Connecting…", tone: "waiting" };
    case "notConnected":
      return { label: "Not connected", tone: "waiting" };
    case "disconnected":
      return { label: "Not working", tone: "blocked" };
    default:
      return { label: "Unknown", tone: "waiting" };
  }
}

/** What is wrong with the connection and what an admin does about it, or null
    while nothing is. `needsKeys`: only new keys help. */
export function slackProblem(status: SlackStatus): Readonly<{ text: string; needsKeys: boolean }> | null {
  switch (status.reason) {
    case undefined:
      return status.state === "disconnected" ? { text: "The connection to Slack ended. The server tries again by itself.", needsKeys: false } : null;
    case "tokenRejected":
      return { text: "Slack no longer accepts the keys. The app was removed from the workspace, or a key was revoked. Install the app again and paste its keys.", needsKeys: true };
    case "scopeMissing": {
      const scopes = (status.missingScopes ?? []).map((scope) => cleanLine(scope, 100)).filter(Boolean).join(", ");
      return { text: `The app lacks ${scopes ? `these permissions: ${scopes}` : "a permission"}. Add ${scopes ? "them" : "it"} in Slack under "OAuth & Permissions", install the app again and paste its keys.`, needsKeys: true };
    }
    case "unreachable":
      return { text: "The server cannot reach Slack and keeps trying. Check that it may open connections to slack.com.", needsKeys: false };
    case "storedUnreadable":
      return { text: "The server cannot read the stored keys. Paste them again.", needsKeys: true };
    case "rateLimited":
      return { text: "Slack asked the server to wait. It goes on by itself.", needsKeys: false };
    default:
      return { text: "Slack does not work, for a reason this page does not know.", needsKeys: false };
  }
}

/** Those who may approve and are not listed in the channel any more stay
    choosable, or saving would drop them unseen. */
export function choosablePeople(people: readonly SlackPerson[], approvers: readonly SlackPerson[]): readonly SlackPerson[] {
  return [...approvers.filter((approver) => !people.some((person) => person.id === approver.id)), ...people];
}

/** The people who approve requests from a Project's channel, or null when that
    is not known. */
export function approversOf(status: SlackStatus | null, projectId: string, channelId: string | undefined): readonly SlackPerson[] | null {
  return status?.links.find((link: SlackLink) => link.projectId === projectId && link.channelId === channelId)?.approvers ?? null;
}
