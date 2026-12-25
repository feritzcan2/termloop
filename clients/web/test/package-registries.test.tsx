// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { READ_ONLY_METHODS, TermLoopControlError, type PackageRegistryStatusDto, type ProjectEnvironmentAutomationDto } from "@termloop/contract/current";
import type { ControlConnection } from "../src/renderer/access/access-connection.js";
import { environmentState } from "../src/renderer/model/environment-state.js";
import { asksUserName, refusalWords, registryRows, tokenAdvice } from "../src/renderer/model/package-registry.js";
import type { ConnectionIdentity } from "../src/renderer/state/decision.js";
import type { PackageRegistryPort } from "../src/renderer/state/package-registries.js";
import { ProjectionStore } from "../src/renderer/state/projection-store.js";
import { daemonPackageRegistries, PACKAGE_REGISTRY_METHODS, packageRegistryAllowed } from "../src/renderer/transport/daemon/package-registries.js";
import { fixturePackageRegistries } from "../src/renderer/transport/fixture/fixture-package-registries.js";
import { createFixtureTransport, type FixtureTransportOptions } from "../src/renderer/transport/fixture/fixture-transport.js";
import { App } from "../src/renderer/ui/App.js";
import { ControlFailure } from "./fake-access-server.js";

const NOW = Date.UTC(2026, 11, 24, 12, 0);
const ADMIN: ConnectionIdentity = { origin: "device", scope: "full", device: { deviceId: "a".repeat(32), deviceName: "Dana" } };
const VIEWER: ConnectionIdentity = { origin: "device", scope: "readOnly", device: { deviceId: "b".repeat(32), deviceName: "Laptop" } };
const EMPTY: PackageRegistryStatusDto = { registries: [], needed: [] };

describe("what is said about a registry", () => {
  const automation = (more: Partial<ProjectEnvironmentAutomationDto>): ProjectEnvironmentAutomationDto => ({ state: "general", explanation: "Because.", attempts: [], canRetry: true, waitingFor: "registryPassword", registry: { host: "pkgs.acme.example", kind: "nuget", reason: "missing" }, ...more });

  it("goes by the registry, not by the state, and offers no other try", () => {
    expect(environmentState({ automation: automation({}) })).toMatchObject({ line: "Packages come from pkgs.acme.example.", title: "Needs a password", sentence: "Agents cannot test here until the server can read packages from pkgs.acme.example.", needs: "Needs a password", open: true, again: null });
    expect(environmentState({ automation: automation({ state: "ready", registry: { host: "pkgs.acme.example", reason: "rejected" } }) })).toMatchObject({ line: "The password for pkgs.acme.example is wrong or expired.", title: "Needs a new password", sentence: "Agents work with the packages they have, because pkgs.acme.example no longer accepts the password.", open: true, registry: { reason: "rejected" } });
    // Once it goes on, that is what is said.
    expect(environmentState({ automation: automation({}), setUp: { state: "running", step: "cache", startedAtEpochMs: NOW, tools: [] } })).toMatchObject({ line: "TermLoop is downloading the packages.", registry: null });
    expect(environmentState({ automation: automation({ state: "waiting", registry: undefined as never }) })!.line).toBe("Not prepared yet: its packages need a password");
  });

  it("does not say the same again as something that was tried", () => {
    const attempts: ProjectEnvironmentAutomationDto["attempts"] = [{ source: "recipe", failure: "registryPasswordNeeded", detail: "pkgs.acme.example" }, { source: "agent", failure: "registryPasswordRejected" }];
    expect(environmentState({ automation: automation({ attempts }) })!.attempts.map(({ words }) => words)).toEqual(["Setup agent: the password for its packages was not accepted"]);
  });

  it("links only the exact hosts it knows", () => {
    const to = (host: string) => tokenAdvice(host).link?.href;
    expect(to("pkgs.dev.azure.com")).toContain("learn.microsoft.com");
    expect(to("acme.pkgs.visualstudio.com")).toContain("learn.microsoft.com");
    expect(to("npm.pkg.github.com")).toContain("github.com/settings/tokens");
    expect(to("gitlab.com")).toContain("gitlab.com");
    expect(to("registry.npmjs.org")).toContain("npmjs.com");
    for (const host of ["pkgs.acme.example", "gitlab.com.acme.example", "evilgitlab.com", "gitlab.acme.example", "pkgs.dev.azure.com.acme.example", "npm.pkg.github.com:8443"]) expect(to(host), host).toBeUndefined();
  });

  it("asks for a user name only where one may be needed", () => {
    expect([asksUserName("pkgs.acme.example", "nuget", false), asksUserName("pkgs.acme.example", undefined, false), asksUserName("maven.pkg.github.com", "maven", false)]).toEqual([true, true, true]);
    expect([asksUserName("npm.acme.example", "npm", false), asksUserName("crates.acme.example", "cargo", false), asksUserName("pkgs.dev.azure.com", "nuget", true)]).toEqual([false, false, false]);
    expect(asksUserName("npm.acme.example", "npm", true)).toBe(true);
  });

  it("outlasts what a newer server says", () => {
    expect(refusalWords("moon" as "rejected", "x")).toBe("The server did not do it.");
    const rows = registryRows({ registries: [{ host: "a", state: "accepted", sinceEpochMs: 0, givenAtEpochMs: 0, projectIds: [] }, { host: "b", state: "moon" as "accepted", sinceEpochMs: 0, givenAtEpochMs: 0, projectIds: [] }, { host: "c", state: "rejected", sinceEpochMs: 0, givenAtEpochMs: 0, projectIds: [] }], needed: [{ host: "d", projectIds: ["p"] }] });
    expect(rows.map(({ host, label }) => [host, label])).toEqual([["d", "Password missing"], ["c", "Wrong or expired"], ["a", "Works"], ["b", "Not checked yet"]]);
  });
});

