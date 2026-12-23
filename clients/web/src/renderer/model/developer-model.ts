import type { DeveloperDto } from "@termloop/contract/current";
import type { TeamsProjectSnapshot } from "../state/teams-snapshot.js";

/** GitHub logins compare without case. */
export function loginKey(login: string): string {
  return login.toLowerCase();
}

/** Agents work on nobody's pull requests: the Project follows only the
    developers that are on, and none is. */
export function everyoneOff({ developers }: Pick<TeamsProjectSnapshot, "developers">): boolean {
  return developers?.onlyEnabled === true && developers.developers.length > 0 && !developers.developers.some((developer) => developer.enabled);
}

/** The open pull requests of one developer. With `offers`, for someone who can
    turn them on, it says what that would start. */
export function openWords({ openPullRequests: count }: Pick<DeveloperDto, "openPullRequests">, offers: boolean): string {
  if (!count) return "No open pull requests";
  const open = `${count} open pull ${count === 1 ? "request" : "requests"}`;
  return offers ? `Turning on starts ${open}` : open;
}
