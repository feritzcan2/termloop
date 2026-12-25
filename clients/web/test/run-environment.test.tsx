// @vitest-environment jsdom
import { act, createElement, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TermLoopControlError, type PlaybookEvaluationDto, type ProjectAgentDockerDto, type ProjectEnvironmentAutomationDto } from "@termloop/contract/current";
import type { ControlConnection } from "../src/renderer/access/access-connection.js";
import { stepActionRuns } from "../src/renderer/model/action-model.js";
import { projectBoard } from "../src/renderer/model/board-model.js";
import { environmentState, keptWords } from "../src/renderer/model/environment-state.js";
import { environmentUse } from "../src/renderer/model/workflow-proposal.js";
import type { ConnectionIdentity } from "../src/renderer/state/decision.js";
import { ProjectionStore } from "../src/renderer/state/projection-store.js";
import { parseRoute, routeHref } from "../src/renderer/state/route.js";
import { agentRules, agentRulesDraft, agentRulesOf, type RunEnvironmentPort, type RunEnvironmentStatus } from "../src/renderer/state/run-environment.js";
import { daemonRunEnvironment, runEnvironmentAllowed } from "../src/renderer/transport/daemon/run-environment.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { fixtureHeldRequest, fixtureRequestFlows, fixtureRequestsPort } from "../src/renderer/transport/fixture/fixture-requests.js";
import { FIXTURE_RUNTIME, fixtureEnvironment, fixturePrepared, fixtureRunEnvironment } from "../src/renderer/transport/fixture/fixture-run-environment.js";
import { createFixtureTransport, type FixtureTransportOptions } from "../src/renderer/transport/fixture/fixture-transport.js";
import { fixtureBuildProposal, fixtureWorkflow } from "../src/renderer/transport/fixture/fixture-workflow.js";
import type { GitHubAppPort } from "../src/renderer/state/github-app.js";
import { AgentDockerSetting } from "../src/renderer/ui/AgentDocker.js";
import { AgentRulesSection } from "../src/renderer/ui/AgentRules.js";
import { App } from "../src/renderer/ui/App.js";
import { RequestPage } from "../src/renderer/ui/Request.js";
import { WorkflowView } from "../src/renderer/ui/Workflow.js";
import { ControlFailure } from "./fake-access-server.js";

const NOW = Date.UTC(2026, 11, 24, 12, 0);
const SNAPSHOT = demoSnapshot(NOW);
const project = (id: string) => SNAPSHOT.projects.find((value) => value.project.id === id)!;
const ADMIN: ConnectionIdentity = { origin: "device", scope: "full", device: { deviceId: "a".repeat(32), deviceName: "Dana" } };
const VIEWER: ConnectionIdentity = { origin: "device", scope: "readOnly", device: { deviceId: "b".repeat(32), deviceName: "Laptop" } };
const SAVED = fixtureEnvironment("proj-payments");
const RULES = agentRules(SAVED);
const of = (id: string) => environmentState(fixturePrepared(id, NOW))!;