describe("the pages", () => {
  let host: HTMLElement;
  let root: Root;
  let store: ProjectionStore | null;
  beforeEach(() => {
    vi.useFakeTimers({ now: NOW });
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    host = document.body.appendChild(document.createElement("div"));
    root = createRoot(host);
    store = null;
  });
  afterEach(async () => {
    await act(async () => root.unmount());
    host.remove();
    store?.stop();
    window.location.hash = "";
    vi.useRealTimers();
  });
  const pass = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
  const settle = async () => { for (let index = 0; index < 4; index += 1) await pass(300); };
  const open = async (hash: string, options: Partial<FixtureTransportOptions> = {}, port: Partial<PackageRegistryPort> = {}) => {
    window.location.hash = hash;
    const transport = createFixtureTransport({ scenario: "admin", advanceAfterMs: null, ...options });
    store = new ProjectionStore({ ...transport, ...(transport.registries ? { registries: { ...transport.registries, ...port } } : {}) });
    store.start();
    await act(async () => root.render(createElement(App, { source: store! })));
    await settle();
  };
  const line = () => host.querySelector<HTMLElement>(".environment-line");
  const button = (within: Element, text: string) => [...within.querySelectorAll("button")].find((value) => value.textContent === text);
  const press = async (within: Element, text: string) => { await act(async () => button(within, text)!.click()); await settle(); };
  const password = () => host.querySelector<HTMLInputElement>("input[type=password]");
  const send = async (secret: string, user?: string) => {
    password()!.value = secret;
    if (user) host.querySelector<HTMLInputElement>("form input[type=text]")!.value = user;
    await act(async () => { host.querySelector("form")!.requestSubmit(); });
  };

  it("take a first password in place, and then the server goes on by itself", async () => {
    await open("#/projects/proj-infra");
    expect(line()!.textContent).toMatch(/^Packages come from pkgs\.acme\.example\. Add password Why\?/);
    await press(line()!, "Add password");
    expect(button(line()!, "Add password")!.getAttribute("aria-expanded")).toBe("true");
    expect(document.activeElement).toBe(password());
    expect(line()!.textContent).toContain("A token that can only read packages is enough.");
    await send("s3cret-token");
    // Emptied the moment it is sent, not once it is answered.
    expect(password()!.value).toBe("");
    expect(button(line()!, "Checking…")).toBeDefined();
    await settle();
    // What goes on is said in the menu.
    expect(line()).toBeNull();
    expect(document.activeElement).toBe(host.querySelector("main"));
    await pass(2_000);
    expect(host.querySelector(".menu-status")!.textContent).toContain("Installing Node.js 22");
    expect(password()).toBeNull();
    await pass(20_000);
    expect(line()).toBeNull();
  });

  it("say that it was stored until the server says what comes next", async () => {
    await open("#/projects/proj-infra", {}, { give: async () => ({ ok: true, value: { accepted: true, status: EMPTY } }) });
    await press(line()!, "Add password");
    await send("s3cret-token");
    await settle();
    expect(line()!.textContent).toBe("Password stored. The server goes on by itself.");
    await pass(31_000);
    expect(line()!.textContent).toContain("Add password");
  });

  it("say that it is wrong and offer the field again", async () => {
    const replace = vi.fn<PackageRegistryPort["replace"]>(fixturePackageRegistries(() => NOW).replace);
    await open("#/projects/proj-notify", {}, { replace });
    expect(line()!.textContent).toContain("The password for pkgs.dev.azure.com is wrong or expired. Replace password");
    await press(line()!, "Replace password");
    expect(line()!.querySelector("form a")!.getAttribute("href")).toContain("personal-access-tokens");
    expect(line()!.querySelector("form input[type=text]")).toBeNull();
    await send("wrong");
    await settle();
    expect(replace).toHaveBeenCalledWith({ host: "pkgs.dev.azure.com", password: "wrong" });
    expect(line()!.querySelector("[role=alert]")!.textContent).toBe("pkgs.dev.azure.com does not accept it. It may be wrong or expired.");
    expect([password()!.value, password()!.getAttribute("aria-invalid"), document.activeElement === password()]).toEqual(["", "true", true]);
    await send("");
    expect(line()!.querySelector("[role=alert]")!.textContent).toBe("Enter the token or password.");
    expect(replace).toHaveBeenCalledTimes(1);
  });

  it("send a user name only when there is one, and replace what somebody added meanwhile", async () => {
    const theirs: PackageRegistryStatusDto = { registries: [{ host: "pkgs.acme.example", state: "unchecked", sinceEpochMs: NOW, givenAtEpochMs: NOW, projectIds: [] }], needed: [] };
    const give = vi.fn<PackageRegistryPort["give"]>(async () => ({ ok: true, value: { accepted: false, refusal: "alreadyGiven", status: theirs } }));
    const replace = vi.fn<PackageRegistryPort["replace"]>(async () => ({ ok: true, value: { accepted: true, status: theirs } }));
    await open("#/projects/proj-infra/settings", {}, { give, replace });
    await press(host.querySelector("#run-environment")!, "Add password");
    await send(" s3cret ", "dana");
    await settle();
    expect(give).toHaveBeenCalledWith({ host: "pkgs.acme.example", userName: "dana", password: "s3cret" });
    expect(host.querySelector("#run-environment [role=alert]")!.textContent).toContain("Somebody added one meanwhile.");
    host.querySelector<HTMLInputElement>("form input[type=text]")!.value = "";
    await send("s3cret");
    await settle();
    expect(replace).toHaveBeenCalledWith({ host: "pkgs.acme.example", password: "s3cret" });
    expect(document.activeElement).toBe(host.querySelector("#run-environment"));
  });

  it("tell a viewer that an admin has to act, and ask the server nothing", async () => {
    const list = vi.fn<PackageRegistryPort["list"]>();
    await open("#/projects/proj-infra", { scenario: "viewer" });
    expect(line()!.querySelector("p")!.textContent).toBe("Packages come from pkgs.acme.example. An admin has to add a password. Why?");
    expect(button(line()!, "Add password")).toBeUndefined();
    // Even where the source has them.
    store!.stop();
    await act(async () => root.render(null));
    const transport = createFixtureTransport({ scenario: "viewer", advanceAfterMs: null });
    window.location.hash = "#/packages";
    store = new ProjectionStore({ ...transport, registries: { ...fixturePackageRegistries(() => NOW), list } });
    store.start();
    await act(async () => root.render(createElement(App, { source: store! })));
    await settle();
    expect(host.textContent).toContain("Only an admin can see this");
    expect(host.querySelector('a[href="#/packages"]')).toBeNull();
    expect(list).not.toHaveBeenCalled();
  });

  it("list what is stored and what is missing, to replace and remove", async () => {
    await open("#/packages");
    const rows = () => [...host.querySelectorAll<HTMLElement>(".github-tokens > li")];
    const row = (name: string) => rows().find((value) => value.querySelector("strong")!.textContent === name)!;
    expect(host.querySelector('.tabs [aria-current="page"]')!.textContent).toBe("Packages: 2 registries need a password");
    expect(rows().map((value) => [value.querySelector("strong")!.textContent, value.querySelector(".status-chip")!.textContent, value.querySelector(".field-hint")!.textContent])).toEqual([
      ["pkgs.acme.example", "Password missing", "Infrastructure"], ["pkgs.dev.azure.com", "Wrong or expired", "Notifications"],
      ["npm.pkg.github.com", "Works", "Payments API, Checkout API"], ["maven.acme.example:8443", "Not checked yet", "No Project uses it now."],
    ]);
    await press(row("pkgs.dev.azure.com"), "Replace");
    await send("fresh");
    await settle();
    expect(row("pkgs.dev.azure.com").querySelector(".status-chip")!.textContent).toBe("Works");
    button(row("npm.pkg.github.com"), "Remove")!.focus();
    await press(row("npm.pkg.github.com"), "Remove");
    expect(document.activeElement!.textContent).toBe("Keep it");
    await press(row("npm.pkg.github.com"), "Yes, remove it");
    expect(row("npm.pkg.github.com").querySelector(".status-chip")!.textContent).toBe("Password missing");
    expect(document.activeElement!.tagName).toBe("SECTION");
    expect(host.innerHTML).not.toContain("fresh");
  });

  it("say when nothing is needed, and when the server lost them", async () => {
    await open("#/packages", { registries: "none" });
    expect(host.querySelector(".settings-page")!.textContent).toContain("No Project needs a password for its packages.");
    store!.stop();
    await act(async () => root.render(null));
    await open("#/packages", { registries: "unreadable" });
    expect(host.querySelector("[role=alert]")!.textContent).toBe("The server cannot read the stored passwords. Add them again.");
    expect([...host.querySelectorAll(".github-tokens button")].map((value) => value.textContent)).toEqual(Array(3).fill("Add password"));
  });
});

