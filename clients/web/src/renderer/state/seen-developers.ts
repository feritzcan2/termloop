import type { DeveloperListResult } from "@termloop/contract/current";
import { loginKey } from "../model/developer-model.js";

/** Which developers of a Project were already looked at in this browser. */
const keyOf = (projectId: string) => `termloop-teams.developers.${projectId}`;

/** Null when it cannot be known: then nobody counts as new. */
function seenLogins(projectId: string): ReadonlySet<string> | null {
  try {
    const stored: unknown = JSON.parse(window.localStorage.getItem(keyOf(projectId)) ?? "[]");
    return new Set(Array.isArray(stored) ? stored.filter((login): login is string => typeof login === "string") : []);
  } catch {
    return null;
  }
}

/** The people nobody has decided about yet: off, and not looked at before. */
export function newDevelopers({ projectId, onlyEnabled, developers }: DeveloperListResult): ReadonlySet<string> {
  const waiting = onlyEnabled ? developers.filter((developer) => !developer.bot && !developer.enabled) : [];
  const seen = waiting.length ? seenLogins(projectId) : null;
  return new Set(seen ? waiting.map((developer) => loginKey(developer.login)).filter((login) => !seen.has(login)) : []);
}

export function markDevelopersSeen({ projectId, developers }: DeveloperListResult): void {
  try {
    window.localStorage.setItem(keyOf(projectId), JSON.stringify(developers.map((developer) => loginKey(developer.login))));
  } catch {
    // Storage can be unavailable (private mode); then there are no badges.
  }
}
