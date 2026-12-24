// @vitest-environment jsdom
import { act, createElement, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { GitHubAppPort } from "../src/renderer/state/github-app.js";
import { fixtureGitHubApp, fixtureToken } from "../src/renderer/transport/fixture/fixture-github.js";
import { fixtureProjectSetup } from "../src/renderer/transport/fixture/fixture-setup.js";
import { AddProjectView } from "../src/renderer/ui/AddProject.js";
import { GitHubAppView } from "../src/renderer/ui/GitHubApp.js";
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
    const send = vi.fn((_token: string) => new Promise<Awaited<ReturnType<GitHubAppPort["setToken"]>>>((resolve) => { answer = resolve; }));
    const onStored = vi.fn();
    await show(createElement(TokenForm, { connected: true, send, onSent: onStored }));
    await type(password(), SECRET);
    await submit(password());
    expect(send).toHaveBeenCalledExactlyOnceWith(SECRET);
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

  const repository = () => host.querySelector<HTMLInputElement>("input[placeholder='owner/name']")!;
  const button = (text: string) => [...host.querySelectorAll("button")].find((entry) => entry.textContent === text)!;
  const press = (text: string) => act(async () => button(text).click());
  const addProject = async (github: GitHubAppPort, setup = fixtureProjectSetup(() => {}, () => 0, github), initialRepository = "") => {
    vi.useFakeTimers();
    await show(createElement(AddProjectView, { setup, github: { port: github, admin: true, connected: true }, connected: true, initialRepository }));
    await settle();
  };
  const refusedPrivate = async () => {
    await type(repository(), "octo/private");
    await submit(repository());
    await settle();
    await act(async () => host.querySelectorAll<HTMLInputElement>("input[type=radio]")[1]!.click());
  };

  it("is offered in Add project once a repository cannot be read, and then goes on cloning it", async () => {
    await addProject(fixtureGitHubApp(true));
    expect(host.textContent).not.toContain("Connect GitHub");
    await refusedPrivate();
    expect(host.textContent).not.toContain("Repository or owner");
    await type(password(), SECRET);
    await submit(password());
    expect(repository().disabled).toBe(true);
    await settle();
    await settle();
    expect(window.location.hash).toMatch(/^#\/projects\/fixture-added-1/);
    expect(host.innerHTML).not.toContain(SECRET);
  });

  it("says at the repository field that it needs one, and keeps the token unsent", async () => {
    const github = fixtureGitHubApp(true);
    const setToken = vi.fn(github.setToken);
    await addProject({ ...github, setToken });
    await refusedPrivate();
    await type(repository(), "");
    await type(password(), SECRET);
    await submit(password());
    expect(setToken).not.toHaveBeenCalled();
    expect(repository().getAttribute("aria-invalid")).toBe("true");
    expect(document.activeElement).toBe(repository());
    expect(host.textContent).toContain("Enter a GitHub repository.");
  });

  it("leaves the clone to the button while no agent can run", async () => {
    const github = fixtureGitHubApp(true);
    const setup = fixtureProjectSetup(() => {}, () => 0, github);
    const cloneRepository = vi.fn(setup.cloneRepository);
    const readiness: typeof setup.readiness = async () => ({ ok: true, value: { github: { ok: false, title: "GitHub", detail: "Not signed in." }, agents: [] } });
    await addProject(github, { ...setup, cloneRepository, readiness }, "octo/private");
    expect(repository().value).toBe("octo/private");
    await act(async () => host.querySelectorAll<HTMLInputElement>("input[type=radio]")[1]!.click());
    await type(password(), SECRET);
    await submit(password());
    await settle();
    expect(cloneRepository).not.toHaveBeenCalled();
    expect(host.textContent).toContain("Press Add project to go on.");
  });

  const settings = async (github: GitHubAppPort) => {
    vi.useFakeTimers();
    await show(createElement(GitHubAppView, { access: { port: github, admin: true, connected: true }, returned: null }));
    await settle();
  };

  it("in Settings is stored at once for one owner, with a way to add what it sees", async () => {
    await settings(fixtureGitHubApp(true));
    await type(password(), SECRET);
    await submit(password());
    await settle();
    expect(host.textContent).toContain("Token stored");
    expect(host.textContent).toContain("Private, write access unknown until first used");
    expect(host.textContent).toContain("Public, visible to any token, no write access");
    expect(host.querySelector("a[aria-label='Add project acme/ledger']")!.getAttribute("href")).toBe("#/add-project?repository=acme%2Fledger");
    expect(host.querySelector("a[aria-label='Add project acme/payments']")).toBeNull();
    expect(host.textContent).toContain("Already a Project");
    expect(host.innerHTML).not.toContain(SECRET);
  });

  it("in Settings says at once when it sees only public repositories", async () => {
    await settings(fixtureGitHubApp(true));
    await type(password(), "github_pat_invented_public");
    await submit(password());
    await settle();
    expect(host.querySelector("[aria-labelledby]")!.textContent).toContain("If acme has private ones, an organization may still have to approve the token");
  });

  it("lets the admin choose among several owners, with none ticked, and names no token again", async () => {
    const github = fixtureGitHubApp(true);
    const chooseTokenOwners = vi.fn(github.chooseTokenOwners);
    const cancelTokenChoice = vi.fn(github.cancelTokenChoice);
    await settings({ ...github, chooseTokenOwners, cancelTokenChoice });
    await type(password(), "ghp_invented");
    await submit(password());
    await settle();
    const boxes = [...host.querySelectorAll<HTMLInputElement>("input[type=checkbox]")];
    expect(boxes.map((box) => box.checked)).toEqual([false, false, false]);
    expect(button("Store for the ticked owners").disabled).toBe(true);
    expect(host.textContent).toContain("There are more repositories than are listed here.");
    expect(host.textContent).toContain("Show all 14");
    await act(async () => boxes[1]!.click());
    await press("Store for the ticked owners");
    await settle();
    expect(chooseTokenOwners).toHaveBeenCalledExactlyOnceWith(expect.stringContaining("choice-"), ["acme"]);
    expect(JSON.stringify(chooseTokenOwners.mock.calls)).not.toContain("invented");
    expect(host.textContent).toContain("Token stored");
    expect(host.textContent).not.toContain("octo/service-1");
    expect(cancelTokenChoice).not.toHaveBeenCalled();
  });

  it("has the server forget a token nobody chose an owner for", async () => {
    const github = fixtureGitHubApp(true);
    const cancelTokenChoice = vi.fn(github.cancelTokenChoice);
    await settings({ ...github, cancelTokenChoice });
    const sendClassic = async () => {
      await type(password(), "ghp_invented");
      await submit(password());
    };
    await sendClassic();
    await settle();
    await press("Cancel");
    await settle();
    expect(cancelTokenChoice).toHaveBeenCalledTimes(1);
    expect(host.textContent).not.toContain("Choose the owners");
    // Left before the server answered.
    await sendClassic();
    await show(createElement("p"));
    await settle();
    expect(cancelTokenChoice).toHaveBeenCalledTimes(2);
  });
});
