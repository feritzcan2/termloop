// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { TermLoopControlError, type PlaybookDto, type PlaybookMilestoneDto, type TeamAgentDto } from "@termloop/contract/current";
import type { ControlConnection } from "../src/renderer/access/access-connection.js";
import type { ConnectionIdentity } from "../src/renderer/state/decision.js";
import type { GitHubAppPort, GitHubAppStatus } from "../src/renderer/state/github-app.js";
import { ProjectionStore } from "../src/renderer/state/projection-store.js";
import { routeHref } from "../src/renderer/state/route.js";
import type { ProjectSettingsPort } from "../src/renderer/state/project-settings.js";
import type { RunEnvironmentPort, RunEnvironmentStatus } from "../src/renderer/state/run-environment.js";
import { PLAYBOOK_CHANGED, playbookUpdateParams, stepAgentChoices, stepAgentsProblem, withStepAgents, type StepAgentChoices, type StepAgentsResult } from "../src/renderer/state/step-agents.js";
import { daemonProjectSettings } from "../src/renderer/transport/daemon/project-settings.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { fixtureEnvironment } from "../src/renderer/transport/fixture/fixture-run-environment.js";
import { createFixtureTransport } from "../src/renderer/transport/fixture/fixture-transport.js";
import { App } from "../src/renderer/ui/App.js";
import { ProjectSettingsView } from "../src/renderer/ui/ProjectSettings.js";
import { ControlFailure } from "./fake-access-server.js";

const NOW = Date.UTC(2026, 11, 22, 12, 0);
const ADMIN: ConnectionIdentity = { origin: "device", scope: "full", device: { deviceId: "a".repeat(32), deviceName: "Ayşe" } };
const VIEWER: ConnectionIdentity = { origin: "device", scope: "readOnly", device: { deviceId: "b".repeat(32), deviceName: "Laptop" } };
const SNAPSHOT = demoSnapshot(NOW);
const PROJECT = SNAPSHOT.projects.find((value) => value.project.id === "proj-payments")!;
const PLAYBOOK = PROJECT.playbook!;
const FIXER = "agent-code-fixer";
const RUNNER: TeamAgentDto = { ...SNAPSHOT.teamAgents!.agents[0]!, id: "agent-runner", name: "Test Runner", builtIn: false, permission: "run", attachments: [] };
const AGENTS = [...SNAPSHOT.teamAgents!.agents, RUNNER];

/** A step with every field the contract has. */
const FULL_STEP: Required<PlaybookMilestoneDto> = {
  id: "verify", title: "Verify", gate: "automatic", routineId: "routine-verify", retryDelaySeconds: 900, completeWhen: "It works.",
  whileWaiting: { mode: "ask", instructions: "Ask the author." }, approver: null, deterministicCheck: null, agentReport: "signal",
  rewind: { toMilestoneId: "pr-review", when: "A defect was found.", maxTimes: 2 }, restartOnNewPullRequest: true,
  teamAgentId: "pr-reviewer", fixerTeamAgentId: FIXER, evaluatorModels: { codexModel: null, claudeModel: "opus" },
  activeHours: { startMinute: 540, endMinute: 1_080, timeZone: "Europe/Istanbul", weekdays: ["monday"] },
  onEnter: { delaySeconds: 30, instruction: "Say hello." }, stewardDelivery: "everyCheck",
  onYes: { kind: "done" }, onNo: { kind: "goTo", milestoneId: "pr-review" },
};
const CHECK_STEP: PlaybookMilestoneDto = { ...FULL_STEP, id: "merged", title: "Merged", routineId: "routine-merged", rewind: null, activeHours: null, evaluatorModels: null, deterministicCheck: { kind: "pullRequestMerged", baseBranch: "main" } };
const FULL: Required<PlaybookDto> = {
  projectId: "p", revision: 6, activePipelineName: "Ship", updatedAtEpochMs: NOW,
  milestones: [{ ...FULL_STEP, id: "pr-review", routineId: "routine-review", rewind: null }, CHECK_STEP, FULL_STEP],
  savedPipelines: [{ name: "Old", milestones: [FULL_STEP] }],
  activeHours: { startMinute: 0, endMinute: 60, timeZone: "UTC", weekdays: null },
  watches: [{ id: "w", title: "Build", command: "make status" }],
  maxStepEntries: 5,
};

