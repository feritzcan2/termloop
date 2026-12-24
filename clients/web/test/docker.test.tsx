// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ContainerCapacityDto, ContainerCapacityReasonDto, ContainerEngineChangeDto, ContainerEngineResizeDto, ContainerRunDto, ContainerSizingDto } from "@termloop/contract/current";
import type { ControlConnection } from "../src/renderer/access/access-connection.js";
import { dockerFinding, dockerProposal, dockerQuestions, dockerRuns, dockerWarning, memoryUse, setUpSizing, sizingBasis } from "../src/renderer/model/docker-model.js";
import { otherContainersLine, resizeEnd, resizeProblem, resizeSteps, resizeTarget } from "../src/renderer/model/docker-resize.js";
import { dockerWait, waitRemedy } from "../src/renderer/model/wait-remedy.js";
import { formatMemory } from "../src/renderer/model/health-model.js";
import { ProjectionStore } from "../src/renderer/state/projection-store.js";
import type { DockerPort } from "../src/renderer/state/docker.js";
import { daemonDocker, DOCKER_ADMIN_METHODS } from "../src/renderer/transport/daemon/docker.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { fixtureCapacity, fixtureDocker, fixtureEngine, fixtureSizing, type FixtureDocker } from "../src/renderer/transport/fixture/fixture-docker.js";
import { createFixtureTransport } from "../src/renderer/transport/fixture/fixture-transport.js";
import type { TeamsTransport } from "../src/renderer/transport/teams-transport.js";
import { App } from "../src/renderer/ui/App.js";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = Date.UTC(2026, 11, 23, 12, 0);
const MINUTE = 60_000;
const GB = 1_024;
const SNAPSHOT = demoSnapshot(NOW);
const without = (sizing: ContainerSizingDto, ...keys: (keyof ContainerSizingDto)[]) => Object.fromEntries(Object.entries(sizing).filter(([key]) => !keys.includes(key as never))) as unknown as ContainerSizingDto;

describe("what is wrong, with the numbers", () => {
  const said = (reason: Partial<ContainerCapacityReasonDto>) => dockerFinding({ state: "tooSmall", sizing: fixtureSizing(), reasons: [{ code: "killedForMemory", projectIds: ["proj-payments"], ...reason }] }, SNAPSHOT, NOW).headline;

  it("says each reason in one sentence", () => {
    expect(said({ count: 2, lastAtEpochMs: NOW - 120 * MINUTE }).text).toBe("Docker ran out of memory in 2 runs of Payments API, last 2h ago.");
    expect(said({ code: "waitedForMemory", count: 5, waitedMs: 41 * MINUTE, waitingNow: 1 }).text).toBe("Commands in 5 runs of Payments API waited for memory, 41m in all. A command waits for memory now.");
    expect(said({ code: "waitedForMemory", waitingNow: 2 }).text).toBe("Commands of 2 runs wait for memory now.");
    expect(said({ code: "runDoesNotFit", neededMb: 9.2 * GB }).text).toBe("The heaviest command of Payments API needs about 9.2 GB, and Docker has 7.8 GB.");
    expect(said({ code: "runDoesNotFit", neededMb: 7.5 * GB }).text).toBe("The heaviest command of Payments API needs about 7.5 GB. Docker has 7.8 GB, and keeps 512 MB of it for itself.");
    expect(said({ code: "limitTooLow", count: 3, killedCount: 2, limitMb: 2 * GB, neededMb: 3 * GB })).toEqual({ text: "The memory per job is too low: 2 runs of Payments API were stopped at their limit of 2 GB. It should be about 3 GB.", byLimits: true });
    expect(said({ code: "diskLow", projectIds: [], freeDiskMb: 3 * GB }).text).toContain("Docker has 3 GB of disk space left.");
    // A Project this client does not know, and a word of a later server.
    expect(said({ projectIds: ["gone"], count: 1 }).text).toBe("Docker ran out of memory in 1 run of A removed Project.");
    expect(said({ code: "later" as never }).text).toBe("later of Payments API.");
  });

  it("does not ask for a larger Docker when only the limit of a job is too low", () => {
    const capacity = fixtureCapacity("limit", NOW);
    expect(capacity.sizing!.recommendedMb).toBeDefined();
    expect(dockerFinding(capacity, SNAPSHOT, NOW)).toMatchObject({ others: [], advice: null, steps: [] });
    expect(dockerWarning(capacity)).toBe("Memory limit too low");
    expect(dockerQuestions(capacity)).not.toContain("How do I give Docker more memory?");
    expect(dockerWarning({ state: "tight", reasons: [{ code: "diskLow", projectIds: [] }] })).toBe("Docker's disk is nearly full");
  });

  it("says when nothing is wrong, and when nobody knows", () => {
    const headline = (kind: FixtureDocker) => dockerFinding(fixtureCapacity(kind, NOW), SNAPSHOT, NOW).headline.text;
    expect(headline("ok")).toBe("Docker has 16 GB. Four heavy commands fit at once.");
    expect(headline("new")).toBe("Docker did not say how much memory it has.");
    expect(headline("unused")).toBe("No Project uses Docker yet.");
  });

  it("says what to set it to, for this engine, and only what its maker documents", () => {
    const finding = (kind: FixtureDocker) => dockerFinding(fixtureCapacity(kind, NOW), SNAPSHOT, NOW);
    expect(finding("tooSmall").advice).toBe("Set its memory from 7.8 GB to 16 GB. Then four heavy commands fit at once.");
    expect(finding("tooSmall").steps.at(-1)!.text).toBe("Set the memory limit to 16 GB and apply it.");
    expect(finding("colima").steps.at(-1)!.tools).toEqual([{ tool: "Colima", command: "colima stop && colima start --memory 16" }, { tool: "OrbStack", words: "Settings, Memory limit" }]);
    expect(finding("smallComputer").advice).toBe("Set its memory from 4 GB to 9 GB. That is the most this computer with 16 GB can spare: one heavy command fits at a time.");
    expect(finding("linux")).toMatchObject({ steps: [], advice: "This computer with 8 GB cannot give it more: one heavy command fits at a time. More need a larger computer." });
    expect(finding("ok")).toMatchObject({ steps: [], advice: null });
  });
});

