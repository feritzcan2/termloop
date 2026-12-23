import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import { READ_ONLY_METHODS, TermLoopControlError } from "@termloop/contract/current";
import type { ControlConnection } from "../src/renderer/access/access-connection.js";
import type { ConnectionIdentity } from "../src/renderer/state/decision.js";
import { creationAction, creationProblem, githubUrl, PendingGitHubReturn, receiveGitHubReturn, type GitHubAppCreation, type GitHubAppPort, type GitHubAppStatus } from "../src/renderer/state/github-app.js";
import { githubWaits } from "../src/renderer/state/agents-readiness.js";
import { howToAddPermissions, ownerOf, tokenProblem } from "../src/renderer/state/github-token.js";
import { githubCheck } from "../src/renderer/state/server-readiness.js";
import type { ProjectionState } from "../src/renderer/state/projection-store.js";
import { daemonGitHubApp, GITHUB_APP_ADMIN_METHODS, GITHUB_APP_READ_METHODS, githubAppAllowed } from "../src/renderer/transport/daemon/github-app.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { FIXTURE_GITHUB_APP, fixtureGitHubApp, fixtureToken } from "../src/renderer/transport/fixture/fixture-github.js";
import { App } from "../src/renderer/ui/App.js";
import { GitHubAppState, GitHubAppView, ManifestForm } from "../src/renderer/ui/GitHubApp.js";
import { TokenForm, TokenGuide } from "../src/renderer/ui/GitHubToken.js";
import { ControlFailure } from "./fake-access-server.js";

const ADMIN: ConnectionIdentity = { origin: "device", scope: "full", device: { deviceId: "a".repeat(32), deviceName: "Ayşe" } };
const VIEWER: ConnectionIdentity = { origin: "device", scope: "readOnly", device: { deviceId: "b".repeat(32), deviceName: "Laptop" } };
const NONE: GitHubAppStatus = { state: "notConfigured", projects: [] };
const CREATION: GitHubAppCreation = {
  postUrl: "https://github.com/organizations/acme/settings/apps/new", manifest: "{\"name\":\"A \\\"b\\\"\"}", state: "st/ate", expiresAtEpochMs: 1,
};

function render(status: GitHubAppStatus, admin: boolean): string {
  return renderToStaticMarkup(createElement(GitHubAppState, { status: { kind: "ready", value: status }, admin, connected: true, port: fixtureGitHubApp(admin), onRemove: async () => {}, onChanged: () => {}, onListing: () => {} }));
}

function port(identity: ConnectionIdentity, answer: (method: string) => unknown) {
  const sent: { method: string; params: unknown }[] = [];
  const connection = {
    scope: identity.scope,
    call: async (method: string, params: unknown) => {
      sent.push({ method, params });
      const value = answer(method);
      if (value instanceof ControlFailure) throw new TermLoopControlError(value.message, value.code, undefined);
      return value;
    },
  } as unknown as ControlConnection;
  return { github: daemonGitHubApp(() => ({ connection, identity })), sent };
}

describe("the GitHub methods", () => {
  it("let a viewer read and only a full-scope connection write", async () => {
    for (const method of GITHUB_APP_READ_METHODS) {
      expect(READ_ONLY_METHODS as readonly string[]).toContain(method);
      expect(githubAppAllowed(method, "readOnly", VIEWER)).toBe(true);
    }
    for (const method of GITHUB_APP_ADMIN_METHODS) {
      expect(READ_ONLY_METHODS as readonly string[]).not.toContain(method);
      expect(githubAppAllowed(method, "full", ADMIN)).toBe(true);
      expect(githubAppAllowed(method, "readOnly", ADMIN)).toBe(false);
      expect(githubAppAllowed(method, "full", VIEWER)).toBe(false);
      expect(githubAppAllowed(method, "full", null)).toBe(false);
    }
    expect(githubAppAllowed("taskSource.delete", "full", ADMIN)).toBe(false);

    const { github, sent } = port(VIEWER, () => NONE);
    const refused = { ok: false, message: "This device can only view." };
    expect(await github.begin("https://a.example/", { organization: "", name: "x" })).toEqual(refused);
    expect(await github.complete({ code: "c", state: "s" })).toEqual(refused);
    expect(await github.remove()).toEqual(refused);
    expect(await github.setToken("acme/payments", "invented-token")).toEqual(refused);
    expect(await github.discoverToken("invented-token")).toEqual(refused);
    expect(await github.chooseTokenOwners("id", ["acme"])).toEqual(refused);
    expect(await github.cancelTokenChoice("id")).toEqual(refused);
    expect(await github.checkToken("acme")).toEqual(refused);
    expect(await github.repositories()).toEqual(refused);
    expect(await github.removeToken("acme")).toEqual(refused);
    expect(sent).toEqual([]);
    expect(await github.status()).toEqual({ ok: true, value: NONE });
  });

  it("send what the admin entered, and say what went wrong as text", async () => {
    const { github, sent } = port(ADMIN, (method) => method === "githubApp.begin" ? CREATION : new ControlFailure("operationFailed", "start\u202e again"));
    expect(await github.begin("https://a.example/", { organization: " acme ", name: " CI " })).toEqual({ ok: true, value: CREATION });
    await github.begin("https://a.example/", { organization: "", name: "CI" });
    expect(sent.map((entry) => entry.params)).toEqual([
      { returnUrl: "https://a.example/", organization: "acme", name: "CI" },
      { returnUrl: "https://a.example/", name: "CI" },
    ]);
    expect(await github.complete({ code: "c", state: "s" })).toEqual({ ok: false, message: "Finishing the GitHub App failed: start again" });
  });
});

