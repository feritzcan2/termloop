import { SLACK_LIMITS, type SlackChannels, type SlackPerson, type SlackPort, type SlackResult, type SlackStatus } from "../../state/slack.js";

const CREATE = "https://api.slack.com/apps?new_app=1&manifest_json=%7B%7D";
const PEOPLE: readonly SlackPerson[] = [
  ["U0MIRA", "Mira Okafor"], ["U0SAM", "Sam Ortiz"], ["U0DANA", "Dana Kessler"], ["U0LEA", "Lea Brandt"], ["U0DEVON", "Devon Clarke"], ["U0NOOR", "Noor Bakker"],
  ["U0KIM", "Kim Tanaka"], ["U0ANA", "Ana Pereira"], ["U0JO", "Jo Whitfield"], ["U0RUI", "Rui Costa"], ["U0IDA", "Ida Lindqvist"],
].map(([id, name]) => ({ id: id!, name: name! }));
const CHANNELS: readonly Omit<SlackChannels["channels"][number], "projectId">[] = [
  { id: "C0ANNOUNCE", name: "announcements", isPrivate: false, botInChannel: false },
  { id: "C0DESIGN", name: "design", isPrivate: false, botInChannel: false },
  { id: "C0GENERAL", name: "general", isPrivate: false, botInChannel: false },
  { id: "C0MOBILE", name: "mobile-feedback", isPrivate: false, botInChannel: true },
  { id: "C0IDEAS", name: "payments-ideas", isPrivate: false, botInChannel: true },
  { id: "C0LEADS", name: "payments-leads", isPrivate: true, botInChannel: true },
  { id: "C0PRODUCT", name: "product", isPrivate: false, botInChannel: false },
  { id: "C0RELEASES", name: "releases", isPrivate: false, botInChannel: false },
  { id: "C0ROADMAP", name: "roadmap", isPrivate: true, botInChannel: true },
  { id: "C0SHOP", name: "storefront", isPrivate: false, botInChannel: false },
  { id: "C0SUPPORT", name: "support", isPrivate: false, botInChannel: false },
];
/** Slack does not say who is in this one until the bot joined. */
const CLOSED = "C0RELEASES";

export const FIXTURE_SLACK: SlackStatus = {
  state: "connected", workspaceName: "Acme", botName: "termloop", connectedAtEpochMs: Date.UTC(2026, 11, 19, 9, 12), createAppUrl: CREATE,
  links: [
    { projectId: "proj-payments", channelId: "C0IDEAS", channelName: "payments-ideas", isPrivate: false, approvers: PEOPLE.slice(0, 2).map((person) => ({ ...person })), botInChannel: true },
    { projectId: "proj-payments", channelId: "C0LEADS", channelName: "payments-leads", isPrivate: true, approvers: [], botInChannel: true },
    { projectId: "proj-storefront", channelId: "C0SHOP", channelName: "storefront", isPrivate: false, approvers: [{ ...PEOPLE[3]! }], botInChannel: false },
  ],
};

/** The Slack page against nothing: a connection an admin can end, and any
    keys accepted. A bot token that says "rejected" is refused; one that says
    "revoked", "scope", "unreachable", "unreadable", "busy" or "slow" leads to
    a connection that stands so. "empty" leads to a workspace without channels,
    "many" to one with more than are listed, and "uninvited" to a bot that was
    removed from every linked channel. */
export function fixtureSlack(admin: boolean, now: () => number, initial: SlackStatus = FIXTURE_SLACK): SlackPort {
  let status = initial;
  let empty = false;
  let many = false;
  const settle = <T>(value: SlackResult<T>) => new Promise<SlackResult<T>>((resolve) => setTimeout(() => resolve(value), 200));
  const refused = { ok: false, message: "This device can only view." } as const;
  const put = (next: SlackStatus) => { status = next; return settle({ ok: true, value: status }); };
  const without = () => ({ createAppUrl: status.createAppUrl, links: status.links });
  const connected = (): SlackStatus => ({ ...without(), state: "connected", workspaceName: "Acme", botName: "termloop", connectedAtEpochMs: now() });
  const standing = (token: string): SlackStatus => {
    const broken = { ...without(), state: "disconnected", workspaceName: "Acme", botName: "termloop" } as const;
    if (token.includes("revoked")) return { ...broken, reason: "tokenRejected" };
    if (token.includes("scope")) return { ...broken, reason: "scopeMissing", missingScopes: ["channels:history", "users:read"] };
    if (token.includes("unreachable")) return { ...broken, reason: "unreachable" };
    if (token.includes("unreadable")) return { ...without(), state: "disconnected", reason: "storedUnreadable" };
    if (token.includes("busy")) return { ...broken, reason: "rateLimited" };
    if (token.includes("slow")) return { ...broken, state: "connecting" };
    return connected();
  };
  return {
    status: () => settle({ ok: true, value: status }),
    connect: (botToken) => {
      if (!admin) return settle(refused);
      if (botToken.includes("rejected")) return settle({ ok: false, message: "Connecting Slack failed: Slack does not accept the bot token. Copy it again from the app's settings." });
      empty = botToken.includes("empty");
      many = botToken.includes("many");
      if (botToken.includes("uninvited")) status = { ...status, links: status.links.map((link) => ({ ...link, botInChannel: false })) };
      return put(standing(botToken));
    },
    disconnect: () => admin ? put({ ...without(), state: "notConnected" }) : settle(refused),
    channels: (query) => settle(admin ? {
      ok: true,
      value: { channels: empty ? [] : CHANNELS.filter((channel) => channel.name.includes(query.toLowerCase())).map((channel) => {
        const link = status.links.find((value) => value.channelId === channel.id);
        return { ...channel, ...(link ? { projectId: link.projectId } : {}) };
      }), truncated: many && !query },
    } : refused),
    people: (channelId) => settle(admin && channelId === CLOSED && !status.links.some((link) => link.channelId === CLOSED) ? { ok: false, message: "Reading the people failed: The bot is not in this channel yet." } : admin ? { ok: true, value: { people: [...PEOPLE], truncated: false } } : refused),
    putLink: (projectId, channelId, approverIds) => {
      if (!admin) return settle(refused);
      const channel = CHANNELS.find((value) => value.id === channelId);
      const others = status.links.filter((link) => link.channelId !== channelId);
      if (!channel || others.filter((link) => link.projectId === projectId).length >= SLACK_LIMITS.channelsOfProject) return settle({ ok: false, message: "Saving the channel failed." });
      const link = { projectId, channelId, channelName: channel.name, isPrivate: channel.isPrivate, approvers: PEOPLE.filter((person) => approverIds.includes(person.id)), botInChannel: true };
      const known = status.links.some((value) => value.channelId === channelId);
      return put({ ...status, links: known ? status.links.map((value) => value.channelId === channelId ? link : value) : [...status.links, link] });
    },
    removeLink: (channelId) => admin ? put({ ...status, links: status.links.filter((link) => link.channelId !== channelId) }) : settle(refused),
  };
}
