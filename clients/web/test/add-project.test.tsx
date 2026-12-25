// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { fixtureAgentSetup } from "../src/renderer/transport/fixture/fixture-agent-setup.js";
import { fixtureProjectSetup } from "../src/renderer/transport/fixture/fixture-setup.js";
import { fixtureTeam } from "../src/renderer/transport/fixture/fixture-team.js";
import type { TeamsProjectSnapshot } from "../src/renderer/state/teams-snapshot.js";
import { AddProjectView } from "../src/renderer/ui/AddProject.js";

describe("adding a Project", () => {
  let host: HTMLElement;
  let root: Root;
  beforeEach(() => {
    vi.useFakeTimers();
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    window.location.hash = "#/add-project";
    host = document.body.appendChild(document.createElement("div"));
    root = createRoot(host);
  });
  afterEach(async () => {
    await act(async () => root.unmount());
    host.remove();
    vi.useRealTimers();
  });

  const settle = () => act(async () => { await vi.advanceTimersByTimeAsync(3_000); });
  const button = (text: string) => [...host.querySelectorAll("button")].find((entry) => entry.textContent === text)!;
  const press = async (text: string) => { await act(async () => button(text).click()); await settle(); };
  const setup = (put: (project: TeamsProjectSnapshot) => void = () => {}) => fixtureProjectSetup(put, () => 0);
  const show = async (props: Partial<Parameters<typeof AddProjectView>[0]>) => {
    await act(async () => root.render(createElement(AddProjectView, { setup: setup(), connected: true, initialRepository: "acme/ledger", ...props })));
    await settle();
  };

  it("opens the Project with its defaults right after the clone", async () => {
    const put = vi.fn();
    await show({ setup: setup(put) });
    await press("Add project");
    const project = put.mock.lastCall![0] as TeamsProjectSnapshot;
    expect(project.pullRequestSources[0]).toMatchObject({ trackedBranches: ["development", "main"] });
    expect(project.pullRequestSources[0]!.publishVerdicts).not.toBe(true);
    expect(project.playbook!.milestones.map((step) => step.title)).toEqual(["PR review", "Merged to development", "Merged to main"]);
    expect(window.location.hash).toBe(`#/projects/${project.project.id}`);
  });

  it("waits until the dashboard lists the Project", async () => {
    await show({ projects: [] });
    await press("Add project");
    expect(window.location.hash).toBe("#/add-project");
    expect(button("Opening…").disabled).toBe(true);
    await show({ projects: ["fixture-added-1"] });
    expect(window.location.hash).toBe("#/projects/fixture-added-1");
  });

  it("tries the rest again without cloning twice", async () => {
    const real = setup();
    const cloneRepository = vi.fn(real.cloneRepository);
    const finish = vi.fn(real.finish).mockResolvedValueOnce({ ok: false, message: "Applying the setup failed: stop here" });
    await show({ setup: { ...real, cloneRepository, finish } });
    await press("Add project");
    expect(host.querySelector("[role=alert]")!.textContent).toBe("ledger was added, but not everything is set up. Applying the setup failed: stop here");
    expect(host.querySelector("a[href='#/projects/fixture-added-1']")).not.toBeNull();
    await press("Try again");
    expect(cloneRepository).toHaveBeenCalledOnce();
    expect(window.location.hash).toBe("#/projects/fixture-added-1");
  });

  it("does not take somebody who left to the Project", async () => {
    const finish = vi.fn(setup().finish);
    await show({ setup: { ...setup(), finish } });
    await act(async () => button("Add project").click());
    await act(async () => root.render(null));
    window.location.hash = "#/health";
    await settle();
    expect(finish).toHaveBeenCalledOnce();
    expect(window.location.hash).toBe("#/health");
  });

  it("offers to sign an agent in first when none can run", async () => {
    const agentSetup = fixtureAgentSetup({ admin: true, now: () => 0, programs: "new" });
    const team = fixtureTeam({ admin: true, now: () => 0, agentSetup, checkAgain: () => {}, actAgain: () => {} });
    await show({ setup: fixtureProjectSetup(() => {}, () => 0, undefined, agentSetup.agents), team });
    expect(host.textContent).toContain("Needed first");
    expect(button("Add project").disabled).toBe(true);
    expect(host.querySelector("button[aria-label='Sign in Claude Code']")).not.toBeNull();
    await press("Use Codex instead");
    expect(host.querySelector("button[aria-label='Install Codex']")).not.toBeNull();
  });
});