describe("coming back from GitHub", () => {
  it("takes code and state out of the address at once and hands them over once", () => {
    const replaceState = vi.fn();
    const returned = receiveGitHubReturn({ pathname: "/", search: "?code=abc&state=xyz" }, { replaceState }, "#/github");
    expect(replaceState).toHaveBeenCalledExactlyOnceWith(null, "", "/#/github");
    expect(returned.waiting).toBe(true);
    expect(returned.take()).toEqual({ code: "abc", state: "xyz" });
    expect(returned.take()).toBeNull();
    expect(returned.waiting).toBe(false);
  });

  it("leaves any other address alone", () => {
    const replaceState = vi.fn();
    for (const search of ["", "?code=abc", "?state=xyz", "?code=&state=xyz"]) {
      expect(receiveGitHubReturn({ pathname: "/", search }, { replaceState }, "#/github").waiting).toBe(false);
    }
    expect(replaceState).not.toHaveBeenCalled();
  });

  it("tells a viewer that only an admin device can finish", () => {
    const page = (admin: boolean) => renderToStaticMarkup(createElement(GitHubAppView, { access: { port: fixtureGitHubApp(admin), admin, connected: true }, returned: new PendingGitHubReturn({ code: "secret-code", state: "secret-state" }) }));
    expect(page(false)).toContain("this device can only view");
    expect(page(true)).not.toContain("this device can only view");
    for (const html of [page(true), page(false)]) expect(html).not.toMatch(/secret-(code|state)/);
  });
});