describe("the port", () => {
  function port(identity: ConnectionIdentity, answer: () => unknown) {
    const sent: { method: string; params: unknown }[] = [];
    const connection = { scope: identity.scope, call: async (method: string, params: unknown) => {
      sent.push({ method, params });
      const value = answer();
      if (value instanceof ControlFailure) throw new TermLoopControlError(value.message, value.code, undefined);
      return value;
    } } as unknown as ControlConnection;
    return { registries: daemonPackageRegistries(() => ({ connection, identity })), sent };
  }

  it("sends an admin's calls, and none of a viewer's", async () => {
    const all = async ({ registries }: ReturnType<typeof port>) => [await registries.list(), await registries.give({ host: "h", password: "s" }), await registries.replace({ host: "h", password: "s" }), await registries.remove("h")];
    const admin = port(ADMIN, () => EMPTY);
    expect((await all(admin)).every(({ ok }) => ok)).toBe(true);
    expect(admin.sent.map(({ method }) => method)).toEqual([...PACKAGE_REGISTRY_METHODS]);
    const viewer = port(VIEWER, () => EMPTY);
    expect((await all(viewer)).some(({ ok }) => ok)).toBe(false);
    expect(viewer.sent).toEqual([]);
    for (const method of PACKAGE_REGISTRY_METHODS) {
      expect(READ_ONLY_METHODS as readonly string[]).not.toContain(method);
      expect(packageRegistryAllowed(method, "full", null)).toBe(false);
    }
    expect(packageRegistryAllowed("project.delete", "full", ADMIN)).toBe(false);
  });

  it("never repeats the server's words, which could hold the password", async () => {
    const said = async (failure: unknown) => { const result = await port(ADMIN, () => failure).registries.give({ host: "h", password: "s3cret" }); return result.ok ? "" : result.message; };
    expect(await said(new ControlFailure("invalidMessage", "bad value s3cret"))).toBe("The server did not take it.");
    expect(await said(new ControlFailure("methodNotFound", "no"))).toContain("older version");
    expect(await said(new ControlFailure("serviceBusy", "busy"))).toBe("The server did not answer. Try again.");
  });
});