it("says on the setup what Docker has and what this Project needs", () => {
  expect(setUpSizing(fixtureSizing())).toBe("Docker has 7.8 GB. This Project's heaviest command needs about 3.4 GB; for four at once give it 16 GB.");
  expect(setUpSizing(fixtureSizing({ recommendedMb: 9 * GB, runsThatFit: 2, largerComputerNeeded: true }))).toBe("Docker has 7.8 GB. This Project's heaviest command needs about 3.4 GB. Give it 9 GB, the most this computer can spare: two heavy commands fit at once.");
  expect(setUpSizing(without(fixtureSizing({ engineMemoryMb: 16 * GB }), "recommendedMb"))).toBe("Docker has 16 GB. This Project's heaviest command needs about 3.4 GB, so four heavy commands fit at once.");
  expect(setUpSizing(without(fixtureSizing({ runsThatFit: 0, largerComputerNeeded: true }), "recommendedMb"))).toBe("Docker has 7.8 GB. This Project's heaviest command needs about 3.4 GB, which does not fit, and this computer cannot give Docker more.");
  expect(setUpSizing(without(fixtureSizing(), "recommendedMb", "engineMemoryMb", "runsThatFit"))).toBe("This Project's heaviest command needs about 3.4 GB.");
});

describe("the numbers below it", () => {
  it("counts memory in units of 1024", () => {
    expect([0, 640, GB, 7_936, 16 * GB].map(formatMemory)).toEqual(["0 GB", "640 MB", "1 GB", "7.8 GB", "16 GB"]);
  });

  it("says where the need of a Project comes from", () => {
    expect(sizingBasis(fixtureSizing())).toBe("Estimated from Rust, TypeScript, 41 crates, 12 packages and 38 MB of source");
    expect(sizingBasis(fixtureSizing({ basis: "measured", reasons: [{ code: "measuredPeak", mb: 2 * GB, count: 1 }] }))).toBe("Measured: up to 2 GB in 1 run");
    expect(sizingBasis(fixtureSizing({ basis: "runLimit", reasons: [] }))).toBe("Not measured yet: its whole limit");
  });

  it("draws nothing where nothing ran", () => {
    const engine = fixtureEngine("tooSmall", "day", NOW);
    const at = (minutes: number, memoryUsedMb: number) => ({ atEpochMs: NOW - minutes * MINUTE, memoryUsedMb, runCount: memoryUsedMb ? 1 : 0 });
    const use = memoryUse({ ...engine, points: [at(600, 2 * GB), at(595, 0), at(60, 4 * GB), at(0, 0)] }, "day");
    expect(use).toMatchObject({ value: "Nothing runs now", words: "Highest 4 GB of 7.8 GB, 1h ago", limit: "7.8 GB" });
    expect(use.chart!.limit).not.toBeNull();
    expect(memoryUse({ ...engine, points: [] }, "week")).toMatchObject({ words: "Nothing ran in the last 7 days", chart: null });
  });

  it("says of a run what is known and nothing else", () => {
    const run = (change: Partial<ContainerRunDto>) => dockerRuns({ ...fixtureEngine("ok", "day", NOW), runs: [{ id: "x", kind: "run", projectId: "proj-payments", startedAtEpochMs: NOW - 10 * MINUTE, commandCount: 0, ...change }] }, SNAPSHOT)[0]!;
    expect(run({})).toMatchObject({ title: "A run", href: null, about: "Payments API", memory: "", killed: false, result: "Running" });
    expect(run({ title: "<b>x</b>\u202e", run: { kind: "check", id: "run-01" }, finishedAtEpochMs: NOW - 5 * MINUTE, outcome: "passed", memoryPeakMb: GB, memoryLimitMb: 2 * GB, waitedMs: 14 * MINUTE + 9_000, waitReason: "engineMemory", killedForMemory: true }))
      .toMatchObject({ title: "<b>x</b>", href: "#/runs/proj-payments/check/run-01", about: "Payments API, commands waited 14m for memory, took 5m", memory: "1 GB of 2 GB", killed: true, tone: "passed" });
    expect(run({ waitingSinceEpochMs: NOW - 2 * MINUTE, waitedMs: 5 * MINUTE, waitReason: "engineMemory" })).toMatchObject({ about: "Payments API, a command has waited 2m for memory", result: "Running" });
    expect(run({ finishedAtEpochMs: NOW }).result).toBe("Not known");
    expect(run({ kind: "cacheWarmUp", outcome: "later", finishedAtEpochMs: NOW })).toMatchObject({ title: "Filling the dependency cache", result: "Did not finish" });
  });

  it("shows a proposal as what is now and what would be", () => {
    const proposal = { id: "p", title: "Raise it", kind: "limits", projectId: "proj-payments", state: "open", stale: false, limits: { memoryMb: 4 * GB, totalSeconds: 3_600 }, before: { memoryMb: 2 * GB } } as const;
    expect(dockerProposal(proposal, SNAPSHOT)).toMatchObject({ does: "For every Project's jobs. Nothing changes until you apply it.", act: "Apply", numbers: [{ label: "Memory per job", before: "2 GB", after: "4 GB" }, { label: "Time per job", before: null, after: "1h" }] });
  });
});

