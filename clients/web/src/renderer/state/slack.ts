import type { ResultFor } from "@termloop/contract/current";

/** The server's Slack connection. Everyone reads its state; every change
    needs a full-scope connection. The browser only sends the two keys: it
    never gets one back, and nothing here keeps one. */

export type SlackStatus = ResultFor<"slack.status">;
export type SlackLink = SlackStatus["links"][number];
export type SlackChannels = ResultFor<"slack.channels">;
export type SlackPeople = ResultFor<"slack.people">;
export type SlackPerson = SlackPeople["people"][number];

export type SlackResult<T> = Readonly<{ ok: true; value: T }> | Readonly<{ ok: false; message: string }>;

export interface SlackPort {
  status(): Promise<SlackResult<SlackStatus>>;
  /** Has the server check both keys with Slack and store them, in place of
      any earlier ones. */
  connect(botToken: string, appToken: string): Promise<SlackResult<SlackStatus>>;
  /** The server forgets the keys and keeps the linked channels. */
  disconnect(): Promise<SlackResult<SlackStatus>>;
  /** The public channels, and the private ones the bot was invited to. */
  channels(query: string): Promise<SlackResult<SlackChannels>>;
  people(channelId: string): Promise<SlackResult<SlackPeople>>;
  /** Links a channel to a Project, or changes who approves in it. The bot
      joins a public channel it is not in. */
  putLink(projectId: string, channelId: string, approverIds: readonly string[]): Promise<SlackResult<SlackStatus>>;
  removeLink(channelId: string): Promise<SlackResult<SlackStatus>>;
}

export const SLACK_LIMITS = { key: 1_024, approvers: 20, channelsOfProject: 5 } as const;

/** What keeps the keys from being sent, or null. Never repeats a key. */
export function slackKeysProblem(botToken: string, appToken: string): string | null {
  const [bot, app] = [botToken.trim(), appToken.trim()];
  if (!bot || !app) return "Paste both keys.";
  if (bot.startsWith("xapp-") && app.startsWith("xoxb-")) return "The two keys are swapped.";
  const wellFormed = (key: string, prefix: string) => key.startsWith(prefix) && key.length <= SLACK_LIMITS.key && !/\s/.test(key);
  if (!wellFormed(bot, "xoxb-")) return "The bot token starts with xoxb-. Copy it again from Slack.";
  if (!wellFormed(app, "xapp-")) return "The app-level token starts with xapp-. Copy it again from Slack.";
  return null;
}
