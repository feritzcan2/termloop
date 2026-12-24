// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ContainerCapacityDto, ContainerCapacityReasonDto, ContainerRunDto, ContainerSizingDto } from "@termloop/contract/current";
import type { ControlConnection } from "../src/renderer/access/access-connection.js";
import { dockerFinding, dockerProposal, dockerRuns, memoryUse, setUpSizing, sizingBasis } from "../src/renderer/model/docker-model.js";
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
    expect(said({ code: "waitedForMemory", count: 5, waitedMs: 41 * MINUTE, waitingNow: 1 }).text).toBe("5 runs of Payments API waited for memory, 41m in all. 1 run waits for memory now.");
    expect(said({ code: "waitedForMemory", waitingNow: 2 }).text).toBe("2 runs wait for memory now.");
    expect(said({ code: "runDoesNotFit", neededMb: 9.2 * GB }).text).toBe("One run of Payments API needs about 9.2 GB, and Docker has 7.8 GB.");
    expect(said({ code: "runDoesNotFit", neededMb: 7.5 * GB }).text).toBe("One run of Payments API needs about 7.5 GB. Docker has 7.8 GB, and needs some of it itself.");
    expect(said({ code: "limitTooLow", limitMb: 2 * GB, neededMb: 3 * GB })).toEqual({ text: "Runs of Payments API reach their limit of 2 GB and need about 3 GB.", fix: { label: "Change the limit", href: "#/projects/proj-payments/settings/run-environment" } });
    expect(said({ code: "diskLow", projectIds: [], freeDiskMb: 3 * GB }).text).toContain("Docker has 3 GB of disk space left.");
    // A Project this client does not know, and a word of a later server.
    expect(said({ projectIds: ["gone"], count: 1 }).text).toBe("Docker ran out of memory in 1 run of A removed Project.");
    expect(said({ code: "later" as never }).text).toBe("later of Payments API.");
  });

  it("says when nothing is wrong, and when nobody knows", () => {
    const headline = (kind: FixtureDocker) => dockerFinding(fixtureCapacity(kind, NOW), SNAPSHOT, NOW).headline.text;
    expect(headline("ok")).toBe("Docker has 16 GB. Four runs fit at once.");
    expect(headline("new")).toBe("Docker did not say how much memory it has.");
    expect(headline("unused")).toBe("No Project uses Docker yet.");
  });

  it("says what to set it to, for this engine, and only what its maker documents", () => {
    const finding = (kind: FixtureDocker) => dockerFinding(fixtureCapacity(kind, NOW), SNAPSHOT, NOW);
    expect(finding("tooSmall").advice).toBe("Set its memory from 7.8 GB to 16 GB. Then four runs fit at once.");
    expect(finding("tooSmall").steps.at(-1)!.text).toBe("Set the memory limit to 16 GB and apply it.");
    expect(finding("colima").steps.at(-1)!.tools).toEqual([{ tool: "Colima", command: "colima stop && colima start --memory 16" }, { tool: "OrbStack", words: "Settings, Memory limit" }]);
    expect(finding("smallComputer").advice).toBe("Set its memory from 4 GB to 9 GB. That is the most this computer with 16 GB can spare: one run fits at a time.");
    expect(finding("linux")).toMatchObject({ steps: [], advice: "This computer with 8 GB cannot give it more: one run fits at a time. More need a larger computer." });
    expect(finding("ok")).toMatchObject({ steps: [], advice: null });
  });
});

it("says on the setup what Docker has and what this Project needs", () => {
  expect(setUpSizing(fixtureSizing())).toBe("Docker has 7.8 GB. This Project needs about 3.4 GB per run; for four at once give it 16 GB.");
  expect(setUpSizing(fixtureSizing({ recommendedMb: 9 * GB, runsThatFit: 2, largerComputerNeeded: true }))).toBe("Docker has 7.8 GB. This Project needs about 3.4 GB per run. Give it 9 GB, the most this computer can spare: two runs fit at once.");
  expect(setUpSizing(without(fixtureSizing({ engineMemoryMb: 16 * GB }), "recommendedMb"))).toBe("Docker has 16 GB. This Project needs about 3.4 GB per run, so four runs fit at once.");
  expect(setUpSizing(without(fixtureSizing({ runsThatFit: 0, largerComputerNeeded: true }), "recommendedMb"))).toBe("Docker has 7.8 GB. This Project needs about 3.4 GB per run, which does not fit, and this computer cannot give Docker more.");
  expect(setUpSizing(without(fixtureSizing(), "recommendedMb", "engineMemoryMb", "runsThatFit"))).toBe("This Project needs about 3.4 GB per run.");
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
      .toMatchObject({ title: "<b>x</b>", href: "#/runs/proj-payments/check/run-01", about: "Payments API, waited 14m for memory, took 5m", memory: "1 GB of 2 GB", killed: true, tone: "passed" });
    expect(run({ finishedAtEpochMs: NOW }).result).toBe("Not known");
    expect(run({ kind: "cacheWarmUp", outcome: "later", finishedAtEpochMs: NOW })).toMatchObject({ title: "Filling the dependency cache", result: "Did not finish" });
  });

  it("shows a proposal as what is now and what would be", () => {
    const proposal = { id: "p", title: "Raise it", kind: "limits", projectId: "proj-payments", state: "open", stale: false, limits: { memoryMb: 4 * GB, totalSeconds: 3_600 }, before: { memoryMb: 2 * GB } } as const;
    expect(dockerProposal(proposal, SNAPSHOT)).toMatchObject({ project: "Payments API", act: "Apply", numbers: [{ label: "Memory per run", before: "2 GB", after: "4 GB" }, { label: "Time per run", before: null, after: "1h" }] });
  });
});

