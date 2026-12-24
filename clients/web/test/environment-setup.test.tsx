// @vitest-environment jsdom
import { act, createElement, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ProjectRunEnvironmentDetectResult, ProjectRunEnvironmentSetUpDto } from "@termloop/contract/current";
import { downloadLabel, downloadsLabel, missingLabel, setUpEnd, setUpSteps, toolsLabel } from "../src/renderer/model/environment-setup.js";
import { stepActionRuns } from "../src/renderer/model/action-model.js";
import { environmentUse } from "../src/renderer/model/workflow-proposal.js";
import { parseRoute, routeHref } from "../src/renderer/state/route.js";
import type { RunEnvironmentPort, RunEnvironmentStatus } from "../src/renderer/state/run-environment.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { fixtureDetection, fixtureSetUp } from "../src/renderer/transport/fixture/fixture-environment-setup.js";
import { fixtureHeldRequest, fixtureRequestFlows, fixtureRequestsPort } from "../src/renderer/transport/fixture/fixture-requests.js";
import { fixtureEnvironment, fixtureRunEnvironment, FIXTURE_RUNTIME } from "../src/renderer/transport/fixture/fixture-run-environment.js";
import { fixtureBuildProposal, fixtureWorkflow } from "../src/renderer/transport/fixture/fixture-workflow.js";
import { RequestPage } from "../src/renderer/ui/Request.js";
import { RunEnvironmentSection } from "../src/renderer/ui/RunEnvironment.js";
import { MaySetUpEnvironment } from "../src/renderer/ui/SetUpEnvironment.js";
import { WorkflowView } from "../src/renderer/ui/Workflow.js";

const NOW = Date.UTC(2026, 11, 24, 12, 0);
const SNAPSHOT = demoSnapshot(NOW);
const project = (id: string) => SNAPSHOT.projects.find((value) => value.project.id === id)!;
const PROPOSED = fixtureDetection("proj-catalog", fixtureEnvironment("proj-catalog"));
const FAILED = fixtureSetUp("proj-orders", NOW)!;

describe("the words of a setup", () => {
  it("name tools and downloads without a container's words", () => {
    const { tools, downloads } = PROPOSED.proposal!;
    expect(toolsLabel(tools)).toBe("Node 22, pnpm 10.14.0 and Rust 1.90");
    expect(toolsLabel(tools.slice(0, 1))).toBe("Node 22");
    expect(downloads.map(downloadLabel)).toEqual([
      "The base system to build on (node:22-bookworm), from Docker Hub, about 390 MB",
      "The gatekeeper that lets only named hosts through (ubuntu/squid:7.2-26.04_stable), from Docker Hub, about 80 MB",
      "pnpm 10.14.0, from registry.npmjs.org, about 4 MB", "Rust 1.90, from static.rust-lang.org, about 260 MB",
      "What the Project depends on (pnpm), from registry.npmjs.org", "What the Project depends on (Rust), from static.crates.io",
    ]);
    expect(downloadLabel({ kind: "tool", what: "x\u202ey", from: "mcr.microsoft.com", sizeMb: 1_250 })).toBe("xy, from Microsoft (mcr.microsoft.com), about 1.3 GB");
  });

  it("sum the downloads up in one sentence", () => {
    const { downloads } = PROPOSED.proposal!;
    expect(downloadsLabel(downloads)).toBe("Setting it up downloads about 734 MB of tools from their official sources, and what the Project depends on.");
    expect(downloadsLabel(downloads.filter(({ kind }) => kind === "dependencies"))).toBe("Setting it up downloads what the Project depends on.");
    expect(downloadsLabel([{ kind: "tool", what: "x", from: "y" }])).toBe("Setting it up downloads tools from their official sources.");
  });

  it("say what is missing instead of guessing", () => {
    expect(missingLabel({ reason: "versionUnsupported", tool: "node", version: "0.10", foundIn: "package.json" })).toBe("The repository asks for Node 0.10 (package.json), a version the server cannot set up.");
    expect(missingLabel({ reason: "toolUnsupported", tool: "Elixir" })).toBe("The repository asks for Elixir, which the server cannot set up.");
    expect(missingLabel({ reason: "versionUnreadable", tool: "rust", version: "??", foundIn: "Cargo.toml" })).toContain("which version of Rust the repository asks for (Cargo.toml)");
  });

  it("say where it stands and how it ended", () => {
    const running: ProjectRunEnvironmentSetUpDto = { state: "running", step: "cache", startedAtEpochMs: NOW, tools: [] };
    expect(setUpSteps(running).map((step) => step.standing)).toEqual(["done", "now", "next"]);
    expect(setUpSteps(FAILED).map((step) => step.standing)).toEqual(["done", "ended", "next"]);
    expect(setUpEnd(FAILED)).toBe("The setup did not finish. What the Project depends on could not be fetched.");
    expect(setUpEnd({ ...running, state: "interrupted" })).toContain("The server restarted");
    expect(setUpEnd({ ...running, state: "failed", failure: "somethingNew" as "timedOut" })).toBe("The setup did not finish.");
  });

  it("have a link that leads to the section", () => {
    const route = { view: "projectSettings", projectId: "p", section: "runEnvironment" } as const;
    expect(routeHref(route)).toBe("#/projects/p/settings/run-environment");
    expect(parseRoute("#/projects/p/settings/run-environment")).toEqual(route);
    expect(parseRoute("#/projects/p/settings")).toEqual({ view: "projectSettings", projectId: "p" });
  });

  it("warn only about what a proposal adds", () => {
    const { playbook } = project("proj-payments");
    const agents = SNAPSHOT.teamAgents!.agents;
    const steps = playbook!.milestones as unknown as NonNullable<NonNullable<Parameters<typeof environmentUse>[0]["workflow"]>["steps"]>;
    const workflow = (change: object) => ({ workflow: { name: "W", steps: steps.map((step, index) => index ? step : { ...step, ...change }) } }) as unknown as Parameters<typeof environmentUse>[0];
    const plain = { ...playbook!, milestones: playbook!.milestones.map((step, index) => index ? step : { ...step, fixerTeamAgentId: undefined, teamAgentId: undefined }) } as unknown as NonNullable<typeof playbook>;
    const runner = agents.find((agent) => agent.permission === "run")!;
    expect(environmentUse(workflow({}), playbook, agents, null)).toBeNull();
    expect(environmentUse(workflow({ fixerTeamAgentId: "agent-code-fixer", teamAgentId: undefined }), plain, agents, null)).toBe("write");
    expect(environmentUse(workflow({ fixerTeamAgentId: undefined, teamAgentId: runner.id }), plain, agents, null)).toBe("run");
  });
});

