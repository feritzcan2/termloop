import { TermLoopControlError, type AccessDeviceScope, type ParamsFor, type ResultFor } from "@termloop/contract/current";
import type { ControlConnection } from "../../access/access-connection.js";
import { cleanLine } from "../../model/untrusted.js";
import type { ConnectionIdentity } from "../../state/decision.js";
import type { GitHubAppPort, GitHubAppResult } from "../../state/github-app.js";

/** The GitHub page's one read, open to a viewer. */
export const GITHUB_APP_READ_METHODS = ["githubApp.status"] as const;

/** What only an admin's GitHub page and Add project send, kept apart from the dashboard's other lists so
    none widens another. Only a full-scope connection sends any of them, and
    the daemon refuses every one for a read-only device. */
export const GITHUB_APP_ADMIN_METHODS = ["githubApp.begin", "githubApp.complete", "githubApp.remove", "githubApp.repositories", "githubToken.set", "githubToken.discover", "githubToken.choose", "githubToken.choiceCancel", "githubToken.check", "githubToken.remove"] as const;

export type GitHubAppMethod = (typeof GITHUB_APP_READ_METHODS)[number] | (typeof GITHUB_APP_ADMIN_METHODS)[number];

type Live = Readonly<{ connection: ControlConnection; identity: ConnectionIdentity | null }>;

export function githubAppAllowed(method: string, connectionScope: AccessDeviceScope, identity: ConnectionIdentity | null): method is GitHubAppMethod {
  return (GITHUB_APP_READ_METHODS as readonly string[]).includes(method)
    || ((GITHUB_APP_ADMIN_METHODS as readonly string[]).includes(method) && connectionScope === "full" && identity?.scope === "full");
}

function githubAppFailure(error: unknown, what: string): Readonly<{ ok: false; message: string }> {
  if (!(error instanceof TermLoopControlError)) return { ok: false, message: `${what} could not be sent.` };
  if (error.code === "capabilityDenied") return { ok: false, message: "The server does not allow this device to do that." };
  if (error.code === "methodNotFound") return { ok: false, message: "This server runs an older version that cannot do this." };
  if (error.code === undefined || error.code === "serviceBusy") return { ok: false, message: "The server did not answer. Check the state here before trying again." };
  const detail = cleanLine(error.message, 600);
  return { ok: false, message: detail ? `${what} failed: ${detail}` : `${what} failed.` };
}

/** The GitHub port on one live connection. */
export function daemonGitHubApp(current: () => Live | null): GitHubAppPort {
  const send = async <M extends GitHubAppMethod>(what: string, method: M, params: ParamsFor<M>): Promise<GitHubAppResult<ResultFor<M>>> => {
    const live = current();
    if (!live) return { ok: false, message: "Not connected to the TermLoop server." };
    if (!githubAppAllowed(method, live.connection.scope, live.identity)) return { ok: false, message: "This device can only view." };
    try {
      return { ok: true, value: await live.connection.call(method, params) };
    } catch (error) {
      return githubAppFailure(error, what);
    }
  };
  const token = (result: GitHubAppResult<ResultFor<"githubToken.set">>) => result.ok ? { ok: true, value: result.value.token } as const : result;
  const done = (result: GitHubAppResult<unknown>): GitHubAppResult<null> => result.ok ? { ok: true, value: null } : result;
  return {
    status: () => send("Reading the GitHub connection", "githubApp.status", {}),
    repositories: () => send("Reading the repositories", "githubApp.repositories", {}),
    begin: (returnUrl, draft) => {
      const organization = draft.organization.trim();
      return send("Creating the GitHub App", "githubApp.begin", { returnUrl, name: draft.name.trim(), ...(organization ? { organization } : {}) });
    },
    complete: async ({ code, state }) => done(await send("Finishing the GitHub App", "githubApp.complete", { code, state })),
    remove: async () => done(await send("Removing the GitHub App", "githubApp.remove", {})),
    setToken: async (repository, secret) => token(await send("Adding the access token", "githubToken.set", { repository: repository.trim(), token: secret.trim() })),
    discoverToken: (secret, owner) => send("Adding the access token", "githubToken.discover", { token: secret.trim(), ...(owner === undefined ? {} : { owner }) }),
    chooseTokenOwners: (id, owners) => send("Adding the access token", "githubToken.choose", { id, owners: [...owners] }),
    cancelTokenChoice: async (id) => done(await send("Forgetting the access token", "githubToken.choiceCancel", { id })),
    checkToken: async (owner) => token(await send("Checking the access token", "githubToken.check", { owner })),
    removeToken: async (owner) => done(await send("Removing the access token", "githubToken.remove", { owner })),
  };
}
