// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { PlaybookDto, TeamAgentDto } from "@termloop/contract/current";
import type { GitHubAppPort, GitHubAppStatus } from "../src/renderer/state/github-app.js";
import { routeHref } from "../src/renderer/state/route.js";
import type { ProjectSettingsPort } from "../src/renderer/state/project-settings.js";
import type { RunEnvironmentPort, RunEnvironmentStatus } from "../src/renderer/state/run-environment.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { fixtureEnvironment, fixtureRunEnvironment } from "../src/renderer/transport/fixture/fixture-run-environment.js";
import { ProjectSettingsView } from "../src/renderer/ui/ProjectSettings.js";

const NOW = Date.UTC(2026, 11, 22, 12, 0);
const SNAPSHOT = demoSnapshot(NOW);
const PROJECT = SNAPSHOT.projects.find((value) => value.project.id === "proj-payments")!;
const PLAYBOOK = PROJECT.playbook!;
const FIXER = "agent-code-fixer";
const RUNNER: TeamAgentDto = { ...SNAPSHOT.teamAgents!.agents[0]!, id: "agent-runner", name: "Test Runner", builtIn: false, permission: "run", attachments: [] };
const named = (teamAgentId: string, fixerTeamAgentId: string): PlaybookDto => ({ ...PLAYBOOK, milestones: PLAYBOOK.milestones.map((step, index) => index ? step : { ...step, teamAgentId, fixerTeamAgentId }) });
const AGENTS = [...SNAPSHOT.teamAgents!.agents, RUNNER];

describe("the workflow on the settings page", () => {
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
    window.location.hash = "";
  });

  const environment = (change: Partial<RunEnvironmentStatus["configuration"]> = {}): RunEnvironmentStatus => ({ configuration: { ...fixtureEnvironment("proj-payments"), ...change }, runtime: { program: "docker", state: "available" } });
  const github = (change: Partial<GitHubAppStatus["projects"][number]>): GitHubAppStatus => ({ state: "connected", projects: [{ projectId: "proj-payments", projectName: "Payments", installation: "installed", contentsPermission: "write", ...change }] });

  async function show(options: Readonly<{ admin?: boolean; playbook?: PlaybookDto; agents?: readonly TeamAgentDto[]; environment?: RunEnvironmentStatus; github?: GitHubAppStatus }>) {
    const admin = options.admin ?? true;
    const access = { admin, connected: true };
    const settings: ProjectSettingsPort = { setPublishResults: async () => ({ ok: true, value: null }) };
    const environments: RunEnvironmentPort = { ...fixtureRunEnvironment(admin), read: async () => ({ ok: true, value: options.environment! }), save: async (_base, next) => ({ ok: true, value: next }), warmCache: async () => ({ ok: true, value: null }) };
    const app = { status: async () => ({ ok: true, value: options.github! }) } as unknown as GitHubAppPort;
    await act(async () => root.render(createElement(ProjectSettingsView, {
      project: { ...PROJECT, playbook: options.playbook ?? PLAYBOOK }, now: NOW, teamAgents: options.agents ?? AGENTS,
      edit: admin ? { connected: true, port: settings } : null,
      ...(options.environment ? { runEnvironment: { ...access, port: environments } } : {}),
      ...(options.github ? { github: { ...access, port: app } } : {}),
    })));
  }

  const warnings = () => [...host.querySelectorAll(".step-agents-warning")].map((warning) => warning.textContent);
  const SECTION = () => [...host.querySelectorAll(".detail-section")].find((section) => section.querySelector("h3")?.textContent === "Workflow")!;

  it("only leads to the Workflow page, for an admin too", async () => {
    await show({});
    expect(SECTION().textContent).toBe("Workflow5 steps. Open the workflow");
    expect(SECTION().querySelector("a")!.getAttribute("href")).toBe(routeHref({ view: "workflow", projectId: "proj-payments" }));
    expect(SECTION().querySelector("button, select, input")).toBeNull();
  });

  it("says, to a viewer too, why the workflow's agents could not work", async () => {
    await show({ admin: false, playbook: named(RUNNER.id, FIXER), environment: environment({ enabled: false }), github: github({ contentsPermission: "readOnly" }) });
    // The agent that answers reads only there, which is no warning.
    expect(SECTION().textContent).toContain("The answering agent runs no tests or other commands at PR review, because this Project has no run environment turned on.");
    expect(warnings()).toHaveLength(1);
    expect(warnings()[0]).toContain("The agent that writes cannot run yet at: PR review.");
    expect(warnings()[0]).toContain("no run environment turned on");
    expect(warnings()[0]).toContain("Raise Contents to \"Read and write\"");
  });

  it("still warns about an environment that is on and cannot run anything", async () => {
    await show({ playbook: named(RUNNER.id, FIXER), environment: { ...environment(), runtime: { program: "docker", state: "engineNotAnswering" } }, github: github({}) });
    expect(warnings()[0]).toContain("The answering agent runs commands, so these steps would wait: PR review.");
    expect(SECTION().textContent).not.toContain("runs no tests");
  });

  it("warns about nothing when everything is ready, and about fixing turned off", async () => {
    await show({ playbook: named(RUNNER.id, FIXER), environment: environment(), github: github({}) });
    expect(warnings()).toEqual([]);
    await act(async () => root.render(null));
    await show({ playbook: named(RUNNER.id, FIXER), environment: environment({ fixerAttemptsMax: 0 }), github: github({}) });
    expect(warnings()).toEqual([expect.stringContaining("Fix attempts is 0")]);
  });
});
