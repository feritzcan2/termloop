import type { ResultFor } from "@termloop/contract/current";
import type { GitHubAppStatus } from "./github-app.js";

/** The access tokens an admin stored on the server, one per repository owner.
    The browser only sends a token; it never gets one back, and nothing here
    keeps it. */

export type GitHubToken = NonNullable<GitHubAppStatus["tokens"]>[number];
export type GitHubTokenCheck = GitHubToken["repositories"][number]["permissions"][number];
type Permission = GitHubTokenCheck["permission"];
/** What GitHub shows to a token, only ever answered to the admin who sent it. */
export type GitHubTokenListing = ResultFor<"githubToken.discover">;
export type GitHubVisibleRepository = GitHubTokenListing["owners"][number]["repositories"][number];

export const GITHUB_TOKEN_LIMIT = 1024;

/** GitHub's own pages for creating a token. */
export const GITHUB_TOKEN_PAGES = {
  fineGrained: "https://github.com/settings/personal-access-tokens/new",
  classic: "https://github.com/settings/tokens/new",
} as const;

/** What to tick on GitHub, in its own words. */
export const PERMISSIONS_TO_TICK: readonly Readonly<{ name: string; access: string; note?: string }>[] = [
  { name: "Contents", access: "Read and write" },
  { name: "Pull requests", access: "Read and write" },
  { name: "Commit statuses", access: "Read and write" },
  { name: "Checks", access: "Read-only" },
  { name: "Actions", access: "Read-only" },
  { name: "Workflows", access: "Read and write", note: "only if agents should change workflow files" },
];

const NAMES: Record<Permission, string> = {
  contents: "Contents",
  pullRequests: "Pull requests",
  commitStatuses: "Commit statuses",
  checks: "Checks",
  actions: "Actions",
  workflows: "Workflows",
};

const WITHOUT: Record<Permission, Record<GitHubTokenCheck["access"], string>> = {
  contents: { read: "private code cannot be cloned or fetched, so nothing runs", write: "agents cannot push fixes or branches" },
  pullRequests: { read: "pull requests and their comments cannot be read", write: "agents cannot open pull requests, and nothing can be posted on them" },
  commitStatuses: { read: "commit statuses cannot be read", write: "results are not written to commits" },
  checks: { read: "the results of checks cannot be read", write: "checks cannot be written" },
  actions: { read: "workflow runs cannot be read", write: "workflow runs cannot be changed" },
  workflows: { read: "workflow files cannot be read", write: "agents cannot push changes to workflow files; nothing else needs it" },
};

/** One permission as GitHub's settings name it. */
export function permissionName(check: GitHubTokenCheck): string {
  return `${NAMES[check.permission] ?? "Another permission"}: ${check.access === "write" ? "Read and write" : "Read-only"}`;
}

/** Each missing permission once, at the access to ask for, with everything
    that does not work without it. */
export function missingPermissions(checks: readonly GitHubTokenCheck[]): readonly Readonly<{ name: string; without: string }>[] {
  const missing = checks.filter((check) => check.state === "missing");
  return [...new Set(missing.map((check) => check.permission))].map((permission) => {
    const own = missing.filter((check) => check.permission === permission);
    return {
      name: permissionName(own.find((check) => check.access === "write") ?? own[0]!),
      without: own.map((check) => WITHOUT[permission]?.[check.access] ?? "some GitHub work fails").join(", and "),
    };
  });
}

/** Where on GitHub a missing permission is added to a token of this kind. */
export function howToAddPermissions(token: GitHubToken, missing: readonly GitHubTokenCheck[]): string {
  if (token.kind === "classic") {
    const scopes = [
      ...(missing.some((check) => check.permission !== "workflows") ? ["repo"] : []),
      ...(missing.some((check) => check.permission === "workflows") ? ["workflow"] : []),
    ];
    return `Edit the token on GitHub and tick ${scopes.join(" and ")}, then check it again on the GitHub page.`;
  }
  return "Edit the token on GitHub and set it under \"Repository permissions\"; an organization may have to approve the change. Then check the token again on the GitHub page.";
}

const OWNER = /^[a-z\d]+(?:-[a-z\d]+)*$/i;

/** The owner a repository, its github.com address, or a bare login names. */
export function ownerOf(value: string): string | null {
  const [owner = "", name, ...rest] = value.trim().replace(/^https:\/\/github\.com\//i, "").replace(/\/$/, "").split("/");
  if (!OWNER.test(owner) || owner.length > 39 || rest.length) return null;
  return name === undefined || /^[\w.-]+$/.test(name) ? owner : null;
}

/** What keeps the form from being sent, or null. Never repeats the token. */
export function tokenProblem(token: string): string | null {
  if (!token.trim()) return "Paste the access token.";
  return token.length > GITHUB_TOKEN_LIMIT || /\s/.test(token.trim()) ? "This does not look like one access token. Copy it again from GitHub." : null;
}

/** What a token may do on a repository it sees. Seeing one is not access. */
export function visibleRepositoryAccess(entry: GitHubVisibleRepository): string {
  const write = entry.write === "works" ? "read and write" : entry.write === "missing" ? "no write access" : "write access unknown until first used";
  return entry.private ? `Private, ${write}` : `Public, visible to any token, ${write}`;
}

/** Said wherever a token shows no private repository of `owner`. An owner may
    have none, so it is only a possibility. */
export function onlyPublicNotice(owner: string): string {
  return `GitHub currently shows the access token for ${owner} only public repositories, which anyone can see. If ${owner} has private ones, an organization may still have to approve the token (GitHub shows it as pending on the token's page), or they were not selected for it.`;
}

/** The stored token the server uses for an owner's repositories. */
export function tokenFor(status: GitHubAppStatus | null, owner: string | null): GitHubToken | undefined {
  return owner === null ? undefined : status?.tokens?.find((token) => token.owner.toLowerCase() === owner.toLowerCase());
}
