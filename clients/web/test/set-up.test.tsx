// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { serverTroubles } from "../src/renderer/model/server-trouble.js";
import { PendingGitHubReturn, receiveGitHubReturn, rememberGitHubPlace, type GitHubAppPort } from "../src/renderer/state/github-app.js";
import { ProjectionStore } from "../src/renderer/state/projection-store.js";
import type { SetupReadiness } from "../src/renderer/state/server-readiness.js";
import { fixtureAgents } from "../src/renderer/transport/fixture/fixture-setup.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { fixtureToken } from "../src/renderer/transport/fixture/fixture-github.js";
import { createFixtureTransport, type FixtureTransportOptions } from "../src/renderer/transport/fixture/fixture-transport.js";
import type { TeamsTransport } from "../src/renderer/transport/teams-transport.js";
import { App } from "../src/renderer/ui/App.js";

const NOW = Date.UTC(2026, 11, 24, 12, 0);
let host: HTMLElement;
let root: Root;
let store: ProjectionStore | null = null;
beforeEach(() => {
  vi.useFakeTimers();
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  window.matchMedia = ((media: string) => ({ matches: false, media, addEventListener: () => {}, removeEventListener: () => {} })) as never;
  window.location.hash = "#/";
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  store?.stop();
  host.remove();
  localStorage.clear();
  sessionStorage.clear();
  vi.useRealTimers();
});

const pass = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
const open = async (options: FixtureTransportOptions, change: (transport: TeamsTransport) => TeamsTransport = (transport) => transport, githubReturn?: PendingGitHubReturn) => {
  store = new ProjectionStore(change(createFixtureTransport({ scenario: "new", latencyMs: 1, ...options })));
  store.start();
  await act(async () => root.render(createElement(App, { source: store!, ...(githubReturn ? { githubReturn } : {}) })));
  await pass(1_500);
};
const go = (hash: string) => act(async () => { window.location.hash = hash; window.dispatchEvent(new HashChangeEvent("hashchange")); });
const main = () => host.querySelector("main")!;
/** The rows as "title: words", with the ready ones ticked. */
const rows = () => [...main().querySelectorAll(".set-up-rows > li")].map((row) => `${row.classList.contains("ready") ? "+" : "-"} ${row.querySelector(".set-up-title")!.textContent}: ${row.querySelector(".set-up-state")?.textContent ?? ""}`);
const buttons = () => [...main().querySelectorAll(".set-up-rows .button")].map((button) => button.textContent);
const press = async (text: string, wait = 1_500) => {
  await act(async () => [...main().querySelectorAll<HTMLElement>("button, summary")].find((entry) => entry.textContent === text)!.click());
  await pass(wait);
};

describe("setting up a new server", () => {
  it("lists what is there and gives only the first open row a button", async () => {
    await open({ programs: "new", github: "none" });
    expect(rows()).toEqual(["+ Docker: Ready", "- Claude Code: Installed, not signed in.", "- GitHub: ", "- First project: "]);
    expect(buttons()).toEqual(["Sign in"]);
    expect(host.querySelector(".side-nav [aria-current=page]")!.textContent).toBe("Set up TermLoop");
    expect(main().textContent).not.toMatch(/slack/i);
  });

  it("goes on by itself from the agent to GitHub to the first Project, and leaves the menu", async () => {
    await open({ programs: "new", github: "none" });
    await press("Sign in", 3_000);
    const code = main().querySelector<HTMLInputElement>("input")!;
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(code, "good");
    await act(async () => { code.dispatchEvent(new Event("input", { bubbles: true })); code.form!.requestSubmit(); });
    await pass(5_000);
    expect(rows().slice(1, 3)).toEqual(["+ Claude Code: Signed in", "- GitHub: Not connected."]);
    expect(buttons()).toEqual(["Connect GitHub"]);
    expect((document.activeElement as HTMLElement).dataset["open"]).toBe("true");

    await press("Connect GitHub");
    expect(document.activeElement!.getAttribute("aria-label")).toBe("Connect GitHub");
    await act(async () => main().querySelectorAll<HTMLInputElement>("input[type=radio]")[1]!.click());
    const token = main().querySelector<HTMLInputElement>("input[type=password]")!;
    token.value = "github_pat_example";
    await act(async () => token.form!.requestSubmit());
    await pass(3_000);
    expect(rows().slice(2)).toEqual(["+ GitHub: Connected", "- First project: "]);

    const repository = main().querySelector<HTMLInputElement>("input[placeholder='owner/name']")!;
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(repository, "acme/ledger");
    await act(async () => { repository.dispatchEvent(new Event("input", { bubbles: true })); repository.form!.requestSubmit(); });
    // Listed already, but not set up yet: the page stays.
    await pass(600);
    expect(main().textContent).toContain("Setting up…");
    await pass(3_000);
    expect(window.location.hash).toBe("#/projects/fixture-added-1");
    await go(window.location.hash);
    await go("#/");
    await pass(1_000);
    expect(host.textContent).not.toContain("Set up TermLoop");
  });

  it("names what to do about Docker without holding up the rest, and notices it by itself", async () => {
    let kind: "stopped" | "ok" = "stopped";
    await open({ docker: "stopped", programs: "new" }, (transport) => ({ ...transport, docker: { ...transport.docker!, capacity: () => createFixtureTransport({ scenario: "admin", docker: kind }).docker!.capacity() } }));
    expect(rows()[0]).toBe("- Docker: Start Docker on the server's computer.");
    expect(buttons()).toEqual(["Sign in"]);
    kind = "ok";
    await pass(5_000);
    expect(rows()[0]).toBe("+ Docker: Ready");
  });

  it("waits for the App to be installed, and goes on once it is", async () => {
    let installed = false;
    await open({ github: "uninstalled" }, (transport) => {
      const github = { ...transport.github!, repositories: async () => ({ ok: true, value: { connected: true, failures: [], owners: installed ? [{ owner: "acme", repositories: [{ repository: "acme/ledger", private: true }] }] : [] } }) } as GitHubAppPort;
      return { ...transport, github };
    });
    expect(rows()[2]).toBe("- GitHub: TermLoop Teams Acme is not installed on a repository yet.");
    expect(main().querySelector(".set-up-rows a.button")!.getAttribute("href")).toBe("https://github.com/apps/termloop-teams-acme/installations/new");
    installed = true;
    await pass(6_000);
    expect(rows()[2]).toBe("+ GitHub: Connected");
  });

  it("finishes the App GitHub sent the browser back with, once", async () => {
    const complete = vi.fn(async () => ({ ok: false, message: "The time to finish is over." }) as const);
    await open({ github: "none" }, (transport) => ({ ...transport, github: { ...transport.github!, complete } }), new PendingGitHubReturn({ code: "secret-code", state: "s" }));
    expect(complete).toHaveBeenCalledExactlyOnceWith({ code: "secret-code", state: "s" });
    expect(main().querySelector("[role=alert]")!.textContent).toBe("The time to finish is over.");
    expect(buttons()).toEqual(["Connect GitHub"]);
    expect(host.innerHTML).not.toContain("secret-code");
  });

  it("tells a viewer in one sentence that an admin has to", async () => {
    await open({ scenario: "newViewer" });
    expect(main().querySelector(".page-body")!.textContent).toBe("An admin has to finish setting up this server.");
    expect(main().querySelector("button:not(.menu-toggle), .button")).toBeNull();
    expect(host.querySelector(".side-nav")!.textContent).not.toContain("Set up");
  });
});

