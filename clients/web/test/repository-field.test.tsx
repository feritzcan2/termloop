// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { matchingRepositories, type GitHubAppPort, type GitHubRepositoryList } from "../src/renderer/state/github-app.js";
import { fixtureGitHubApp } from "../src/renderer/transport/fixture/fixture-github.js";
import { fixtureProjectSetup } from "../src/renderer/transport/fixture/fixture-setup.js";
import { AddProjectView } from "../src/renderer/ui/AddProject.js";

const LIST: GitHubRepositoryList = {
  connected: true, failures: [],
  owners: [
    { owner: "acme", repositories: [
      { repository: "acme/ledger", private: true },
      { repository: "acme/payments", private: true, projectId: "p1" },
      { repository: "acme/website", private: false },
    ] },
    { owner: "octo", repositories: [{ repository: "octo/engine\u202e", private: true }] },
  ],
};

describe("choosing the repository of a new Project", () => {
  let host: HTMLElement;
  let root: Root;
  beforeEach(() => {
    vi.useFakeTimers();
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    host = document.body.appendChild(document.createElement("div"));
    root = createRoot(host);
  });
  afterEach(async () => {
    await act(async () => root.unmount());
    host.remove();
    vi.useRealTimers();
  });

  const settle = () => act(async () => { await vi.advanceTimersByTimeAsync(2_000); });
  const field = () => host.querySelector<HTMLInputElement>("input[placeholder='owner/name']")!;
  const options = () => [...host.querySelectorAll<HTMLElement>("[role=option]")];
  const active = () => {
    const id = field().getAttribute("aria-activedescendant");
    return id === null ? null : document.getElementById(id)!.firstChild!.textContent;
  };
  const key = (name: string) => act(async () => {
    const event = new KeyboardEvent("keydown", { key: name, bubbles: true, cancelable: true });
    // jsdom does not send a form on Enter by itself.
    if (field().dispatchEvent(event) && name === "Enter") field().form!.requestSubmit();
  });
  const type = (value: string) => act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(field(), value);
    field().dispatchEvent(new Event("input", { bubbles: true }));
  });
  const open = async (repositories: GitHubAppPort["repositories"], admin = true) => {
    const github = { ...fixtureGitHubApp(admin), repositories: vi.fn(repositories) };
    const setup = fixtureProjectSetup(() => {}, () => 0, github);
    const cloneRepository = vi.fn(setup.cloneRepository);
    await act(async () => root.render(createElement(AddProjectView, { setup: { ...setup, cloneRepository }, github: { port: github, admin, connected: true }, connected: true })));
    await settle();
    return { github, cloneRepository };
  };
  const listed = async () => ({ ok: true, value: LIST }) as const;

  it("is a combobox that the keyboard alone can use, skipping what already is a Project", async () => {
    const { cloneRepository } = await open(listed);
    expect(field().getAttribute("role")).toBe("combobox");
    expect(field().getAttribute("aria-expanded")).toBe("false");
    expect(options()).toHaveLength(0);
    await key("ArrowDown");
    expect(field().getAttribute("aria-expanded")).toBe("true");
    expect(document.getElementById(field().getAttribute("aria-controls")!)!.getAttribute("role")).toBe("listbox");
    expect([...host.querySelectorAll("[role=group]")].map((group) => document.getElementById(group.getAttribute("aria-labelledby")!)!.textContent)).toEqual(["acme", "octo"]);
    expect(options().map((option) => option.textContent)).toEqual(["acme/ledgerPrivate", "acme/paymentsPrivate · Already a Project", "acme/websitePublic", "octo/enginePrivate"]);
    expect(active()).toBe("acme/ledger");
    await key("ArrowDown");
    expect(active()).toBe("acme/website");
    await key("ArrowUp");
    await key("ArrowUp");
    expect(active()).toBe("octo/engine");
    await key("Escape");
    expect(field().getAttribute("aria-expanded")).toBe("false");
    expect(active()).toBeNull();
    await key("ArrowDown");
    await key("Enter");
    expect(field().value).toBe("acme/ledger");
    expect(cloneRepository).not.toHaveBeenCalled();
    // Opened again it is whole, at what was chosen.
    await key("ArrowDown");
    expect(options()).toHaveLength(4);
    expect(active()).toBe("acme/ledger");
    await key("Escape");
    await key("Enter");
    expect(cloneRepository).toHaveBeenCalledExactlyOnceWith("acme/ledger");
  });

  it("filters while typing and sends a name that is not in the list as it is", async () => {
    const { cloneRepository } = await open(listed);
    await type("WEB");
    expect(options().map((option) => option.firstChild!.textContent)).toEqual(["acme/website"]);
    expect(active()).toBeNull();
    await type("elsewhere/tool");
    expect(options()).toHaveLength(0);
    expect(host.textContent).toContain("Not in the list. It can still be added as typed.");
    await key("Enter");
    expect(cloneRepository).toHaveBeenCalledExactlyOnceWith("elsewhere/tool");
    expect(matchingRepositories(LIST, "https://github.com/acme/ledger/").flatMap((entry) => entry.repositories)).toHaveLength(1);
  });

  it("takes a click, but not on a Project", async () => {
    await open(listed);
    await act(async () => host.querySelector<HTMLButtonElement>("button[aria-label='Show the repositories']")!.click());
    await act(async () => options()[1]!.click());
    expect(field().value).toBe("");
    expect(options()[1]!.getAttribute("aria-disabled")).toBe("true");
    await act(async () => options()[2]!.click());
    expect(field().value).toBe("acme/website");
    expect(options()).toHaveLength(0);
  });

  it("works as a plain field without a list, and says why there is none", async () => {
    const { github, cloneRepository } = await open(async () => ({ ok: false, message: "This server runs an older version that cannot do this." }));
    expect(field().getAttribute("role")).toBeNull();
    expect(host.textContent).toContain("could not be read, so type the name. This server runs an older version");
    await act(async () => [...host.querySelectorAll("button")].find((entry) => entry.textContent === "Try again")!.click());
    await settle();
    expect(github.repositories).toHaveBeenCalledTimes(2);
    await type("acme/ledger");
    await key("Enter");
    expect(cloneRepository).toHaveBeenCalledExactlyOnceWith("acme/ledger");
  });

  it("names a source that failed, a cut list and an owner of whom only public ones show", async () => {
    await open(async () => ({ ok: true, value: { ...LIST, more: true, owners: [{ ...LIST.owners[0]!, onlyPublicRepositories: true }], failures: [{ source: "token", owner: "octo", reason: "credentialsInvalid" }, { source: "app", reason: "timeout" }] } }));
    for (const text of ["Access token for octo: GitHub does not accept the token", "GitHub App: GitHub took too long to answer.", "There are more repositories than are listed here", "only public repositories, which anyone can see. If acme has private ones, an organization may still have to approve the token"]) expect(host.textContent).toContain(text);
  });

  it("says when there is nothing to ask with or to show, and asks nothing for a viewer", async () => {
    await open(async () => ({ ok: true, value: { connected: false, owners: [], failures: [] } }));
    expect(host.textContent).toContain("connect the GitHub App or an access token");
    await act(async () => root.render(null));
    await open(async () => ({ ok: true, value: { connected: true, owners: [], failures: [] } }));
    expect(host.textContent).toContain("no repository, so type the name");
    await act(async () => root.render(null));
    const { github } = await open(listed, false);
    expect(github.repositories).not.toHaveBeenCalled();
  });

  it("reads the list again once a token was stored on the page", async () => {
    const fixture = fixtureGitHubApp(true);
    const { github } = await open(fixture.repositories);
    await type("octo/private");
    await key("Enter");
    await settle();
    await act(async () => host.querySelectorAll<HTMLInputElement>("input[type=radio]")[1]!.click());
    const password = host.querySelector<HTMLInputElement>("input[type=password]")!;
    await act(async () => { password.value = "github_pat_invented"; password.form!.requestSubmit(); });
    await act(async () => { await vi.advanceTimersByTimeAsync(250); });
    expect(github.repositories).toHaveBeenCalledTimes(2);
  });
});
