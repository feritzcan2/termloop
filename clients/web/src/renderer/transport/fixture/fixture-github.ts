import type { GitHubAppPort, GitHubAppResult, GitHubAppStatus, GitHubRepositoryList } from "../../state/github-app.js";
import { ownerOf, tokenFor, type GitHubToken, type GitHubTokenListing } from "../../state/github-token.js";

export const FIXTURE_GITHUB_APP: GitHubAppStatus = {
  state: "connected",
  app: {
    name: "TermLoop Teams Acme",
    ownerLogin: "acme",
    htmlUrl: "https://github.com/apps/termloop-teams-acme",
    installUrl: "https://github.com/apps/termloop-teams-acme/installations/new",
  },
  projects: [
    { projectId: "proj-payments", projectName: "Payments API", repository: "acme/payments", installation: "installed", contentsPermission: "readOnly" },
    { projectId: "proj-storefront", projectName: "Storefront", repository: "acme/storefront", installation: "notInstalled" },
    { projectId: "proj-legacy", projectName: "Legacy", installation: "unknown", reason: "repositoryUnknown" },
  ],
};

/** A stored token as the server would report it. One that says "missing" may
    not write commit statuses. */
export function fixtureToken(repository: string, secret: string, now: number): GitHubToken {
  const owner = ownerOf(repository) ?? "acme";
  const name = repository.trim().replace(/^https:\/\/github\.com\//i, "");
  const onlyPublic = secret.includes("public");
  return {
    owner, accountLogin: "ayse-demir", kind: secret.startsWith("ghp_") ? "classic" : "fineGrained",
    addedAtEpochMs: now, expiresAtEpochMs: now + 90 * 86_400_000, state: "accepted",
    ...(onlyPublic ? { onlyPublicRepositories: true } : {}),
    repositories: name.includes("/") ? [{ repository: name, ...(onlyPublic ? { public: true } : {}), permissions: [
      { permission: "contents", access: "read", state: "works" },
      { permission: "contents", access: "write", state: "unknown" },
      { permission: "pullRequests", access: "read", state: "works" },
      { permission: "pullRequests", access: "write", state: "unknown" },
      { permission: "commitStatuses", access: "read", state: secret.includes("missing") ? "missing" : "works" },
      { permission: "commitStatuses", access: "write", state: secret.includes("missing") ? "missing" : "unknown" },
      { permission: "checks", access: "read", state: "works" },
      { permission: "actions", access: "read", state: "works" },
      { permission: "workflows", access: "write", state: "unknown" },
    ] }] : [],
  };
}

const REJECTED = "Adding the access token failed: GitHub does not accept this access token. It may be mistyped, revoked, or expired. Create a new one and add it";

function fixtureOwners(classic: boolean): GitHubTokenListing["owners"] {
  const write = classic ? "works" as const : "unknown" as const;
  const acme = { owner: "acme", repositories: [
    { repository: "acme/payments", private: true, write, projectId: "proj-payments" },
    { repository: "acme/ledger", private: true, write },
    { repository: "acme/handbook", private: false, write: "missing" as const },
    { repository: "acme/website", private: false, write },
  ] };
  return classic ? [
    { owner: "ayse-demir", repositories: [{ repository: "ayse-demir/dotfiles", private: false, write }, { repository: "ayse-demir/notes", private: true, write }] },
    acme,
    { owner: "octo", repositories: Array.from({ length: 14 }, (_, index) => ({ repository: `octo/service-${index + 1}`, private: true, write: index % 5 ? write : "missing" as const })) },
  ] : [acme];
}

/** How the server is connected to GitHub at first, chosen with `?github=`:
    `connected` (default), with an App; `none`; `uninstalled`, whose App sees
    no repository; or `unusable`, whose App lost its key. */
const STARTS = ["connected", "none", "uninstalled", "unusable"] as const;
export type FixtureGitHub = (typeof STARTS)[number];

export function parseFixtureGitHub(value: string | null): FixtureGitHub {
  return STARTS.find((start) => start === value) ?? "connected";
}

/** The GitHub page against nothing: an App that an admin can remove, no
    GitHub to create another on, and any token accepted unless it says
    "rejected". One that says "nothing" sees no repository, a classic one
    (`ghp_`) those of several owners, one that says "public" only public
    ones, and one that says "failing" cannot be listed later. */
export function fixtureGitHubApp(admin: boolean, start: FixtureGitHub = "connected"): GitHubAppPort {
  let status: GitHubAppStatus = start === "connected" ? FIXTURE_GITHUB_APP : start === "uninstalled" ? { ...FIXTURE_GITHUB_APP, projects: [] } : start === "unusable" ? { state: "unusable", projects: [] } : { state: "notConfigured", projects: [] };
  const settle = <T>(value: GitHubAppResult<T>) => new Promise<GitHubAppResult<T>>((resolve) => setTimeout(() => resolve(value), 200));
  const refused = { ok: false, message: "This device can only view." } as const;
  const sample = { ok: false, message: "This is sample data; there is no server to create a GitHub App for." } as const;
  const withTokens = (tokens: readonly GitHubToken[]) => {
    const { tokens: _, ...rest } = status;
    const projects = rest.projects.map(({ actsAs: _actsAs, ...project }) => {
      const owner = project.repository ? ownerOf(project.repository) : null;
      const byToken = project.installation === "notInstalled" && tokens.some((token) => token.owner === owner);
      return byToken ? { ...project, actsAs: "token" as const } : project;
    });
    status = { ...rest, projects, ...(tokens.length ? { tokens: [...tokens] } : {}) };
  };
  const others = (owner: string) => (status.tokens ?? []).filter((token) => token.owner !== owner);
  const store = (repository: string, secret: string) => {
    const token = fixtureToken(repository, secret, Date.now());
    withTokens([...others(token.owner), token]);
    if (secret.includes("failing")) failing.add(token.owner);
    else failing.delete(token.owner);
    return token;
  };
  /** Owners whose token a list cannot be read with. */
  const failing = new Set<string>();
  const listed = (): GitHubRepositoryList => {
    const tokens = status.tokens ?? [];
    const visible = (owner: string) => !failing.has(owner);
    const owners: GitHubRepositoryList["owners"] = status.app && start !== "uninstalled" ? fixtureOwners(false).map(({ owner, repositories }) => ({ owner, repositories: repositories.map(({ write: _, ...row }) => row) })) : [];
    for (const { owner, onlyPublicRepositories } of tokens.filter((token) => visible(token.owner) && !owners.some((entry) => entry.owner === token.owner))) {
      owners.push(onlyPublicRepositories
        ? { owner, onlyPublicRepositories, repositories: [{ repository: `${owner}/website`, private: false }] }
        : { owner, repositories: Array.from({ length: 14 }, (_, index) => ({ repository: `${owner}/service-${index + 1}`, private: true })) });
    }
    return { connected: status.app !== undefined || tokens.length > 0, owners, failures: [...failing].map((owner) => ({ source: "token", owner, reason: "timeout" })) };
  };
  let waiting: Readonly<{ id: string; secret: string; listing: GitHubTokenListing }> | null = null;
  const storeFor = (listing: GitHubTokenListing, secret: string): GitHubAppResult<GitHubTokenListing> => {
    const { choice: _, ...rest } = listing;
    return { ok: true, value: { ...rest, tokens: listing.owners.map((entry) => store(entry.repositories[0]!.repository, secret)) } };
  };
  return {
    discoverToken: (secret, owner) => {
      if (!admin) return settle(refused);
      if (secret.includes("rejected")) return settle({ ok: false, message: REJECTED });
      if (secret.includes("nothing")) return settle({ ok: false, message: "Adding the access token failed: GitHub shows this access token no repository. On GitHub, choose the owner of the repositories as resource owner and select them under Repository access; an organization may first have to approve the token" });
      const classic = secret.startsWith("ghp_");
      const owners = fixtureOwners(classic).filter((entry) => owner === undefined || entry.owner === owner);
      const seen = secret.includes("public") ? owners.map((entry) => ({ ...entry, repositories: entry.repositories.filter((row) => !row.private) })) : owners;
      const listing: GitHubTokenListing = { accountLogin: "ayse-demir", kind: classic ? "classic" : "fineGrained", owners: seen, ...(classic ? { more: true } : {}) };
      if (!listing.owners.length) return settle({ ok: false, message: "Adding the access token failed: this access token cannot see any repository of this owner, so the stored one was kept." });
      if (listing.owners.length === 1) return settle(storeFor(listing, secret));
      const id = `choice-${Date.now()}`;
      waiting = { id, secret, listing };
      return settle({ ok: true, value: { ...listing, choice: { id, expiresInSeconds: 300 } } });
    },
    chooseTokenOwners: (id, owners) => {
      if (!admin) return settle(refused);
      const chosen = waiting;
      waiting = null;
      if (chosen?.id !== id) return settle({ ok: false, message: "Adding the access token failed: the time to choose is over, or this token was already used." });
      return settle(storeFor({ ...chosen.listing, owners: chosen.listing.owners.filter((entry) => owners.includes(entry.owner)) }, chosen.secret));
    },
    cancelTokenChoice: () => {
      waiting = null;
      return settle(admin ? { ok: true, value: null } : refused);
    },
    setToken: (repository, secret) => {
      if (!admin) return settle(refused);
      if (secret.includes("rejected")) return settle({ ok: false, message: REJECTED });
      return settle({ ok: true, value: store(repository, secret) });
    },
    checkToken: (owner) => {
      const token = tokenFor(status, owner);
      return settle(!admin ? refused : token ? { ok: true, value: token } : { ok: false, message: "No access token is stored for this owner." });
    },
    removeToken: (owner) => {
      if (!admin) return settle(refused);
      failing.delete(owner);
      withTokens(others(owner));
      return settle({ ok: true, value: null });
    },
    repositories: () => settle(admin ? { ok: true, value: listed() } : refused),
    status: () => settle({ ok: true, value: status }),
    begin: () => settle(admin ? sample : refused),
    complete: () => settle(admin ? sample : refused),
    remove: () => {
      if (!admin) return settle(refused);
      status = { state: "notConfigured", projects: [], ...(status.tokens ? { tokens: status.tokens } : {}) };
      return settle({ ok: true, value: null });
    },
  };
}