describe("the pages", () => {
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
  const pass = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
  /** One read may lead to the next. */
  const settle = async () => { for (let index = 0; index < 3; index += 1) await pass(250); };
  const render = async (element: ReactElement, admin = true) => {
    await act(async () => root.render(createElement(MaySetUpEnvironment, { value: admin }, element)));
    await settle();
  };
  const button = (text: string) => [...host.querySelectorAll("button")].find((value) => value.textContent === text);
  const press = async (text: string) => { await act(async () => button(text)!.click()); await settle(); };
  const setUpLink = () => [...host.querySelectorAll("a")].find((value) => value.textContent === "Set up")?.getAttribute("href");
  const details = () => host.querySelector<HTMLDetailsElement>(".environment-details")!;
  /** What is read before anything is opened. */
  const page = () => { const copy = host.cloneNode(true) as HTMLElement; copy.querySelectorAll("details").forEach((value) => value.remove()); return copy.textContent!; };

  const showSection = async (projectId: string, options: Readonly<{ admin?: boolean; port?: Partial<RunEnvironmentPort>; onSaved?: () => void }> = {}) => {
    const admin = options.admin ?? true;
    await render(createElement(RunEnvironmentSection, { key: projectId, projectId, access: { port: { ...fixtureRunEnvironment(admin, 1_000), ...options.port }, admin, connected: true }, onSaved: options.onSaved }), admin);
  };
  const answering = (value: Partial<RunEnvironmentStatus>): Partial<RunEnvironmentPort> => ({ read: async (projectId) => ({ ok: true, value: { configuration: fixtureEnvironment(projectId), runtime: FIXTURE_RUNTIME, ...value } }) });
  const finding = (value: ProjectRunEnvironmentDetectResult | null): Partial<RunEnvironmentPort> => ({ detect: async () => ({ ok: true, value }) });

  it("propose what the repository needs, and one press sets it up", async () => {
    const onSaved = vi.fn();
    await showSection("proj-catalog", { onSaved });
    expect(page()).toContain("This Project uses Node 22, pnpm 10.14.0 and Rust 1.90.");
    // The numbers say it better than the note.
    expect(page()).toContain("This Project's heaviest command needs about 3.4 GB");
    expect(page()).not.toContain("less memory than these tools usually need");
    expect(page()).not.toMatch(/\b(image|container)\b/i);
    expect(details().open).toBe(false);
    await press("Set up");
    expect(host.querySelector(".setup-steps li.now")!.textContent).toContain("Download the tools");
    expect(host.querySelectorAll(".setup-steps .spinner")).toHaveLength(1);
    expect(host.querySelector(".setup-steps li.now .spinner")).not.toBeNull();
    expect(host.textContent).toContain("Working for ");
    expect(button("Set up")).toBeUndefined();
    expect(host.querySelector<HTMLButtonElement>(".environment-details button[type=submit]")!.disabled).toBe(true);
    expect(onSaved).not.toHaveBeenCalled();
    await pass(8_000);
    expect(page()).toContain("On.");
    expect(page()).toContain("The Project itself did not build there.");
    expect(host.textContent).toContain("ELIFECYCLE");
    expect(onSaved).toHaveBeenCalledTimes(1);
    expect(host.querySelector<HTMLInputElement>(".environment-details input[type=checkbox]")!.checked).toBe(true);
  });

  it("can be cancelled and tried again", async () => {
    await showSection("proj-catalog");
    await press("Set up");
    await press("Cancel");
    expect(page()).toContain("The setup was cancelled.");
    expect(page()).toContain("Off.");
    await press("Try again");
    expect(host.querySelector(".setup-steps")).not.toBeNull();
  });

  it("look again when what was shown is no longer true", async () => {
    const detect = vi.fn(async () => ({ ok: true as const, value: PROPOSED }));
    const setUp = vi.fn(async () => ({ ok: true as const, value: { accepted: false, refusal: "proposalChanged" as const } }));
    await showSection("proj-catalog", { port: { detect, setUp } });
    await press("Set up");
    expect(setUp).toHaveBeenCalledWith("proj-catalog", PROPOSED.proposal!.hash);
    expect(detect).toHaveBeenCalledTimes(2);
    expect(host.querySelector("[role=alert]")!.textContent).toContain("Something changed since the server looked");
    await showSection("proj-storefront", { port: { detect, setUp: async () => ({ ok: true, value: { accepted: false, refusal: "notEnoughDisk" } }) } });
    await press("Set up");
    expect(host.querySelector("[role=alert]")!.textContent).toContain("too little free disk space");
    expect(detect).toHaveBeenCalledTimes(3);
  });

  it("lead to the form when there is nothing to propose, and say what a proposal leaves out", async () => {
    await showSection("proj-billing");
    expect(page()).toContain("found nothing in the repository");
    expect(details().open).toBe(true);
    expect(button("Set up")).toBeUndefined();
    await showSection("proj-infra");
    expect(page()).toContain("asks for Node 0.10 (package.json)");
    await showSection("proj-catalog", { port: finding({ ...PROPOSED, missing: [{ reason: "toolUnsupported", tool: "Elixir", foundIn: "mix.exs" }] }) });
    expect(page()).toContain("Elixir (mix.exs)");
    expect(page()).toContain("The setup leaves this out.");
    expect(button("Set up")).toBeDefined();
  });

  it("are the form alone on a server from before", async () => {
    await showSection("proj-catalog", { port: finding(null) });
    expect(details().open).toBe(true);
    expect(button("Set up")).toBeUndefined();
    expect(button("Save run environment")).toBeDefined();
  });

  it("leave an environment that is on until an admin asks", async () => {
    const detect = vi.fn(async () => ({ ok: true as const, value: PROPOSED }));
    await showSection("proj-payments", { port: { detect } });
    expect(detect).not.toHaveBeenCalled();
    expect(button("Set up")).toBeUndefined();
    await press("Set it up again from the repository");
    expect(detect).toHaveBeenCalledTimes(1);
    expect(page()).toContain("This replaces the run environment that is saved now.");
    expect(button("Set up")).toBeDefined();
  });

  it("say how a setup ended, with what it printed for an admin only", async () => {
    await showSection("proj-orders");
    expect(page()).toContain("What the Project depends on could not be fetched.");
    expect(host.textContent).toContain("ERR_PNPM_FETCH_404");
    expect(button("Try again")).toBeDefined();
    // Even where a server would send it.
    await showSection("proj-mailer", { admin: false, port: answering({ setUp: FAILED }) });
    expect(host.textContent).not.toContain("ERR_PNPM_FETCH_404");
    await showSection("proj-payments", { port: answering({ setUp: FAILED }) });
    expect(page()).toContain("What was on before stays on.");
  });

  it("show a viewer the state and no button", async () => {
    const detect = vi.fn();
    for (const [id, said] of [["proj-catalog", "Off."], ["proj-ledger", "Setting it up with Node 22"], ["proj-checkout", "did not build there"], ["proj-mobile", "The server restarted"]] as const) {
      await showSection(id, { admin: false, port: { detect } });
      expect(page()).toContain(said);
      expect(host.querySelectorAll("button, form")).toHaveLength(0);
    }
    expect(detect).not.toHaveBeenCalled();
  });

  it("propose nothing while the server cannot run containers", async () => {
    const detect = vi.fn();
    await showSection("proj-catalog", { port: { detect, ...answering({ runtime: { program: "docker", state: "engineNotAnswering" } }) } });
    expect(detect).not.toHaveBeenCalled();
    expect(page()).toContain("Docker is not running.");
    expect(host.querySelector(".environment-details")!.previousElementSibling!.textContent).not.toContain("Set up");
    expect(details()).not.toBeNull();
  });

  it("lead there from a request that cannot be built, for an admin only", async () => {
    const held = fixtureHeldRequest(NOW);
    for (const admin of [true, false]) {
      await render(createElement(RequestPage, { key: String(admin), project: project("proj-catalog"), requestId: held.id, access: { port: fixtureRequestsPort(admin, () => NOW), slack: null, admin, connected: true }, changed: 0, now: NOW }), admin);
      expect(host.textContent).toContain("This Project has no run environment turned on.");
      expect(setUpLink()).toBe(admin ? "#/projects/proj-catalog/settings/run-environment" : undefined);
    }
  });

  it("say it on the Build card and before a proposal is applied", async () => {
    const show = (projectId: string, admin: boolean, on: boolean) => {
      const flows = fixtureRequestFlows();
      const workflow = fixtureWorkflow({ admin, actor: { kind: "local" }, playbookOf: () => project(projectId).playbook, putPlaybook: () => {}, putAgents: () => {}, flows, now: () => NOW });
      const environment = fixtureRunEnvironment(admin);
      return render(createElement(WorkflowView, {
        key: `${projectId}${admin}`, project: project(projectId), agents: SNAPSHOT.teamAgents!.agents, now: NOW,
        access: { port: { ...workflow, assistant: async () => ({ ok: true as const, value: { projectId, messages: [], proposal: fixtureBuildProposal(on) } }) }, admin, connected: true },
        requests: { port: fixtureRequestsPort(admin, () => NOW, flows), slack: null, admin, connected: true }, runEnvironment: { port: environment, admin, connected: true },
      }), admin);
    };
    for (const admin of [true, false]) {
      await show("proj-storefront", admin, true);
      expect(host.querySelector(".proposal-attention")!.textContent).toContain("It cannot start until the run environment is set up.");
      expect(setUpLink()).toBe(admin ? "#/projects/proj-storefront/settings/run-environment" : undefined);
    }
    await show("proj-payments", true, true);
    expect(host.querySelector(".proposal-attention")?.textContent ?? "").not.toContain("until the run environment");
    await show("proj-catalog", true, false);
    expect([...host.querySelectorAll(".line-card")].find((card) => card.querySelector("h4")?.textContent === "Build")!.querySelector(".line-answer a[href$='run-environment']")).not.toBeNull();
  });
});

it("knows which actions wait for the run environment", () => {
  const payments = project("proj-payments");
  const run = { id: "r1", taskId: "t", milestoneId: "m", milestoneTitle: "M", answer: "no", createdAtEpochMs: NOW };
  const view = (value: object) => stepActionRuns("m", "t", { ...payments, runtime: { ...payments.runtime!, actionRuns: [{ ...run, ...value }] } } as unknown as typeof payments, null)[0]!.remedy;
  expect(view({ kind: "pullRequest", state: "waiting", waitReason: "runEnvironmentMissing" })).toBe("runEnvironment");
  expect(view({ kind: "pullRequest", state: "failed", reason: "runEnvironmentOff" })).toBe("runEnvironment");
  expect(view({ kind: "pullRequest", state: "waiting", waitReason: "engineMemory" })).toBe("docker");
  expect(view({ kind: "comment", state: "failed", reason: "permissionDenied" })).toBeNull();
});