describe("the GitHub page", () => {
  it("offers creation to an admin and shows a viewer the state", () => {
    const admin = render(NONE, true);
    expect(admin).toContain("Create GitHub App");
    expect(admin).toContain("value=\"TermLoop Teams\"");
    expect(admin).toContain("It asks for write access to code");
    const viewer = render(NONE, false);
    expect(viewer).toContain("Personal login");
    expect(viewer).toContain("Only an admin can change the GitHub connection.");
    expect(viewer).not.toMatch(/<button|<input|<form/);
  });

  it("shows where the App is installed, and removal only to an admin", () => {
    const admin = render(FIXTURE_GITHUB_APP, true);
    for (const text of ["TermLoop Teams Acme", "Install on your repositories", "Installed", "Not installed", "acme/storefront", "no github.com remote", "stays on GitHub", "Remove GitHub App", "Contents: Read-only", "set Contents to &quot;Read and write&quot;", "accept it"]) expect(admin).toContain(text);
    const writable = { ...FIXTURE_GITHUB_APP, projects: FIXTURE_GITHUB_APP.projects.map((project) => project.contentsPermission ? { ...project, contentsPermission: "write" as const } : project) };
    expect(render(writable, true)).toContain("Contents: Read and write");
    expect(render(writable, true)).not.toContain("Letting agents push fixes");
    const viewer = render(FIXTURE_GITHUB_APP, false);
    expect(viewer).toContain("acme/storefront");
    expect(viewer).not.toContain("<button");
  });

  it("says that an unusable App pauses GitHub work and can be removed", () => {
    const unusable: GitHubAppStatus = { state: "unusable", projects: [] };
    expect(render(unusable, true)).toContain("Remove GitHub App");
    expect(render(unusable, true)).not.toContain("Create GitHub App");
    expect(render(unusable, false)).not.toContain("<button");
  });

  it("treats everything GitHub said as untrusted", () => {
    const html = render({ ...FIXTURE_GITHUB_APP, app: { name: "<img src=x>\u202e", ownerLogin: "<b>", htmlUrl: "javascript:alert(1)", installUrl: "https://github.com.evil.example/x" } }, true);
    expect(html).toContain("&lt;img src=x&gt;");
    expect(html).not.toMatch(/<img|<b>|\u202e|javascript:|evil/);
  });

  it("posts the manifest to GitHub with the state, and nowhere else", () => {
    const form = (creation: GitHubAppCreation) => renderToStaticMarkup(createElement(ManifestForm, { creation, onBlocked: () => {} }));
    const html = form(CREATION);
    expect(html).toContain("method=\"post\"");
    expect(html).toContain("action=\"https://github.com/organizations/acme/settings/apps/new?state=st%2Fate\"");
    expect(html).toContain("name=\"manifest\" value=\"{&quot;name&quot;:&quot;A \\&quot;b\\&quot;&quot;}\"");
    for (const postUrl of ["https://evil.example/", "http://github.com/", "https://github.com@evil.example/", "javascript:alert(1)", "nope"]) {
      expect(creationAction({ ...CREATION, postUrl })).toBeNull();
      expect(form({ ...CREATION, postUrl })).toBe("");
      expect(githubUrl(postUrl)).toBeNull();
    }
  });

  it("checks the form before anything is sent", () => {
    expect(creationProblem({ organization: "", name: "TermLoop Teams" })).toBeNull();
    expect(creationProblem({ organization: "acme-corp", name: "A" })).toBeNull();
    expect(creationProblem({ organization: "", name: " " })).toContain("name");
    for (const organization of ["acme/x", "-acme", "a--b", "https://github.com/acme"]) expect(creationProblem({ organization, name: "A" })).toContain("organization");
  });

  it("is in the sidebar for everyone", () => {
    const github: GitHubAppPort = fixtureGitHubApp(false);
    const state: ProjectionState = { phase: "live", snapshot: demoSnapshot(0), message: null, retrying: false, identity: { kind: "reported", identity: VIEWER } };
    expect(renderToStaticMarkup(createElement(App, { source: { getState: () => state, subscribe: () => () => {}, github } }))).toContain("href=\"#/github\"");
  });
});