describe("where GitHub sends the browser back to", () => {
  const back = () => {
    const replaceState = vi.fn();
    receiveGitHubReturn({ pathname: "/", search: "?code=a&state=b" }, { replaceState }, "#/github", () => sessionStorage);
    return replaceState.mock.calls[0]![2];
  };
  it("is the setup when it left from there, and only then", () => {
    rememberGitHubPlace(() => sessionStorage, "");
    expect(back()).toBe("/#/");
    expect(back()).toBe("/#/github");
    rememberGitHubPlace(() => sessionStorage, "#/");
    rememberGitHubPlace(() => sessionStorage, "#/github");
    expect(back()).toBe("/#/github");
    sessionStorage.setItem("termloop-teams.github-place", "//evil.example");
    expect(back()).toBe("/#/github");
    expect(() => rememberGitHubPlace(() => { throw new Error("off"); }, "#/")).not.toThrow();
  });
});

describe("what a server with Projects lost", () => {
  const snapshot = demoSnapshot(NOW);
  const readiness = (change: Partial<SetupReadiness> = {}): SetupReadiness => ({ github: { ok: true, title: "", detail: "" }, agents: fixtureAgents(), ...change });

  it("says nothing while all is well or unknown, nor of a program nobody uses", () => {
    expect(serverTroubles(snapshot, readiness(), "available")).toEqual([]);
    expect(serverTroubles(snapshot, null, undefined)).toEqual([]);
    expect(serverTroubles({ ...snapshot, projects: [] }, readiness({ agents: fixtureAgents([]).map((agent) => ({ ...agent, usable: false })) }), "available")).toEqual([]);
  });

  it("names a lost sign-in, a rejected token and Docker, each with its page", () => {
    const signedOut = fixtureAgents([{ agentId: "claude", label: "Claude Code", installed: true, version: null, authState: "signedOut", installSupported: true, busy: false, operation: null, accountId: "default" }]);
    const troubles = serverTroubles(snapshot, readiness({ agents: signedOut, githubStatus: { state: "notConfigured", projects: [], tokens: [{ ...fixtureToken("acme/ledger", "x", NOW), state: "expired" }] } }), "engineNotAnswering");
    expect(troubles).toEqual([
      { words: "Docker is not running, so agents that write code or run tests wait.", mark: "Docker is not running", todo: "Start Docker", fix: "Open Docker", view: "docker" },
      { words: "Claude Code is not signed in, so its agents wait.", mark: "Claude Code is not signed in", todo: "Sign in Claude Code", fix: "Sign in", view: "teamRuntimes" },
      { words: "GitHub no longer accepts the access token for acme.", mark: "GitHub does not work", todo: "Replace the GitHub token for acme", fix: "Open GitHub", view: "github" },
    ]);
  });

  it("stands at the top of the pages of an admin, but not on the page that mends it", async () => {
    await open({ scenario: "admin", programs: "new", docker: "stopped" });
    expect([...host.querySelectorAll(".trouble-banner a")].map((link) => link.getAttribute("href"))).toEqual(["#/docker", "#/runtimes"]);
    await go("#/runtimes");
    await pass(1_000);
    expect([...host.querySelectorAll(".trouble-banner a")].map((link) => link.getAttribute("href"))).toEqual(["#/docker"]);
  });

  it("is not shown to a viewer", async () => {
    await open({ scenario: "viewer", programs: "new", docker: "stopped" });
    expect(host.querySelector(".trouble-banner")).toBeNull();
  });
});