describe("asking the server", () => {
  const live = (scope: "full" | "viewer", answer: unknown = {}) => {
    const call = vi.fn(async () => answer);
    return { call, port: daemonDocker(() => ({ connection: { call, scope } as unknown as ControlConnection, identity: { scope } as never }), () => undefined) };
  };

  it("sends nothing for a viewer", async () => {
    const { call, port } = live("viewer");
    for (const ask of [port.capacity(), port.get("day"), port.assistant(), port.send("x"), port.cancel("x"), port.apply("x"), port.discard("x"), port.clear()]) expect(await ask).toMatchObject({ ok: false, message: "Only an admin can see this." });
    expect(call).not.toHaveBeenCalled();
    expect(DOCKER_ADMIN_METHODS).toHaveLength(8);
  });

  it("says why it was refused, and how things stand", async () => {
    const assistant = { messages: [] };
    expect(await live("full", { accepted: false, refusal: "movedOn", assistant }).port.apply("p")).toEqual({ ok: false, message: "The Project's run environment changed since this was proposed. Nothing was applied.", standing: assistant });
    expect(await live("full", { accepted: true, setUpProjectId: "proj-payments", assistant }).port.apply("p")).toEqual({ ok: true, value: assistant, setUpProjectId: "proj-payments" });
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
  const row = () => container.querySelector<HTMLElement>('.nav-item[href="#/docker"]');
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

  it.each([["ok", "Docker", false], ["new", "Docker", false], ["tight", "Docker is nearly full", true], ["tooSmall", "Docker is too small", true]] as const)("the menu says %s as %s", async (kind, label, marked) => {
    await open(admin(kind), "#/runs");
    expect(row()!.textContent).toBe(label);
    expect(row()!.querySelector(".status-dot") !== null).toBe(marked);
  });

  it("asks and tells a viewer nothing", async () => {
    const port = fixtureDocker("tooSmall", () => NOW);
    const asked = [vi.spyOn(port, "capacity"), vi.spyOn(port, "get"), vi.spyOn(port, "assistant")];
    await open(viewer(port));
    expect(row()).toBeNull();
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
    expect(row()!.textContent).toBe("Docker");
    for (const next of [{ ok: true as const, value: { state: "tight" as const, reasons: [] } }, { ok: false as const, message: "no" }]) {
      answer = next;
      act(() => onSnapshot!());
      await settle();
      expect(row()!.textContent).toBe("Docker is nearly full");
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
    await press("Why do runs wait?");
    expect(chat().querySelector("textarea")!.value).toBe("Why do runs wait?");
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
    expect(chat().querySelector(".docker-proposal dl")!.textContent).toBe("Memory per run5.8 GB → 4 GBTime per command10m → 20m");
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
    expect(main().textContent).toContain("Docker has 7.8 GB. This Project needs about 3.4 GB per run; for four at once give it 16 GB. See Docker");
    act(() => { window.location.hash = "#/runs/proj-payments/work/run-29"; window.dispatchEvent(new HashChangeEvent("hashchange")); });
    await settle();
    expect(main().textContent).toContain("Docker has no memory free for it now. It starts when there is enough.");
    expect(main().querySelector('a[href="#/docker"]')!.textContent).toBe("See Docker");
  });

  it("gives a viewer the reason a run waits, without the link", async () => {
    await open(viewer(), "#/runs/proj-payments/work/run-29");
    expect(main().textContent).toContain("Docker has no memory free for it now.");
    expect(container.querySelector('a[href="#/docker"]')).toBeNull();
  });
});