describe("access tokens", () => {
  const SECRET = "github_pat_invented-token";
  const STORED = fixtureToken("acme/payments", "missing", 0);
  const withToken = (token = STORED): GitHubAppStatus => ({
    state: "notConfigured", tokens: [token],
    projects: [{ projectId: "proj-payments", projectName: "Payments API", repository: "acme/payments", installation: "notInstalled", actsAs: "token" }],
  });

  it("goes to the server once, trimmed, and is in no answer or failure", async () => {
    const { github, sent } = port(ADMIN, (method) => method === "githubToken.remove" ? { removed: true } : method === "githubToken.set" ? { token: STORED } : new ControlFailure("operationFailed", "GitHub said no"));
    const stored = await github.setToken(" acme/payments ", ` ${SECRET}\n`);
    expect(stored).toEqual({ ok: true, value: STORED });
    expect(sent).toEqual([{ method: "githubToken.set", params: { repository: "acme/payments", token: SECRET } }]);
    expect(await github.removeToken("acme")).toEqual({ ok: true, value: null });
    expect(await github.checkToken("acme")).toEqual({ ok: false, message: "Checking the access token failed: GitHub said no" });
    expect(sent.slice(1).map((entry) => entry.params)).toEqual([{ owner: "acme" }, { owner: "acme" }]);
  });

  it("is checked before it is sent, without repeating it", () => {
    for (const value of ["acme", "acme/payments", "https://github.com/acme/payments/"]) expect(ownerOf(value)).toBe("acme");
    for (const value of ["", "acme/a/b", "-acme/x", "https://evil.example/acme/x", "acme/a b"]) expect(ownerOf(value)).toBeNull();
    expect(tokenProblem(SECRET)).toBeNull();
    for (const token of [" ", `${SECRET} ${SECRET}`, "x".repeat(1025)]) {
      expect(tokenProblem(token)).not.toBeNull();
      expect(tokenProblem(token)).not.toContain("invented");
    }
  });

  it("has a password field that nothing fills in or submits by name", () => {
    const html = renderToStaticMarkup(createElement(TokenForm, { connected: true, send: () => null, onSent: () => {} }));
    const field = /<input[^>]*type="password"[^>]*>/.exec(html)?.[0] ?? "";
    expect(field).toContain("autoComplete=\"off\"");
    expect(field).not.toMatch(/ (value|name)=/);
    expect(html.match(/<input/g)).toHaveLength(1);
  });

  it("says which permissions to tick and what using a token means", () => {
    const html = renderToStaticMarkup(createElement(TokenGuide));
    for (const text of ["https://github.com/settings/personal-access-tokens/new", "Contents: Read and write", "Pull requests: Read and write", "Commit statuses: Read and write", "Checks: Read-only", "Actions: Read-only", "only if agents should change workflow files", "appears under the token&#x27;s account", "approve its own pull requests", "enough to follow and review pull requests", "must stay off"]) expect(html).toContain(text);
  });

  it("offers both ways to an admin, the App first, and neither to a viewer", () => {
    const admin = render(NONE, true);
    expect(admin.indexOf("GitHub App (recommended)")).toBeGreaterThan(-1);
    expect(admin.indexOf("GitHub App (recommended)")).toBeLessThan(admin.indexOf("Access token"));
    expect(render(FIXTURE_GITHUB_APP, true)).toContain("Add an access token");
    expect(render(FIXTURE_GITHUB_APP, false)).not.toContain("Add an access token");
  });

  it("shows what is missing with its effect, and what GitHub does not say as unknown", () => {
    const html = render(withToken(), true);
    for (const text of ["Missing: Commit statuses: Read and write", "commit statuses cannot be read, and results are not written to commits", "Repository permissions", "Unknown until first used", "Contents: Read and write", "1970-04-01", "Accepted"]) expect(html).toContain(text);
    expect(howToAddPermissions({ ...STORED, kind: "classic" }, [{ permission: "workflows", access: "write", state: "missing" }])).toContain("tick workflow,");
    const viewer = render(withToken(), false);
    expect(viewer).toContain("ayse-demir");
    expect(viewer).not.toMatch(/<button|<input|<form/);
  });

  it("does not call a token accepted that sees only public repositories", () => {
    const seen = fixtureToken("acme/website", "github_pat_public", 0);
    const html = render(withToken(seen), true);
    for (const text of ["Sees only public repositories", "may still have to approve the token", "does not show that the token was given access: Contents: Read-only"]) expect(html).toContain(text);
    expect(html).not.toContain(">Accepted<");
    expect(html).not.toContain("Works:");
    // One public repository among private ones: only its reads prove nothing.
    const { onlyPublicRepositories: _, ...some } = seen;
    expect(render(withToken(some), true)).toContain("Accepted");
    expect(render(withToken(some), true)).not.toContain("Works:");
  });

  it("says that a rejected token stops the work, and that unreadable ones must go", () => {
    expect(render(withToken({ ...STORED, state: "rejected" }), true)).toContain("does not switch to another login");
    const unreadable = render({ ...NONE, tokensUnreadable: true }, true);
    expect(unreadable).toContain("Remove stored tokens");
    expect(unreadable).not.toContain("type=\"password\"");
  });

  it("counts as signed in while GitHub accepts it", () => {
    expect(githubCheck([], withToken())).toMatchObject({ ok: true, detail: expect.stringContaining("acme (as ayse-demir)") });
    expect(githubCheck(null, withToken()).ok).toBe(true);
    expect(githubCheck([], withToken({ ...STORED, state: "expired" })).ok).toBe(false);
  });

  it("lets agents push without an App, unless GitHub refuses it", () => {
    const waits = (token = STORED) => githubWaits("proj-payments", withToken(token));
    expect(waits()).toEqual([]);
    expect(waits({ ...STORED, state: "rejected" })[0]).toContain("does not accept the access token");
    expect(waits({ ...STORED, repositories: [{ repository: "Acme/Payments", permissions: [{ permission: "contents", access: "write", state: "missing" }] }] })[0]).toContain("may not push");
    expect(githubWaits("proj-payments", NONE)[0]).toContain("no access token");
  });
});