/** A settings port over a connection that answers from `answer`. */
function port(identity: ConnectionIdentity, answer: (method: string, params: unknown) => unknown) {
  const sent: { method: string; params: unknown }[] = [];
  let reloads = 0;
  const connection = {
    scope: identity.scope,
    call: async (method: string, params: unknown) => {
      sent.push({ method, params });
      const value = answer(method, params);
      if (value instanceof ControlFailure) throw new TermLoopControlError(value.message, value.code, undefined);
      return value;
    },
  } as unknown as ControlConnection;
  return { settings: daemonProjectSettings(() => ({ connection, identity }), () => { reloads += 1; }), sent, reloads: () => reloads };
}

const got = (playbook: PlaybookDto | null, stateRevision = 40) => ({ playbook, stateRevision });

describe("saving the steps' agents", () => {
  const choices: StepAgentChoices = { ...stepAgentChoices(FULL), verify: { decides: "environment-verifier", fixes: null } };

  it("sends every other field of a full Playbook back as it was received", async () => {
    const { settings, sent, reloads } = port(ADMIN, (method) => method === "playbook.get" ? got(FULL) : got({ ...FULL, revision: 7 }));
    expect(await settings.setStepAgents("p", 6, choices)).toMatchObject({ ok: true, playbook: { revision: 7 } });
    // Written out from the received value by removing only what the server owns.
    const draft = ({ routineId: _routine, ...rest }: PlaybookMilestoneDto) => rest;
    const { fixerTeamAgentId: _fixer, ...verify } = draft(FULL_STEP);
    expect(sent.map((entry) => entry.method)).toEqual(["playbook.get", "playbook.update"]);
    expect(sent[1]!.params).toStrictEqual({
      projectId: "p", activePipelineName: "Ship", activeHours: FULL.activeHours, watches: FULL.watches, maxStepEntries: 5,
      milestones: [draft(FULL.milestones[0]!), draft(CHECK_STEP), { ...verify, teamAgentId: "environment-verifier" }],
      savedPipelines: [{ name: "Old", milestones: [draft(FULL_STEP)] }],
      expectedPlaybookRevision: 6, expectedRevision: 40,
    });
    expect(reloads()).toBe(1);
  });

  it("keeps absent fields absent, null ones null, and fields it does not know", () => {
    const { activeHours: _hours, watches: _watches, ...bare } = PLAYBOOK;
    const kept = playbookUpdateParams(withStepAgents({ ...bare, milestones: [{ ...bare.milestones[0]!, teamAgentId: null, later: 1 } as PlaybookMilestoneDto] }, {}), 1);
    expect(kept).not.toHaveProperty("activeHours");
    expect(kept).not.toHaveProperty("watches");
    expect(kept.milestones[0]).toMatchObject({ teamAgentId: null, later: 1 });
    expect(kept.milestones[0]).not.toHaveProperty("fixerTeamAgentId");
    // A check's step is never changed, whatever is chosen for it.
    expect(withStepAgents(FULL, { merged: { decides: null, fixes: null } })).toEqual(FULL);
  });

  it("saves nothing over a newer Playbook, and reloads", async () => {
    for (const current of [{ ...FULL, revision: 7 }, null]) {
      const { settings, sent, reloads } = port(ADMIN, () => got(current));
      expect(await settings.setStepAgents("p", 6, choices)).toEqual(PLAYBOOK_CHANGED);
      expect(sent.map((entry) => entry.method)).toEqual(["playbook.get"]);
      expect(reloads()).toBe(1);
    }
  });

  it("tries again when only unrelated work moved the server's revision, but not forever", async () => {
    let revision = 40;
    const once = port(ADMIN, (method, params) => method === "playbook.get" ? got(FULL, revision)
      : (params as { expectedRevision: number }).expectedRevision === 41 ? got({ ...FULL, revision: 7 }) : (revision = 41, new ControlFailure("conflict", "moved")));
    expect((await once.settings.setStepAgents("p", 6, choices)).ok).toBe(true);
    const always = port(ADMIN, (method) => method === "playbook.get" ? got(FULL) : new ControlFailure("conflict", "moved"));
    expect(await always.settings.setStepAgents("p", 6, choices)).toMatchObject({ ok: false, message: expect.stringContaining("try again") });
    expect(always.sent).toHaveLength(6);
    // The Playbook itself moved between the read and the write.
    let reads = 0;
    const raced = port(ADMIN, (method) => method === "playbook.get" ? got({ ...FULL, revision: 6 + reads++ }) : new ControlFailure("conflict", "moved"));
    expect(await raced.settings.setStepAgents("p", 6, choices)).toEqual(PLAYBOOK_CHANGED);
  });

  it("refuses a viewer before sending, and passes the server's refusal on", async () => {
    const viewer = port(VIEWER, () => got(FULL));
    expect(await viewer.settings.setStepAgents("p", 6, choices)).toEqual({ ok: false, message: "This device can only view, so it cannot change settings." });
    expect(viewer.sent).toEqual([]);
    const refused = port(ADMIN, (method) => method === "playbook.get" ? got(FULL) : new ControlFailure("invalidMessage", "teamAgentId: step \"Verify\" names an agent this server does not have"));
    expect(await refused.settings.setStepAgents("p", 6, choices)).toMatchObject({ ok: false, message: expect.stringContaining("names an agent this server does not have") });
  });
});