describe("letting the server set Docker's memory", () => {
  const resize = (change: Partial<ContainerEngineResizeDto> = {}): ContainerEngineResizeDto => ({ possible: true, currentMb: 8 * GB, maximumMb: 24 * GB, history: [], ...change });
  const change = (value: Partial<ContainerEngineChangeDto>): ContainerEngineChangeDto => ({ id: "c", state: "working", fromMb: 8 * GB, toMb: 16 * GB, requestedBy: {} as never, startedAtEpochMs: NOW, ...value });

  it("offers what is advised, within what this computer allows, and only more", () => {
    expect(resizeTarget(resize(), fixtureSizing())).toBe(16 * GB);
    expect(resizeTarget(resize({ maximumMb: 12 * GB }), fixtureSizing())).toBe(12 * GB);
    expect(resizeTarget(resize({ currentMb: 16 * GB }), fixtureSizing())).toBeNull();
    expect(resizeTarget(resize({ possible: false }), fixtureSizing())).toBeNull();
    expect(resizeTarget(resize({ change: change({}) }), fixtureSizing())).toBeNull();
    expect(resizeTarget(resize(), without(fixtureSizing(), "recommendedMb"))).toBeNull();
    expect(resizeTarget(undefined, fixtureSizing())).toBeNull();
    expect(resizeProblem(resize({ possible: false, problem: "dockerTooOld" }))).toContain("4.37");
    expect(resizeProblem(resize({ possible: false, problem: "notDockerDesktop" }))).toBeNull();
  });

  it("says each step as it happens", () => {
    const steps = (value: Partial<ContainerEngineChangeDto>) => resizeSteps(change(value), NOW).map(({ label, standing }) => `${label}: ${standing}`);
    expect(steps({ step: "waitingForRuns", runsLeft: 2, waitsUntilEpochMs: NOW + 28 * MINUTE })).toEqual(["Let 2 runs finish, given up in 28m: now", "Restart Docker: next", "Check what it has: next"]);
    expect(steps({ step: "stopping" })).toEqual(steps({ step: "starting" }));
    expect(steps({ step: "checking" })).toEqual(["Let running work finish: done", "Restart Docker: done", "Check what it has: now"]);
    expect(steps({ step: "takingBack" }).at(-1)).toBe("Put 8 GB back and start Docker again: now");
  });

  it("says how it ended", () => {
    const end = (value: Partial<ContainerEngineChangeDto>) => resizeEnd(change({ finishedAtEpochMs: NOW - 2 * MINUTE, ...value }), NOW);
    expect(end({ state: "succeeded" })).toEqual({ text: "The server set Docker from 8 GB to 16 GB, 2m ago.", failed: false });
    expect(end({ state: "cancelled" })).toEqual({ text: "Setting Docker to 16 GB was called off, 2m ago.", failed: false });
    expect(end({ state: "cancelled", failure: "runsDidNotEnd" })).toEqual({ text: "The server did not set Docker to 16 GB, 2m ago: runs were still at work after 30 minutes. Docker was not touched.", failed: true });
    expect(end({ state: "takenBack", failure: "wrongMemory" })).toEqual({ text: "Setting Docker to 16 GB did not work, 2m ago: it came back with another memory. It has 8 GB again.", failed: true });
    expect(end({ state: "failed", failure: "dockerDidNotStart" }).text).toContain("Docker is not running. Start it on the server's computer.");
  });

  it("names every other container, cleaned", () => {
    expect(otherContainersLine({ count: 3, names: ["a\u202eb", "redis"] })).toBe("Also stops: ab, redis and 1 more.");
  });

  it("says what waits for it, with the way to the page", () => {
    expect(dockerWait("engineRestarting")).toBe("Docker is being given more memory. It starts after that.");
    expect(waitRemedy("engineRestarting")).toBe("docker");
    expect(dockerWait("evaluationCapacity")).toBeNull();
    expect(waitRemedy("containerRuntimeUnavailable")).toBe("docker");
  });
});

