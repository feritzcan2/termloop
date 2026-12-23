// @vitest-environment jsdom
import { act, createElement, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { GitHubAppPort } from "../src/renderer/state/github-app.js";
import { fixtureGitHubApp, fixtureToken } from "../src/renderer/transport/fixture/fixture-github.js";
import { fixtureProjectSetup } from "../src/renderer/transport/fixture/fixture-setup.js";
import { AddProjectView } from "../src/renderer/ui/AddProject.js";
import { TokenForm } from "../src/renderer/ui/GitHubToken.js";

const SECRET = "github_pat_invented-missing";

describe("giving the server an access token", () => {
  let host: HTMLElement;
  let root: Root;
  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    host = document.body.appendChild(document.createElement("div"));
    root = createRoot(host);
  });
  afterEach(async () => {
    await act(async () => root.unmount());
    host.remove();
    vi.useRealTimers();
  });

  const show = (element: ReactElement) => act(async () => root.render(element));
  const settle = () => act(async () => { await vi.advanceTimersByTimeAsync(2_000); });
  const type = (input: HTMLInputElement, value: string) => act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  const submit = (input: HTMLInputElement) => act(async () => { input.form!.requestSubmit(); });
  const password = () => host.querySelector<HTMLInputElement>("input[type=password]")!;

  it("empties the field as soon as it is sent, before any answer and after a refusal", async () => {
    let answer: (value: Awaited<ReturnType<GitHubAppPort["setToken"]>>) => void = () => {};
    const setToken = vi.fn(() => new Promise<Awaited<ReturnType<GitHubAppPort["setToken"]>>>((resolve) => { answer = resolve; }));
    const onStored = vi.fn();
    await show(createElement(TokenForm, { port: { ...fixtureGitHubApp(true), setToken }, connected: true, repository: "acme/payments", onStored }));
    await type(password(), SECRET);
    await submit(password());
    expect(setToken).toHaveBeenCalledExactlyOnceWith("acme/payments", SECRET);
    expect(password().value).toBe("");
    await act(async () => answer({ ok: false, message: "GitHub does not accept this access token." }));
    expect(host.textContent).toContain("GitHub does not accept this access token.");
    expect(password().value).toBe("");

    await type(password(), SECRET);
    await submit(password());
    const token = fixtureToken("acme/payments", SECRET, 0);
    await act(async () => answer({ ok: true, value: token }));
    expect(onStored).toHaveBeenCalledExactlyOnceWith(token);
    expect(document.documentElement.outerHTML + window.location.href).not.toContain(SECRET);
    expect(localStorage.length + sessionStorage.length).toBe(0);
  });

  it("is offered in Add project once a repository cannot be read, and then it can", async () => {
    vi.useFakeTimers();
    const github = fixtureGitHubApp(true);
    await show(createElement(AddProjectView, { setup: fixtureProjectSetup(() => {}, () => 0, github), github: { port: github, admin: true, connected: true }, connected: true }));
    await settle();
    expect(host.textContent).not.toContain("Connect GitHub");
    const repository = () => host.querySelector<HTMLInputElement>("input[placeholder='owner/name']")!;
    await type(repository(), "octo/private");
    await submit(repository());
    await settle();
    expect(host.textContent).toContain("Connect GitHub");
    expect(password()).toBeNull();
    await act(async () => host.querySelectorAll<HTMLInputElement>("input[type=radio]")[1]!.click());
    await type(password(), SECRET);
    await submit(password());
    await settle();
    expect(host.textContent).toContain("Missing: Commit statuses: Read and write");
    expect(host.textContent).toContain("Access token stored for octo (as ayse-demir)");
    expect(host.innerHTML).not.toContain(SECRET);
    expect(host.textContent).not.toContain("Adding the repository failed");
    await submit(repository());
    await settle();
    expect(host.textContent).toContain("Added private.");
  });
});