describe("choices the page refuses", () => {
  const problem = (decides: string | null, fixes: string | null) => stepAgentsProblem(PLAYBOOK, { "pr-review": { decides, fixes } }, AGENTS);

  it("names the step for one agent in both roles or in a role it may not have", () => {
    expect(problem(FIXER, FIXER)).toContain("PR review: the same agent cannot decide the step and fix it");
    expect(problem("pr-reviewer", RUNNER.id)).toContain("Test Runner may not write code");
    expect(problem(FIXER, null)).toContain("Code Fixer may write code, so it cannot decide");
    for (const [decides, fixes] of [[null, null], [null, FIXER], [RUNNER.id, FIXER], ["gone", "gone-too"]] as const) expect(problem(decides, fixes)).toBeNull();
  });
});

describe("the Steps and agents section", () => {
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

  async function show(options: Readonly<{ admin?: boolean; playbook?: PlaybookDto; agents?: readonly TeamAgentDto[]; save?: (revision: number, choices: StepAgentChoices) => StepAgentsResult; environment?: RunEnvironmentStatus; github?: GitHubAppStatus }>) {
    const admin = options.admin ?? true;
    const access = { admin, connected: true };
    const settings: ProjectSettingsPort = { setPublishResults: async () => ({ ok: true, value: null }), setStepAgents: async (_project, revision, choices) => options.save!(revision, choices) };
    const environments: RunEnvironmentPort = { read: async () => ({ ok: true, value: options.environment! }), save: async (_base, next) => ({ ok: true, value: next }), warmCache: async () => ({ ok: true, value: null }) };
    const app = { status: async () => ({ ok: true, value: options.github! }) } as unknown as GitHubAppPort;
    await act(async () => root.render(createElement(ProjectSettingsView, {
      project: { ...PROJECT, playbook: options.playbook ?? PLAYBOOK }, now: NOW, teamAgents: options.agents ?? AGENTS,
      edit: admin ? { connected: true, port: settings } : null,
      ...(options.environment ? { runEnvironment: { ...access, port: environments } } : {}),
      ...(options.github ? { github: { ...access, port: app } } : {}),
    })));
  }

  const steps = () => [...host.querySelectorAll<HTMLLIElement>(".step-agents > li")];
  const selects = (step: number) => [...steps()[step]!.querySelectorAll("select")] as [HTMLSelectElement, HTMLSelectElement];
  const save = () => [...host.querySelectorAll("button")].find((button) => button.textContent === "Save steps")!;
  const alert = () => host.querySelector("[role=alert]")?.textContent ?? null;
  const choose = (select: HTMLSelectElement, value: string) => act(async () => { select.value = value; select.dispatchEvent(new Event("change", { bubbles: true })); });
  const press = (button: HTMLButtonElement) => act(async () => button.click());

  it("offers an admin each role's agents, and a check's step nothing", async () => {
    await show({});
    expect(steps()).toHaveLength(5);
    const [decides, fixes] = selects(0);
    expect(decides.value).toBe("pr-reviewer");
    expect([...decides.options].map((option) => option.text)).toEqual(["Project default agent", "PR Reviewer (Read only)", "Environment Verifier (Read only)", "Release Notes Checker (Read only)", "Test Runner (Run commands)"]);
    expect([...fixes.options].map((option) => option.text)).toEqual(["No fixer", "Code Fixer (Write code)"]);
    expect(steps()[1]!.textContent).toContain("Decided by a check: Pull request merged into development");
    expect(steps()[1]!.querySelector("select")).toBeNull();
    expect(steps()[4]!.textContent).toContain("looks for the approval of release captain");
    expect(host.textContent).toContain("pushes a commit as the server's GitHub App, and that fix is judged again");
    expect(host.querySelector(`a[href="${routeHref({ view: "github" })}"]`)).not.toBeNull();
    expect(save().disabled).toBe(true);
    expect(host.textContent!.toLowerCase()).not.toContain("evaluator");
  });

  it("saves against the revision shown and then shows what was saved", async () => {
    const saved: unknown[] = [];
    await show({ save: (revision, choices) => { saved.push([revision, choices["pr-review"]]); return { ok: true, playbook: { ...withStepAgents(PLAYBOOK, choices), revision: revision + 1 } }; } });
    await choose(selects(0)[0], "");
    await choose(selects(0)[1], FIXER);
    await press(save());
    expect(saved).toEqual([[PLAYBOOK.revision, { decides: null, fixes: FIXER }]]);
    expect(host.textContent).toContain("Saved. The next check uses these agents.");
    expect(selects(0).map((select) => select.value)).toEqual(["", FIXER]);
    expect(save().disabled).toBe(true);
  });

  it("does not send one agent in both roles or a fixer that may not write", async () => {
    const named = (decides: string, fixes: string) => withStepAgents(PLAYBOOK, { "pr-review": { decides, fixes } });
    const never = () => { throw new Error("sent"); };
    await show({ playbook: named(FIXER, "pr-reviewer"), save: never });
    // What the step already names stays visible though it is not offered.
    await choose(selects(0)[1], FIXER);
    await press(save());
    expect(alert()).toContain("the same agent cannot decide the step and fix it");
    await act(async () => root.render(null));
    await show({ playbook: named("environment-verifier", RUNNER.id), save: never });
    await choose(selects(0)[0], "pr-reviewer");
    await press(save());
    expect(alert()).toContain("Test Runner may not write code");
  });

  it("reloads after a conflict and asks to choose again", async () => {
    const save_ = () => PLAYBOOK_CHANGED;
    await show({ save: save_ });
    await choose(selects(0)[1], FIXER);
    await press(save());
    expect(alert()).toContain("Nothing was saved");
    // The reload brings what someone else chose meanwhile.
    await show({ save: save_, playbook: { ...withStepAgents(PLAYBOOK, { "pr-review": { decides: RUNNER.id, fixes: null } }), revision: PLAYBOOK.revision + 1 } });
    expect(selects(0).map((select) => select.value)).toEqual([RUNNER.id, ""]);
    expect(alert()).toContain("choose again");
  });

  it("keeps unsaved choices when the Playbook changes, and shows a refusal", async () => {
    const refuse = (): StepAgentsResult => ({ ok: false, message: "Saving failed: no such agent" });
    await show({ save: refuse });
    await choose(selects(0)[1], FIXER);
    await press(save());
    expect(alert()).toBe("Saving failed: no such agent");
    expect(selects(0)[1].value).toBe(FIXER);
    await show({ save: refuse, playbook: { ...PLAYBOOK, revision: PLAYBOOK.revision + 1 } });
    expect(selects(0)[1].value).toBe(FIXER);
    await press([...host.querySelectorAll("button")].find((button) => button.textContent === "Load the current steps")!);
    expect(selects(0)[1].value).toBe("");
  });

  it("warns, without blocking, when a chosen agent could not run", async () => {
    await show({ environment: environment({ enabled: false }), github: github({ contentsPermission: "readOnly" }), save: (_revision, choices) => ({ ok: true, playbook: withStepAgents(PLAYBOOK, choices) }) });
    const warnings = () => [...host.querySelectorAll(".step-agents-warning")].map((warning) => warning.textContent);
    expect(warnings()).toEqual([]);
    await choose(selects(0)[0], RUNNER.id);
    expect(warnings()).toEqual([expect.stringContaining("The deciding agent runs commands, so these steps would wait: PR review.")]);
    await choose(selects(2)[1], FIXER);
    expect(warnings()[1]).toContain("The fixer cannot run yet at: Verified on dev.");
    expect(warnings()[1]).toContain("no run environment turned on");
    expect(warnings()[1]).toContain("Raise Contents to \"Read and write\"");
    expect(save().disabled).toBe(false);
  });

  it("warns about nothing when everything is ready, and about fixing turned off", async () => {
    const playbook = withStepAgents(PLAYBOOK, { "pr-review": { decides: RUNNER.id, fixes: FIXER } });
    await show({ playbook, environment: environment(), github: github({}) });
    expect(host.querySelector(".step-agents-warning")).toBeNull();
    await act(async () => root.render(null));
    await show({ playbook, environment: environment({ fixerAttemptsMax: 0 }), github: github({}) });
    expect(host.querySelector(".step-agents-warning")!.textContent).toContain("Fix attempts is 0");
  });

  it("shows a viewer the same steps and warnings without a control", async () => {
    await show({ admin: false, playbook: withStepAgents(PLAYBOOK, { "pr-review": { decides: "pr-reviewer", fixes: FIXER } }), environment: environment({ enabled: false }), github: github({ installation: "notInstalled" }) });
    expect(host.querySelector(".step-agents select, .step-agents button")).toBeNull();
    expect(steps()[0]!.textContent).toContain("Deciding agentPR Reviewer (Read only)FixerCode Fixer (Write code)");
    expect(steps()[4]!.textContent).toContain("Project default agentFixerNo fixer");
    expect(host.querySelector(".step-agents-warning")!.textContent).toContain("not installed on this repository");
    expect(host.textContent).toContain("Only an admin can change which agents a step uses.");
  });

  it("saves in the fixture, and the agent's page shows it without a reload", async () => {
    const store = new ProjectionStore(createFixtureTransport({ scenario: "admin", latencyMs: 0 }));
    window.location.hash = routeHref({ view: "projectSettings", projectId: "proj-payments" });
    const wait = (ms: number) => act(async () => { await new Promise((resolve) => setTimeout(resolve, ms)); });
    store.start();
    await act(async () => root.render(createElement(App, { source: store })));
    await wait(20);
    await choose(selects(0)[1], FIXER);
    // The fixture answers its reads after 200 ms.
    await wait(300);
    expect(host.querySelector(".step-agents-warning")!.textContent).toContain("Raise Contents");
    await press(save());
    expect(host.textContent).toContain("Saved. The next check uses these agents.");
    await act(async () => { window.location.hash = routeHref({ view: "teamAgent", agentId: FIXER }); window.dispatchEvent(new Event("hashchange")); });
    expect(host.querySelector(".team-list")!.textContent).toContain("Payments APIFixes PR review");
    store.stop();
    expect(createFixtureTransport({ scenario: "viewer" }).settings).toBeUndefined();
  });
});