describe("asking the server", () => {
  const live = (scope: "full" | "viewer", answer: unknown = {}) => {
    const call = vi.fn(async () => answer);
    return { call, port: daemonDocker(() => ({ connection: { call, scope } as unknown as ControlConnection, identity: { scope } as never }), () => undefined) };
  };

  it("sends nothing for a viewer", async () => {
    const { call, port } = live("viewer");
    for (const ask of [port.capacity(), port.get("day"), port.resize(1), port.resizeCancel("x"), port.setLimits({} as never), port.assistant(), port.send("x"), port.cancel("x"), port.apply("x"), port.discard("x"), port.clear()]) expect(await ask).toMatchObject({ ok: false, message: "Only an admin can see this." });
    expect(call).not.toHaveBeenCalled();
    expect(DOCKER_ADMIN_METHODS).toHaveLength(11);
  });

  it("says why it was refused, and how things stand", async () => {
    const assistant = { messages: [] };
    expect(await live("full", { accepted: false, refusal: "movedOn", assistant }).port.apply("p")).toEqual({ ok: false, message: "What this rests on changed since it was proposed. Nothing was applied.", standing: assistant });
    expect(await live("full", { accepted: true, setUpProjectId: "proj-payments", assistant }).port.apply("p")).toEqual({ ok: true, value: assistant, setUpProjectId: "proj-payments" });
  });

  it("sends the names an admin agreed to only when there are any", async () => {
    const resize = { possible: true, history: [] };
    const otherContainers = { count: 1, names: ["db"] };
    const refused = live("full", { accepted: false, refusal: "otherContainers", otherContainers, resize, assistant: { messages: [] } });
    expect(await refused.port.resize(2_048)).toMatchObject({ ok: false, otherContainers });
    expect(await refused.port.apply("p", ["db"])).toMatchObject({ ok: false, otherContainers });
    await refused.port.resize(2_048, ["db"]);
    await refused.port.resizeCancel("c");
    expect(refused.call.mock.calls).toEqual([["containerEngine.resize", { memoryMb: 2_048 }], ["containerAssistant.apply", { proposalId: "p", confirmedOtherContainers: ["db"] }], ["containerEngine.resize", { memoryMb: 2_048, confirmedOtherContainers: ["db"] }], ["containerEngine.resizeCancel", { changeId: "c" }]]);
    expect(await live("full", { accepted: false, refusal: "tooLate", resize }).port.resizeCancel("c")).toEqual({ ok: false, message: "Docker is being stopped already, so it can no longer be called off." });
  });
});