describe("the words of an environment", () => {
  it("say every state in one line, over the Project only while something is missing", () => {
    const lines = ["storefront", "ledger", "mobile", "catalog", "checkout", "orders", "payments", "billing", "search", "mailer"].map((id) => { const { line, open, working } = of(`proj-${id}`); return [line, open, working]; });
    expect(lines).toEqual([
      ["TermLoop prepares this Project when it is its turn.", true, true],
      ["TermLoop is downloading the packages.", true, true],
      ["The setup agent is working out how to build it.", true, true],
      ["Not prepared yet: the server cannot read the repository", true, false],
      ["Agents can write code here, but not test it.", true, false],
      ["Agents cannot write or test code here.", true, false],
      ["Agents build and test this Project on the server.", false, false],
      ["The repository has only documents, so there is nothing to build or test.", false, false],
      ["Set up by hand. The server leaves it as it is.", false, false],
      ["Turned off. Agents only read code here.", false, false],
    ]);
    expect(environmentState({})).toBeNull();
  });

  it("follow another try while agents already have a place to write", () => {
    const { automation } = fixturePrepared("proj-checkout", NOW);
    expect(environmentState({ automation: { ...automation!, canRetry: false }, setUp: { state: "running", step: "image", startedAtEpochMs: NOW, tools: [], source: "recipe" } })).toMatchObject({ line: "TermLoop is installing the tools this Project needs.", why: null, again: null });
    const tools = [{ name: "dotnet", version: "9" }, { name: "node", version: "22" }, { name: "pnpm", version: "10" }, { name: "java", version: "21" }] as const;
    const said = (count: number) => environmentState({ automation: automation!, setUp: { state: "running", step: "image", startedAtEpochMs: NOW, tools: tools.slice(0, count) } })!;
    expect([0, 1, 3, 4].map((count) => said(count).line)).toEqual(["TermLoop is installing the tools this Project needs.", "TermLoop is installing .NET 9.", "TermLoop is installing .NET 9, Node.js 22, and pnpm 10.", "TermLoop is installing .NET 9, Node.js 22, and more."]);
    expect([0, 4].map((count) => said(count).brief)).toEqual(["Installing tools", "Installing .NET 9"]);
    // Prepared anew while agents still use the old one: said in the menu, but not over the pages.
    const anew = { automation: { ...automation!, state: "ready" as const, attempts: [], explanation: "Agents build and test this Project on the server." }, setUp: { state: "running" as const, step: "trial" as const, startedAtEpochMs: NOW, tools: [] } };
    expect(environmentState(anew)).toMatchObject({ title: "Ready, preparing anew", working: true, open: false, brief: "Checking the build", since: NOW, needs: null });
    expect(environmentState(anew)!.sentence).toContain("Agents build and test here meanwhile.");
    expect(environmentState({ ...anew, setUp: { ...anew.setUp, state: "succeeded" } })).toMatchObject({ title: "Ready", working: false, brief: null });
    expect(environmentState({ automation: automation!, setUp: { state: "failed", step: "image", startedAtEpochMs: NOW, tools: [] } })!.line).toContain("not test it");
  });

  it("say what is kept for later runs, and what the server does for them", () => {
    const { automation, cache } = fixturePrepared("proj-payments", NOW);
    expect(keptWords(cache, NOW)).toBe("Kept for later runs: packages (1.2 GB, 1d 2h ago) and a build of main (1.4 GB, 3h ago).");
    expect(keptWords({ branches: ["main"] }, NOW)).toBeNull();
    const at = NOW - 60_000;
    const building = environmentState({ automation: automation!, cache: { ...cache!, buildingSinceEpochMs: at } })!;
    // Agents build and test meanwhile: nothing of it is said over the pages.
    expect(building).toMatchObject({ title: "Ready", brief: "Building for later runs", since: at, working: false, open: false });
    expect(environmentState({ automation: automation!, cache: { ...cache!, warmingSinceEpochMs: at } })!.brief).toBe("Downloading packages");
    expect(environmentState({ automation: automation!, cache: cache! })!.brief).toBeNull();
  });

  it("name what was tried, but not an agent that was never there", () => {
    expect(of("proj-orders").attempts.map(({ words }) => words)).toEqual(["The usual way: the packages could not be downloaded", "Basic tools only"]);
    const unknown: ProjectEnvironmentAutomationDto = { state: "general", explanation: "x", attempts: [{ source: "recipe", failure: "notRecognised", detail: "node 0.10 (package.json)" }, { source: "agent", failure: "agentUnavailable" }], canRetry: true };
    expect(environmentState({ automation: unknown })!).toMatchObject({ title: "Agents cannot test here", sentence: "The server does not know node 0.10 (package.json). Agents can still change code.", attempts: [] });
    // What failed on the way to the one that is on is over; what failed after it is not.
    expect(environmentState({ automation: { ...unknown, state: "ready", level: "recipe", attempts: [{ source: "recipe", failure: "buildFailed", output: "no" }] } })!.attempts).toHaveLength(1);
    const made: ProjectEnvironmentAutomationDto = { state: "ready", level: "agent", explanation: "x", attempts: [{ source: "recipe", failure: "buildFailed" }], canRetry: true };
    expect(environmentState({ automation: made })!.attempts).toEqual([]);
  });

  it("outlast what a newer server says, and strip what could mislead", () => {
    const next = { state: "resting", explanation: "Rests\u202e now", attempts: [], canRetry: true } as unknown as ProjectEnvironmentAutomationDto;
    expect(environmentState({ automation: next })).toMatchObject({ line: "Rests now", open: false });
    expect(environmentState({ automation: { ...next, state: "waiting", waitingFor: "moon" as "disk" } })!.line).toBe("Not prepared yet: the server cannot begin");
    expect(environmentState({ automation: { ...next, state: "waiting", waitingFor: "disk" } })!.docker).toBe(true);
  });

  it("have a link that leads to the section", () => {
    const route = { view: "projectSettings", projectId: "p", section: "runEnvironment" } as const;
    expect(routeHref(route)).toBe("#/projects/p/settings/run-environment");
    expect(parseRoute("#/projects/p/settings/run-environment")).toEqual(route);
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
  const open = async (hash: string, scenario: "admin" | "viewer" = "admin", port: Partial<RunEnvironmentPort> = {}, docker?: FixtureTransportOptions["docker"]) => {
    window.location.hash = hash;
    if (!store) {
      const transport = createFixtureTransport({ scenario, advanceAfterMs: null, ...(docker ? { docker } : {}) });
      store = new ProjectionStore({ ...transport, runEnvironment: { ...transport.runEnvironment!, ...port } });
      store.start();
      await act(async () => root.render(createElement(App, { key: scenario, source: store! })));
    } else await act(async () => { window.dispatchEvent(new HashChangeEvent("hashchange")); });
    await settle();
  };
  const line = () => host.querySelector<HTMLElement>(".environment-line");
  const section = () => host.querySelector<HTMLElement>("#run-environment")!;
  const button = (within: HTMLElement, text: string) => [...within.querySelectorAll("button")].find((value) => value.textContent === text);
  const press = async (within: HTMLElement, text: string) => { await act(async () => button(within, text)!.click()); await settle(); };

  it("say over a Project what is missing, and nothing once it is ready", async () => {
    await open("#/projects/proj-ledger");
    expect(line()).toBeNull();
    expect(host.querySelector(".menu-status")!.textContent).toMatch(/Downloading packages\dm$/);
    await open("#/projects/proj-checkout/workflow");
    expect(line()!.querySelector("[role=status]")!.textContent).toBe("Agents can write code here, but not test it. Why?");
    for (const id of ["payments", "billing", "search", "mailer"]) { await open(`#/projects/proj-${id}`); expect(line(), id).toBeNull(); }
    // Its own section says it there.
    await open("#/projects/proj-checkout/settings");
    expect(line()).toBeNull();
  });

  it("turn a Docker for agents on and off, and ask an admin where the server may not decide", async () => {
    const row = () => [...section().querySelectorAll<HTMLElement>(".setting")].find((value) => value.textContent!.includes("Docker for agents"))!;
    const change = () => row().querySelector<HTMLButtonElement>("[role=switch]");
    await open("#/projects/proj-payments/settings");
    expect(row().textContent).toContain("because the setup worked with it");
    expect(change()!.getAttribute("aria-checked")).toBe("true");
    await act(async () => change()!.click());
    await settle();
    expect(change()!.getAttribute("aria-checked")).toBe("false");
    expect(row().textContent).toContain("it stays off");

    await open("#/projects/proj-checkout/settings");
    expect(row().textContent).toContain("Tests here may need Docker.");
    expect(change()).toBeNull();
    await press(row(), "Allow");
    expect(change()!.getAttribute("aria-checked")).toBe("true");
    expect(row().textContent).not.toContain("Tests here may need Docker.");
  });

  it("say that a Docker for agents is tried while the setup that decides runs", () => {
    const need = { kind: "testcontainers" as const, file: "Directory.Packages.props" };
    const shown = (docker: Partial<ProjectAgentDockerDto>, preparing: boolean) =>
      renderToStaticMarkup(createElement(AgentDockerSetting, { docker: { on: false, explanation: "x", need, ...docker }, preparing, projectId: "p", access: { port: null, admin: false, connected: true }, onChanged: async () => undefined })).match(/>(On|Off|Trying…)</)?.[1];
    expect(shown({}, true)).toBe("Trying…");
    expect(shown({}, false)).toBe("Off");
    expect(shown({ decidedBy: "person" }, true)).toBe("Off");
    expect(shown({ on: true, decidedBy: "server" }, true)).toBe("On");
    expect(shown({ asks: true }, true)).toBe("Off");
  });

  it("show a viewer whether agents have a Docker, without a way to change it", async () => {
    await open("#/projects/proj-checkout/settings", "viewer");
    const row = [...section().querySelectorAll<HTMLElement>(".setting")].find((value) => value.textContent!.includes("Docker for agents"))!;
    expect(row.textContent).toMatch(/Off$/);
    expect(row.querySelector("button")).toBeNull();
    const call = vi.fn();
    const viewer = daemonRunEnvironment(() => ({ connection: { scope: "readOnly", call } as unknown as ControlConnection, identity: VIEWER }));
    expect(await viewer.setAgentDocker("p", true)).toMatchObject({ ok: false });
    expect(call).not.toHaveBeenCalled();
  });

  it("unfold the reason, and begin anew", async () => {
    await open("#/projects/proj-orders");
    const why = button(line()!, "Why?")!;
    const told = host.querySelector<HTMLElement>(`[id="${why.getAttribute("aria-controls")}"]`)!;
    expect([why.getAttribute("aria-expanded"), told.hidden]).toEqual(["false", true]);
    await press(line()!, "Why?");
    expect([why.getAttribute("aria-expanded"), told.hidden]).toEqual(["true", false]);
    expect(told.textContent).toContain("The tools could not be installed.");
    expect(told.querySelectorAll("li details")).toHaveLength(2);
    expect(told.textContent).toContain("ERR_PNPM_FETCH_404");
    await press(line()!, "Try again");
    expect(line()).toBeNull();
    await pass(20_000);
    expect(line()).toBeNull();
  });

  it("give a viewer the reason, without output or button", async () => {
    await open("#/projects/proj-orders", "viewer");
    await press(line()!, "Why?");
    expect(line()!.textContent).toContain("The usual way: the packages could not be downloaded");
    expect(line()!.textContent).not.toContain("ERR_PNPM");
    expect(line()!.querySelectorAll("button")).toHaveLength(1);
    await open("#/projects/proj-orders/settings/run-environment");
    expect(document.activeElement).toBe(section());
    expect(host.querySelectorAll(".project-settings :is(.button.primary, input, select, textarea)")).toHaveLength(0);
    await act(async () => host.querySelector<HTMLElement>("[aria-label='Show the protected paths']")!.click());
    expect(host.querySelector(".project-settings pre")!.textContent).toContain("**/CLAUDE.md");
  });

  it("say Docker is down only once to an admin", async () => {
    const waiting: RunEnvironmentStatus = { configuration: fixtureEnvironment("proj-orders"), runtime: FIXTURE_RUNTIME, automation: { state: "waiting", waitingFor: "docker", explanation: "x", attempts: [], canRetry: true } };
    const show = async (scenario: "admin" | "viewer") => {
      store?.stop();
      store = null;
      await open("#/projects/proj-orders", scenario, { read: async () => ({ ok: true, value: waiting }) }, "stopped");
    };
    await show("admin");
    expect(host.querySelector(".trouble-banner")!.textContent).toContain("Docker");
    expect(line()).toBeNull();
    await show("viewer");
    expect(line()!.textContent).toBe("Not prepared yet: Docker does not answer");
  });

  it("say every state in the settings, with no form for the environment", async () => {
    for (const [id, said, again] of [
      ["payments", "Agents build and test this Project on the server.", "Prepare again"], ["notify", "Needs a new password", "Replace password"],
      ["billing", "only documents", undefined], ["search", "Set up by hand", "Let TermLoop prepare it"], ["mailer", "Turned off", "Let TermLoop prepare it"], ["catalog", "Not prepared yet", "Try again"],
      ["infra", "until the server can read packages from pkgs.acme.example.", "Add password"], ["checkout", "The setup agent found no way.", "Try again"], ["ledger", "TermLoop is downloading the packages, step 2 of 3. Started", undefined],
    ] as const) {
      await open(`#/projects/proj-${id}/settings`);
      expect(section().textContent, id).toContain(said);
      expect(section().querySelector("button:not([role=switch])")?.textContent, id).toBe(again);
      expect(host.textContent).not.toMatch(/Container image|Setup commands|Memory \(MB\)|run environment/i);
    }
    await open("#/projects/proj-payments/settings");
    await press(section(), "Prepare again");
    expect(section().textContent).toContain("TermLoop is installing Node.js 22 and pnpm 10, step 1 of 3.");
  });

  it("lead to the setup agent's run while it works, and at its attempt after that", async () => {
    const links = () => [...section().querySelectorAll("a")].map((link) => [link.textContent, link.getAttribute("href")]);
    await open("#/projects/proj-mobile/settings", "viewer");
    expect(links()).toEqual([["Watch the agent", "#/runs/proj-mobile/setup/setup-mobile"]]);
    await open("#/projects/proj-checkout/settings", "viewer");
    expect(links()).toEqual([["See what it did", "#/runs/proj-checkout/setup/setup-checkout"]]);
    await open("#/projects/proj-payments/settings", "viewer");
    expect(links()).toEqual([["See what the setup agent did", "#/runs/proj-payments/setup/setup-payments"]]);
    await open("#/projects/proj-ledger/settings", "viewer");
    expect(links()).toEqual([]);
  });

  it("say when the server does not begin anew", async () => {
    const retry = vi.fn<RunEnvironmentPort["retry"]>(async () => ({ ok: true, value: { accepted: false, refusal: "alreadyRunning" } }));
    await open("#/projects/proj-checkout/settings", "admin", { retry });
    await press(section(), "Try again");
    expect(retry).toHaveBeenCalledWith("proj-checkout", false);
    expect(section().querySelector("[role=alert]")!.textContent).toBe("The server is preparing it already.");
    retry.mockResolvedValue({ ok: true, value: { accepted: true } });
    await press(section(), "Try again");
    expect(section().textContent).toContain("The server begins anew.");
  });

  it("keep the protected paths and fix attempts, with Save only for a change", async () => {
    await open("#/projects/proj-payments/settings");
    const page = () => host.querySelector<HTMLElement>(".project-settings")!;
    const attempts = () => page().querySelector("select")!;
    const set = (field: HTMLSelectElement | HTMLTextAreaElement, value: string) => act(async () => {
      Object.getOwnPropertyDescriptor(Object.getPrototypeOf(field), "value")!.set!.call(field, value);
      field.dispatchEvent(new Event(field.matches("select") ? "change" : "input", { bubbles: true }));
    });
    expect(button(page(), "Save")).toBeUndefined();
    expect([...attempts().options].map(({ text }) => text)).toEqual(["Off", "1", "2", "3", "4", "5"]);
    await set(attempts(), "0");
    await press(page(), "Cancel");
    expect([attempts().value, button(page(), "Save")]).toEqual(["2", undefined]);
    await press(page(), "Change");
    expect(page().querySelector("textarea")!.value).toBe(".github/**\n**/CLAUDE.md");
    await set(page().querySelector("textarea")!, ".github/**");
    await set(attempts(), "0");
    await press(page(), "Save");
    expect(page().textContent).toContain("Saved.");
    expect(page().textContent).toContain("1 pattern no agent may change.");
    expect(page().textContent).toContain("Agents fix nothing");
    expect([button(page(), "Save"), page().querySelector("textarea")]).toEqual([undefined, null]);
    // Saving would undo what is under way.
    await open("#/projects/proj-ledger/settings");
    await set(attempts(), "1");
    expect(button(page(), "Save")!.disabled).toBe(true);
    expect(page().textContent).toContain("You can save once the Project is prepared.");
  });

  it("warn where a fix could not be pushed", async () => {
    const waits = async (contentsPermission: "write" | "readOnly") => {
      const playbook = { ...project("proj-payments").playbook!, milestones: project("proj-payments").playbook!.milestones.map((step, index) => index ? step : { ...step, fixerTeamAgentId: "agent-code-fixer" }) };
      const port = { status: async () => ({ ok: true, value: { state: "connected", projects: [{ projectId: "proj-payments", projectName: "Payments", installation: "installed", contentsPermission }] } }) } as unknown as GitHubAppPort;
      await render(createElement(AgentRulesSection, { key: contentsPermission, configuration: SAVED, port: null, ready: true, playbook, github: { admin: true, connected: true, port }, onSaved: async () => {} }));
      return host.textContent;
    };
    expect(await waits("readOnly")).toContain("Raise Contents to \"Read and write\"");
    expect(await waits("write")).not.toContain("Raise Contents");
  });

  const why = () => [...host.querySelectorAll("main a, .proposal a, a")].find((value) => value.textContent === "Why?")?.getAttribute("href");
  const render = async (element: ReactElement) => { await act(async () => root.render(element)); await settle(); };

  it("lead there from a request that cannot be built", async () => {
    const held = fixtureHeldRequest(NOW);
    for (const admin of [true, false]) {
      await render(createElement(RequestPage, { key: String(admin), project: project("proj-catalog"), requestId: held.id, access: { port: fixtureRequestsPort(admin, () => NOW), slack: null, admin, connected: true }, changed: 0, now: NOW }));
      expect(host.textContent).toContain("Agents cannot write or test code in this Project yet.");
      expect(why()).toBe("#/projects/proj-catalog/settings/run-environment");
    }
  });

  it("say it on the Build card and before a proposal is applied", async () => {
    const show = (projectId: string, on: boolean) => {
      const flows = fixtureRequestFlows();
      const workflow = fixtureWorkflow({ admin: true, actor: { kind: "local" }, playbookOf: () => project(projectId).playbook, putPlaybook: () => {}, putAgents: () => {}, flows, now: () => NOW });
      return render(createElement(WorkflowView, {
        key: projectId, project: project(projectId), agents: SNAPSHOT.teamAgents!.agents, now: NOW,
        access: { port: { ...workflow, assistant: async () => ({ ok: true as const, value: { projectId, messages: [], proposal: fixtureBuildProposal(on) } }) }, admin: true, connected: true },
        requests: { port: fixtureRequestsPort(true, () => NOW, flows), slack: null, admin: true, connected: true }, runEnvironment: { port: fixtureRunEnvironment(true), admin: true, connected: true },
      }));
    };
    await show("proj-storefront", true);
    expect(host.querySelector(".proposal-attention")!.textContent).toContain("It cannot start until agents can write code in this Project. Why?");
    expect(why()).toBe("#/projects/proj-storefront/settings/run-environment");
    await show("proj-payments", true);
    expect(host.querySelector(".proposal-attention")?.textContent ?? "").not.toContain("It cannot start until");
    await show("proj-catalog", false);
    expect([...host.querySelectorAll(".line-card")].find((card) => card.querySelector("h4")?.textContent === "Build")!.querySelector(".line-answer a[href$='run-environment']")).not.toBeNull();
  });
});

describe("an agent's rules", () => {
  it("round-trip, and carry only what the server knows", () => {
    expect(agentRulesOf(agentRulesDraft(RULES))).toEqual({ ok: true, value: RULES });
    expect(agentRulesOf({ protectedPaths: " deploy/** \n\n", fixerAttemptsMax: null })).toEqual({ ok: true, value: { protectedPaths: ["deploy/**"] } });
  });

  it("are refused outside the server's bounds", () => {
    for (const broken of [{ fixerAttemptsMax: "6" }, { fixerAttemptsMax: "" }, { fixerAttemptsMax: "1.5" }, { protectedPaths: "a\n".repeat(101) }, { protectedPaths: "ş".repeat(101) }]) expect(agentRulesOf({ ...agentRulesDraft(RULES), ...broken }).ok, JSON.stringify(broken).slice(0, 60)).toBe(false);
  });
});

describe("the port", () => {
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
    return { environment: daemonRunEnvironment(() => ({ connection, identity })), sent };
  }
  const READY: RunEnvironmentStatus = { configuration: SAVED, runtime: FIXTURE_RUNTIME, ...fixturePrepared("proj-ledger", NOW), cache: { branches: [] } };
  const got = { stateRevision: 7, ...READY };

  it("saves only the rules, so that the server still looks after its environment", async () => {
    const next = { ...RULES, fixerAttemptsMax: 0 };
    const { environment, sent } = port(ADMIN, (method) => method === "project.runEnvironmentGet" ? got : { stateRevision: 8, configuration: { ...SAVED, ...next } });
    expect(await environment.saveRules(SAVED.projectId, RULES, next)).toMatchObject({ ok: true, value: next });
    // Any setting that may be left out is, and the server keeps its own.
    const { workspaceStorage: _storage, diskMb: _disk, ...required } = SAVED;
    expect(sent[1]).toEqual({ method: "project.runEnvironmentSet", params: { expectedRevision: 7, configuration: { ...required, ...next } } });
  });

  it("never overwrites rules someone else saved, and minds nothing else", async () => {
    const changed = (configuration: object) => port(ADMIN, () => ({ ...got, configuration: { ...SAVED, ...configuration } }));
    const theirs = changed({ fixerAttemptsMax: 5 });
    expect(await theirs.environment.saveRules("p", RULES, RULES)).toMatchObject({ ok: false, message: expect.stringContaining("Nothing was saved") });
    expect(theirs.sent).toHaveLength(1);
    expect((await changed({ image: "termloop-env/node:other" }).environment.saveRules("p", RULES, RULES)).ok).toBe(true);
  });

  it("lets a viewer read and sends none of its writes", async () => {
    const { environment, sent } = port(VIEWER, () => got);
    expect(await environment.read("p")).toEqual({ ok: true, value: READY });
    sent.length = 0;
    for (const result of [environment.saveRules("p", RULES, RULES), environment.retry("p", false)]) expect((await result).ok).toBe(false);
    expect(sent).toEqual([]);
    for (const method of ["project.runEnvironmentSet", "project.runEnvironmentRetry"]) {
      expect(runEnvironmentAllowed(method, "full", ADMIN)).toBe(true);
      expect(runEnvironmentAllowed(method, "readOnly", ADMIN)).toBe(false);
      expect(runEnvironmentAllowed(method, "full", null)).toBe(false);
    }
    expect(runEnvironmentAllowed("project.delete", "full", ADMIN)).toBe(false);
  });

  it("offers to take over what a person set up or turned off, until an admin did", () => {
    const shown = (more: Partial<ProjectEnvironmentAutomationDto>) => environmentState({ automation: { state: "manual", explanation: "The server prepares its own.", attempts: [], canRetry: false, ...more } });
    expect(shown({ canTakeOver: true })).toMatchObject({ again: "Let TermLoop prepare it", takeOver: true, line: "Set up by hand. The server leaves it as it is." });
    expect(shown({ state: "off", canTakeOver: true })).toMatchObject({ again: "Let TermLoop prepare it", takeOver: true });
    expect(shown({ canRetry: true })).toMatchObject({ again: "Try again", takeOver: false, line: "The server prepares its own." });
  });

  it("begins anew, and says when the server is older or refuses", async () => {
    const { environment, sent } = port(ADMIN, () => ({ accepted: true }));
    expect(await environment.retry("p", false)).toEqual({ ok: true, value: { accepted: true } });
    expect(sent).toEqual([{ method: "project.runEnvironmentRetry", params: { projectId: "p" } }]);
    await environment.retry("p", true);
    expect(sent.at(-1)).toEqual({ method: "project.runEnvironmentRetry", params: { projectId: "p", takeOver: true } });
    expect(await port(ADMIN, () => new ControlFailure("methodNotFound", "no")).environment.retry("p", false)).toMatchObject({ message: expect.stringContaining("older version") });
    expect(await port(ADMIN, () => new ControlFailure("capabilityDenied", "no")).environment.retry("p", false)).toMatchObject({ message: "The server does not allow this device to do that." });
  });
});

describe("what waits for it", () => {
  it("shows a readable reason on the board", () => {
    const payments = project("proj-payments");
    const evaluations = payments.runtime!.evaluations;
    const at = evaluations.findIndex((value) => value.taskId === "task-webhook");
    const text = (reason: string) => JSON.stringify(projectBoard({ ...payments, runtime: { ...payments.runtime!, evaluations: [{ ...(evaluations[at] ?? evaluations[0]!), reason } as PlaybookEvaluationDto] } }));
    for (const [reason, said] of [
      ["runEnvironmentMissing", "this Project is not ready for that"], ["containerRuntimeUnavailable", "cannot run containers now"], ["runImageMissing", "tools are not on the server"], ["runContainerFailed", "could not be started"],
      ["runDiskLimit", "more disk than a job may use"], ["runCacheMissing", "packages are gone"], ["runNetworkUnavailable", "Docker 28 or newer"], ["runProxyImageMissing", "proxy image its allowed hosts need"], ["runProxyFailed", "proxy for its allowed hosts could not be started"],
    ] as const) expect(text(reason)).toContain(said);
  });

  it("knows where each action's wait is explained", () => {
    const payments = project("proj-payments");
    const run = { id: "r1", taskId: "t", milestoneId: "m", milestoneTitle: "M", answer: "no", createdAtEpochMs: NOW };
    const view = (value: object) => stepActionRuns("m", "t", { ...payments, runtime: { ...payments.runtime!, actionRuns: [{ ...run, ...value }] } } as unknown as typeof payments, null)[0]!.remedy;
    expect(view({ kind: "pullRequest", state: "waiting", waitReason: "runEnvironmentMissing" })).toBe("runEnvironment");
    expect(view({ kind: "pullRequest", state: "failed", reason: "runEnvironmentOff" })).toBe("runEnvironment");
    expect(view({ kind: "pullRequest", state: "waiting", waitReason: "engineMemory" })).toBe("docker");
    expect(view({ kind: "comment", state: "failed", reason: "permissionDenied" })).toBeNull();
  });
});
