import type { GitHubAppPort, GitHubAppResult, GitHubAppStatus } from "../../state/github-app.js";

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

/** The GitHub page against nothing: an App that an admin can remove, and no
    GitHub to create another on. */
export function fixtureGitHubApp(admin: boolean): GitHubAppPort {
  let status = FIXTURE_GITHUB_APP;
  const settle = <T>(value: GitHubAppResult<T>) => new Promise<GitHubAppResult<T>>((resolve) => setTimeout(() => resolve(value), 200));
  const refused = { ok: false, message: "This device can only view." } as const;
  const sample = { ok: false, message: "This is sample data; there is no server to create a GitHub App for." } as const;
  return {
    status: () => settle({ ok: true, value: status }),
    begin: () => settle(admin ? sample : refused),
    complete: () => settle(admin ? sample : refused),
    remove: () => {
      if (!admin) return settle(refused);
      status = { state: "notConfigured", projects: [] };
      return settle({ ok: true, value: null });
    },
  };
}