describe("in the dashboard", () => {
  let root: Root;
  let container: HTMLElement;
  const settle = (ms = 1_000) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
  const open = async (transport: TeamsTransport, hash = "#/docker") => {
    window.history.replaceState(null, "", hash);
    const store = new ProjectionStore(transport);
    container = document.body.appendChild(document.createElement("div"));
    root = createRoot(container);
    act(() => { store.start(); root.render(createElement(App, { source: store })); });
    await settle();
  };
  const admin = (docker: FixtureDocker) => createFixtureTransport({ scenario: "admin", docker });
  const viewer = (port = fixtureDocker("tooSmall", () => NOW)) => ({ ...createFixtureTransport({ scenario: "viewer" }), docker: port });
  const main = () => container.querySelector("main")!;
  const row = () => [...container.querySelectorAll<HTMLElement>(".nav-shared .nav-item")].at(-1)!;
  const chat = () => main().querySelector<HTMLElement>(".docker-chat")!;
  const button = (label: string) => [...chat().querySelectorAll("button")].find((candidate) => candidate.textContent === label);
  const press = async (label: string) => { act(() => button(label)!.click()); await settle(0); };
  const ask = async (text: string) => {
    const box = chat().querySelector("textarea")!;
    act(() => { Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(box, text); box.dispatchEvent(new Event("input", { bubbles: true })); });
    await press("Ask");
  };
  const answered = () => settle(5_000);

  beforeEach(() => {
    vi.useFakeTimers({ now: NOW });
    window.matchMedia ??= (() => ({ matches: false, addEventListener() {}, removeEventListener() {} })) as never;
  });
  afterEach(() => { act(() => root.unmount()); container.remove(); vi.useRealTimers(); });

  it.each([["ok", "Server", false], ["new", "Server", false], ["tight", "Server: Docker is nearly full", true], ["tooSmall", "Server: Docker is too small", true], ["missing", "Server: Docker is not installed", true], ["stopped", "Server: Docker is not running", true]] as const)("the menu says %s as %s", async (kind, label, marked) => {
    await open(admin(kind), "#/runs");
    expect(row().textContent).toBe(label);
    expect(row().querySelector(".status-dot") !== null).toBe(marked);
  });

  it("asks and tells a viewer nothing", async () => {
    const port = fixtureDocker("tooSmall", () => NOW);
    const asked = [vi.spyOn(port, "capacity"), vi.spyOn(port, "get"), vi.spyOn(port, "assistant")];
    await open(viewer(port));
    expect(row().textContent).toBe("Server");
    expect(container.querySelector('[href="#/docker"]')).toBeNull();
    expect(main().textContent).toContain("Only an admin can see this");
    expect(chat()).toBeNull();
    for (const one of asked) expect(one).not.toHaveBeenCalled();
  });

  it("follows the server when Docker gets full, and keeps what it knew when it does not answer", async () => {
    let answer: Awaited<ReturnType<DockerPort["capacity"]>> = { ok: true, value: { state: "ok", reasons: [] } as ContainerCapacityDto };
    const source = admin("ok");
    let onSnapshot: (() => void) | undefined;
    const transport = { ...source, docker: { ...source.docker!, capacity: async () => answer }, subscribe: (listener: Parameters<TeamsTransport["subscribe"]>[0]) => { onSnapshot = () => listener({ kind: "snapshot", snapshot: demoSnapshot(Date.now()) }); return source.subscribe(listener); } };
    await open(transport, "#/runs");
    expect(row().textContent).toBe("Server");
    for (const next of [{ ok: true as const, value: { state: "tight" as const, reasons: [] } }, { ok: false as const, message: "no" }]) {
      answer = next;
      act(() => onSnapshot!());
      await settle();
      expect(row().textContent).toBe("Server: Docker is nearly full");
    }
  });

  it("shows the finding, the chart, the Projects and ten runs at first", async () => {
    await open(admin("tooSmall"));
    expect(main().querySelector("#docker-finding")!.textContent).toBe("Docker ran out of memory in 2 runs of Payments API, last 2h ago.");
    expect(main().querySelector(".health-limit")).not.toBeNull();
    expect([...main().querySelectorAll(".need-row h4")].map((name) => name.textContent)).toEqual(["Payments API", "Checkout API", "Mobile App"]);
    expect(main().querySelectorAll(".used-row")).toHaveLength(10);
    act(() => [...main().querySelectorAll("button")].find(({ textContent }) => textContent === "Show 6 more")!.click());
    expect(main().querySelectorAll(".used-row")).toHaveLength(16);
  });

  it("offers questions only while the conversation is empty, and a question only fills the box", async () => {
    await open(admin("tooSmall"));
    expect(chat().querySelectorAll(".chat-start li")).toHaveLength(3);
    await press("Why do commands wait?");
    expect(chat().querySelector("textarea")!.value).toBe("Why do commands wait?");
    expect(chat().querySelectorAll(".message")).toHaveLength(0);
    await press("Ask");
    expect(chat().querySelector(".chat-start")).toBeNull();
    expect(chat().textContent).toContain("Reading what the server measured");
    await press("Cancel");
    expect(chat().textContent).toContain("Cancelled.");
    await press("Clear");
    expect(chat().querySelectorAll(".chat-start li")).toHaveLength(3);
  });

  it("applies or discards a proposal only when pressed", async () => {
    await open(admin("tooSmall"));
    await ask("Help");
    await answered();
    expect(chat().querySelector(".docker-proposal dl")!.textContent).toBe("Memory per job5.8 GB → 4 GBJobs at once4 → 3");
    await press("Apply");
    expect(chat().querySelector(".docker-proposal")).toBeNull();
    expect(chat().querySelector(".message-proposal")!.textContent).toContain("Applied");
    await ask("Fill the cache");
    await answered();
    expect([...chat().querySelectorAll(".message-proposal")].map((line) => line.textContent)).toEqual(["Earlier proposal, replaced", "Fill the dependency cache of Payments API againOpen, below"]);
    await press("Discard");
    expect([...chat().querySelectorAll(".message-proposal")].at(-1)!.textContent).toContain("Discarded");
  });

  it("says why a proposal was refused, and offers it no more once it is stale", async () => {
    await open(admin("tooSmall"));
    await ask("moved");
    await answered();
    await press("Apply");
    expect(chat().textContent).toContain("Nothing was applied.");
    expect(chat().querySelector(".message-proposal")!.textContent).toContain("Out of date");
    expect(chat().querySelector(".docker-proposal")!.textContent).toContain("can no longer be applied");
    expect(button("Apply")).toBeUndefined();
    expect(button("Discard")).toBeDefined();
  });

  it.each([["missing", "Docker is not installed.", "Get Docker"], ["stopped", "Docker is not running.", "sudo systemctl start docker"]] as const)("says how to end it when Docker is %s, and nothing of its size", async (kind, headline, way) => {
    await open(admin(kind));
    expect(finding().querySelector("h3")!.textContent).toBe(headline);
    expect(finding().textContent).toContain("Agents that write code or run tests wait. Those that only read go on.");
    expect(finding().querySelector("ol")!.textContent).toContain(way);
    expect(finding().textContent).not.toMatch(/Set Docker|Set its memory|GB/);
    expect(main().querySelector("#docker-memory")!.closest("section")!.textContent).toContain("Nothing runs now");
    const link = finding().querySelector("ol a");
    if (kind === "missing") expect([link!.getAttribute("href"), link!.getAttribute("target"), link!.getAttribute("rel")]).toEqual(["https://docs.docker.com/get-started/get-docker/", "_blank", "noopener noreferrer"]);
    await ask("Enlarge Docker");
    await answered();
    expect(chat().textContent).toContain("This needs a running Docker.");
    expect(button("Set Docker to 16 GB")).toBeUndefined();
    expect(button("Discard")).toBeDefined();
  });

  it("shows and changes the one setting for every Project's jobs", async () => {
    const source = admin("tight");
    const setLimits = vi.spyOn(source.docker!, "setLimits");
    await open(source);
    const limits = () => main().querySelector<HTMLElement>("section[aria-labelledby=docker-limits]")!;
    const input = (name: string) => limits().querySelector<HTMLInputElement>(`input[name=${name}]`)!;
    const type = (name: string, value: string) => act(() => { Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input(name), value); input(name).dispatchEvent(new Event("input", { bubbles: true })); });
    const save = async () => { act(() => limits().querySelector("form")!.requestSubmit()); await settle(0); };
    expect(limits().querySelector("dl")!.textContent).toBe("Memory per job5.8 GBCPUs per job4Disk per job40 GBTime per command30mTime per job1hJobs at once4");
    // What is wrong with the limit leads to it.
    act(() => finding().querySelector<HTMLElement>("button.link-button")!.click());
    expect(document.activeElement).toBe(input("memoryMb"));
    type("memoryMb", "7");
    await save();
    expect(limits().querySelector("[role=alert]")!.textContent).toBe("Memory per job: from 256 MB to 6 GB.");
    expect([input("memoryMb").getAttribute("aria-invalid"), setLimits.mock.calls.length]).toEqual(["true", 0]);
    type("memoryMb", "5.75");
    type("jobsAtOnce", "2");
    await save();
    // The memory reads the same, so not a megabyte of it moved.
    expect(setLimits).toHaveBeenCalledExactlyOnceWith({ memoryMb: 5_888, cpus: 4, diskMb: 40_960, commandTimeoutSeconds: 1_800, totalSeconds: 3_600, jobsAtOnce: 2 });
    expect(limits().querySelector("dl")!.textContent).toContain("Jobs at once2");
    expect(document.activeElement!.textContent).toBe("Change");
    expect(main().querySelectorAll(".need-row a, .docker-finding a[href*=settings]")).toHaveLength(0);
  });

  it("keeps the form and says why when the server refuses", async () => {
    const source = admin("ok");
    vi.spyOn(source.docker!, "setLimits").mockResolvedValue({ ok: false, message: "Saving the limits failed: too much" });
    await open(source);
    const limits = main().querySelector<HTMLElement>("section[aria-labelledby=docker-limits]")!;
    act(() => limits.querySelector("button")!.click());
    act(() => limits.querySelector("form")!.requestSubmit());
    await settle(0);
    expect(limits.querySelector("[role=alert]")!.textContent).toBe("Saving the limits failed: too much");
    act(() => { limits.querySelector("input")!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); });
    expect(limits.querySelector("form")).toBeNull();
    expect(window.location.hash).toBe("#/docker");
  });

  it("shows no limits for a server that says none", async () => {
    const source = admin("ok");
    const get = source.docker!.get;
    vi.spyOn(source.docker!, "get").mockImplementation(async (span) => { const answer = await get(span); if (!answer.ok) return answer; const { limits: _limits, ...value } = answer.value; return { ok: true, value }; });
    await open(source);
    expect(main().querySelector("#docker-limits")).toBeNull();
  });

  it("notices by itself that Docker runs again", async () => {
    const source = admin("stopped");
    const running = fixtureDocker("ok", () => NOW);
    await open(source);
    vi.spyOn(source.docker!, "get").mockImplementation(running.get);
    await settle(5_000);
    expect(finding().querySelector("h3")!.textContent).toBe("Docker has 16 GB. Four heavy commands fit at once.");
    expect(row().textContent).toBe("Server");
  });

  it("says how our own change ended when Docker did not start again", async () => {
    const source = admin("stopped");
    const { get } = source.docker!;
    vi.spyOn(source.docker!, "get").mockImplementation(async (span) => {
      const answer = await get(span);
      const failed: ContainerEngineChangeDto = { id: "c", state: "failed", failure: "dockerDidNotStart", fromMb: 8 * GB, toMb: 16 * GB, requestedBy: { kind: "local" }, startedAtEpochMs: NOW - MINUTE, finishedAtEpochMs: NOW };
      return answer.ok ? { ok: true, value: { ...answer.value, resize: { possible: true, previousMb: 8 * GB, history: [failed] } } } : answer;
    });
    await open(source);
    expect(finding().querySelector(".access-notice")!.textContent).toContain("it did not start in time");
    expect(finding().textContent).not.toContain("Set it back");
  });

  const finding = () => main().querySelector<HTMLElement>(".docker-finding")!;
  const pressAbove = async (label: string) => { act(() => [...finding().querySelectorAll("button")].find(({ textContent }) => textContent === label)!.click()); await settle(0); };

  it("enlarges Docker at one press, step by step, and offers the way back", async () => {
    await open(admin("tooSmall"));
    expect(finding().querySelector("details")!.open).toBe(false);
    expect(finding().textContent).toContain("Docker restarts for this.");
    await pressAbove("Set Docker to 16 GB");
    expect(finding().querySelector("h3")!.textContent).toBe("Setting Docker from 8 GB to 16 GB.");
    expect(finding().querySelector("li.now")!.textContent).toContain("Let 2 runs finish");
    expect(finding().textContent).toContain("Call off");
    await settle(13_000);
    expect(finding().querySelector("li.now")!.textContent).toContain("Restart Docker");
    expect(finding().textContent).not.toContain("Call off");
    await settle(20_000);
    expect(finding().textContent).toContain("The server set Docker from 8 GB to 16 GB");
    expect(finding().textContent).toContain("Set it back to 8 GB");
    expect(row().textContent).toBe("Server");
    expect(main().querySelector("#docker-changes")).not.toBeNull();
  });

  it("can be called off until Docker is stopped", async () => {
    await open(admin("tooSmall"));
    await pressAbove("Set Docker to 16 GB");
    await pressAbove("Call off");
    await settle(0);
    expect(finding().textContent).toContain("was called off");
    expect(finding().textContent).toContain("Set Docker to 16 GB");
  });

  it("opens the steps by hand when it did not work", async () => {
    await open(admin("resizeFails"));
    await pressAbove("Set Docker to 16 GB");
    await settle(40_000);
    expect(finding().querySelector(".access-notice")!.textContent).toContain("It has 8 GB again.");
    expect(finding().querySelector("details")!.open).toBe(true);
  });

  it.each(["old", "colima", "linux", "limit"] as const)("has no button for %s", async (kind) => {
    await open(admin(kind));
    expect(finding().textContent).not.toContain("Set Docker to");
    expect(finding().querySelector("details")).toBeNull();
    expect(finding().querySelector(".docker-steps") !== null).toBe(kind === "old" || kind === "colima");
  });

  it("stops containers of others only after an admin agreed to exactly those", async () => {
    const source = admin("foreign");
    const resize = vi.spyOn(source.docker!, "resize");
    await open(source);
    await pressAbove("Set Docker to 16 GB");
    expect(finding().textContent).toContain("Also stops: postgres-dev, redis-cache.");
    resize.mockResolvedValueOnce({ ok: false, message: "", otherContainers: { count: 1, names: ["mysql"] } });
    await pressAbove("Set Docker to 16 GB and stop these 2");
    expect(resize).toHaveBeenLastCalledWith(16 * GB, ["postgres-dev", "redis-cache"]);
    expect(finding().textContent).toContain("Other containers run now than a moment ago.");
    await pressAbove("Set Docker to 16 GB and stop it");
    expect(resize).toHaveBeenLastCalledWith(16 * GB, ["mysql"]);
    await pressAbove("Back");
    expect(finding().textContent).not.toContain("Also stops");
  });

  it("does the same for the agent's proposal, once an admin applies it", async () => {
    const source = admin("foreign");
    const apply = vi.spyOn(source.docker!, "apply");
    await open(source);
    await ask("Enlarge Docker");
    await answered();
    expect(chat().querySelector(".docker-proposal dl")!.textContent).toBe("Docker's memory8 GB → 16 GB");
    await press("Set Docker to 16 GB");
    expect(chat().textContent).toContain("Also stops: postgres-dev, redis-cache.");
    await press("Set Docker to 16 GB and stop these 2");
    expect(apply).toHaveBeenLastCalledWith("docker-resize", ["postgres-dev", "redis-cache"]);
    expect(chat().querySelector(".message-proposal")!.textContent).toContain("Started");
    expect(finding().querySelector("h3")!.textContent).toContain("Setting Docker from 8 GB to 16 GB.");
  });

  it("leads to the setup of the Project", async () => {
    await open(admin("tooSmall"));
    await ask("set up");
    await answered();
    await press("Go to the setup");
    expect(window.location.hash).toBe("#/projects/proj-checkout/settings/run-environment");
  });

  it("leads from the setup and from a run that waits to the page", async () => {
    await open(admin("tooSmall"), "#/projects/proj-catalog/settings/run-environment");
    await settle(3_000);
    expect(main().textContent).toContain("Docker has 7.8 GB. This Project's heaviest command needs about 3.4 GB; for four at once give it 16 GB. See Docker");
    act(() => { window.location.hash = "#/runs/proj-payments/work/run-29"; window.dispatchEvent(new HashChangeEvent("hashchange")); });
    await settle();
    expect(main().textContent).toContain("Docker is being given more memory. It starts after that.");
    expect(main().querySelector('a[href="#/docker"]')!.textContent).toBe("See Docker");
  });

  it("gives a viewer the reason a run waits, without the link", async () => {
    await open(viewer(), "#/runs/proj-payments/work/run-29");
    expect(main().textContent).toContain("Docker is being given more memory.");
    expect(container.querySelector('a[href="#/docker"]')).toBeNull();
  });
});
