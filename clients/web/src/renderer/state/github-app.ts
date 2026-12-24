import type { ResultFor } from "@termloop/contract/current";
import type { GitHubToken, GitHubTokenListing } from "./github-token.js";

/** The server's own GitHub App and its stored access tokens. Everyone reads
    their state; every change needs a full-scope connection, and the daemon
    refuses it for any other. The server never sends a secret here. */

export type GitHubAppStatus = ResultFor<"githubApp.status">;
export type GitHubAppProject = GitHubAppStatus["projects"][number];
/** What an admin can choose from when adding a Project. */
export type GitHubRepositoryList = ResultFor<"githubApp.repositories">;
export type GitHubAppCreation = ResultFor<"githubApp.begin">;

/** Empty text means: the signed-in GitHub user, and the default name. */
export type GitHubAppDraft = Readonly<{ organization: string; name: string }>;

/** What GitHub put in the address when it sent the browser back. */
export type GitHubReturn = Readonly<{ code: string; state: string }>;

export type GitHubAppResult<T> = Readonly<{ ok: true; value: T }> | Readonly<{ ok: false; message: string }>;

export interface GitHubAppPort {
  status(): Promise<GitHubAppResult<GitHubAppStatus>>;
  /** Has the server ask GitHub what its App and stored tokens see. Only a
      full-scope connection gets it: it names private repositories. */
  repositories(): Promise<GitHubAppResult<GitHubRepositoryList>>;
  /** `returnUrl` is the dashboard's own origin, where GitHub comes back to. */
  begin(returnUrl: string, draft: GitHubAppDraft): Promise<GitHubAppResult<GitHubAppCreation>>;
  complete(returned: GitHubReturn): Promise<GitHubAppResult<null>>;
  remove(): Promise<GitHubAppResult<null>>;
  /** Has the server check a token with GitHub and store it for the owner of
      `repository`, in place of any earlier one. */
  setToken(repository: string, token: string): Promise<GitHubAppResult<GitHubToken>>;
  /** Has the server ask GitHub what a token sees. It is stored at once for
      `owner`, or for the only owner it sees; else the answer holds a choice. */
  discoverToken(token: string, owner?: string): Promise<GitHubAppResult<GitHubTokenListing>>;
  chooseTokenOwners(choice: string, owners: readonly string[]): Promise<GitHubAppResult<GitHubTokenListing>>;
  /** Has the server forget a token that waits for a choice. */
  cancelTokenChoice(choice: string): Promise<GitHubAppResult<null>>;
  checkToken(owner: string): Promise<GitHubAppResult<GitHubToken>>;
  removeToken(owner: string): Promise<GitHubAppResult<null>>;
}

export const GITHUB_APP_DEFAULT_NAME = "TermLoop Teams";
export const GITHUB_APP_LIMITS = { name: 34, organization: 39 } as const;

/** What keeps the form from being sent, or null. The daemon validates
    strictly. */
export function creationProblem(draft: GitHubAppDraft): string | null {
  if (!draft.name.trim()) return "Give the App a name.";
  const organization = draft.organization.trim();
  if (organization && !/^[a-z\d]+(?:-[a-z\d]+)*$/i.test(organization)) {
    return "Enter the organization's login as in its GitHub address: letters, digits and single hyphens.";
  }
  return null;
}

/** The owners and repositories of `list` that contain what was typed, which
    may also be a github.com address. */
export function matchingRepositories(list: GitHubRepositoryList, typed: string): GitHubRepositoryList["owners"] {
  const text = typed.trim().toLowerCase().replace(/^https:\/\/github\.com\//, "").replace(/\/$|\.git$/, "");
  return list.owners.flatMap((entry) => {
    const repositories = entry.repositories.filter((row) => row.repository.toLowerCase().includes(text));
    return repositories.length ? [{ ...entry, repositories }] : [];
  });
}

/** A github.com address, or null for anything else. */
export function githubUrl(value: string): string | null {
  try {
    const url = new URL(value);
    return url.origin === "https://github.com" && !url.username && !url.password ? url.href : null;
  } catch {
    return null;
  }
}

/** Where the browser posts the manifest: GitHub's page with the one-time
    state GitHub hands back. */
export function creationAction(creation: GitHubAppCreation): string | null {
  const url = githubUrl(creation.postUrl);
  return url && `${url}?state=${encodeURIComponent(creation.state)}`;
}

/** Holds what GitHub returned until an admin's page finishes with it, once. */
export class PendingGitHubReturn {
  #returned: GitHubReturn | null;

  constructor(returned: GitHubReturn | null) {
    this.#returned = returned;
  }

  get waiting(): boolean {
    return this.#returned !== null;
  }

  take(): GitHubReturn | null {
    const returned = this.#returned;
    this.#returned = null;
    return returned;
  }
}

const PLACE_KEY = "termloop-teams.github-place";
/** Where a new server is set up; nobody else is sent back anywhere but to
    the GitHub page. */
const SET_UP_HREF = "#/";

/** Keeps where this browser left for GitHub, until it comes back. A browser
    that keeps storage off refuses already when `storage` is called. */
export function rememberGitHubPlace(storage: () => Pick<Storage, "setItem" | "removeItem">, href: string): void {
  try {
    if ((href || SET_UP_HREF) === SET_UP_HREF) storage().setItem(PLACE_KEY, SET_UP_HREF);
    else storage().removeItem(PLACE_KEY);
  } catch {
    // It then comes back to the GitHub page.
  }
}

function leftFromSetUp(storage: (() => Pick<Storage, "getItem" | "removeItem">) | undefined): boolean {
  try {
    const place = storage?.().getItem(PLACE_KEY);
    storage?.().removeItem(PLACE_KEY);
    return place === SET_UP_HREF;
  } catch {
    return false;
  }
}

/** Reads GitHub's return from the address and removes it from the address
    bar and this history entry at once, before anything else can see it. The
    page then opens where the browser left for GitHub: the setup of a new
    server, or the GitHub settings. */
export function receiveGitHubReturn(
  location: Readonly<{ pathname: string; search: string }>,
  history: Readonly<{ replaceState: (data: null, unused: string, url: string) => void }>,
  githubHref: string,
  storage?: () => Pick<Storage, "getItem" | "removeItem">,
): PendingGitHubReturn {
  const query = new URLSearchParams(location.search);
  const code = query.get("code");
  const state = query.get("state");
  if (!code || !state) return new PendingGitHubReturn(null);
  history.replaceState(null, "", `${location.pathname}${leftFromSetUp(storage) ? SET_UP_HREF : githubHref}`);
  return new PendingGitHubReturn({ code, state });
}
