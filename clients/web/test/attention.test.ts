import { describe, expect, it, vi } from "vitest";
import type { AgentRunDto, PackageRegistryStatusDto } from "@termloop/contract/current";
import { activeWork, runningCounts } from "../src/renderer/model/active-work.js";
import { attentionMarks, environmentNote, missingFor, requestNeed, slackNeed, type AttentionNotes } from "../src/renderer/model/attention.js";
import type { RequestSummary } from "../src/renderer/state/requests.js";
import { routeHref } from "../src/renderer/state/route.js";
import type { SetupReadiness } from "../src/renderer/state/server-readiness.js";
import type { SlackStatus } from "../src/renderer/state/slack.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { FIXTURE_RUNTIME, fixtureEnvironment, fixturePrepared } from "../src/renderer/transport/fixture/fixture-run-environment.js";
import { createFixtureTransport } from "../src/renderer/transport/fixture/fixture-transport.js";
import { AttentionWatch } from "../src/renderer/ui/attention-watch.js";
import type { ProjectionSource } from "../src/renderer/ui/hooks.js";

const NOW = Date.UTC(2026, 11, 24, 12, 0);
const SNAPSHOT = demoSnapshot(NOW);
const NOTHING: AttentionNotes = { environments: new Map(), requests: new Map(), runs: [], registries: null, slack: null, readiness: null };
const marks = (notes: Partial<AttentionNotes>, snapshot = SNAPSHOT) => attentionMarks(snapshot, { ...NOTHING, ...notes });
const settings = (notes: Partial<AttentionNotes>, id = "proj-payments", snapshot = SNAPSHOT) => marks(notes, snapshot).projects.get(id)!.settings;

describe("what waits for a person", () => {
  it("is an environment only an admin can put right, not one the server works on", () => {
    const need = (id: string) => environmentNote(fixturePrepared(`proj-${id}`, NOW)).needs;
    expect(["infra", "notify", "catalog", "checkout", "orders"].map(need)).toEqual(["Needs a password", "Needs a new password", "The repository cannot be read", "Agents cannot test here", "Agents cannot work here"]);
    expect(["storefront", "ledger", "mobile", "payments", "billing", "search", "mailer"].map(need)).toEqual(Array(7).fill(null));
  });

  it("is a request that waits for a decision, not for its requester's answer", () => {
    const request = (state: RequestSummary["state"]) => ({ id: state, state }) as RequestSummary;
    expect(requestNeed([request("waitingForPerson")])).toBeNull();
    expect(requestNeed([request("waitingForApproval"), request("waitingForPerson")])).toEqual({ count: 1, words: "1 waits for approval" });
    expect(requestNeed([request("waitingForApproval"), request("waitingForApproval")])!.words).toBe("2 wait for approval");
    expect(requestNeed([request("waitingForApproval"), request("failed")])!.words).toBe("2 need a person");
  });

  it("is Slack once it refuses the server, not while the server connects again", () => {
    const status = (reason?: SlackStatus["reason"], state: SlackStatus["state"] = "disconnected") => ({ state, reason }) as SlackStatus;
    expect([status("tokenRejected"), status("storedUnreadable"), status("scopeMissing")].map(slackNeed)).toEqual(["Slack needs new keys", "Slack needs new keys", "Slack misses a permission"]);
    expect([status("unreachable"), status("rateLimited"), status(undefined, "connected"), status(undefined, "notConnected"), status(undefined, "connecting")].map(slackNeed)).toEqual(Array(5).fill(null));
  });

  it("marks a missing password at its Project and at Packages, until it is stored", () => {
    const missing = { registries: [], needed: [{ host: "pkgs.acme.example", kind: "nuget", projectIds: ["proj-payments"] }] } as unknown as PackageRegistryStatusDto;
    const environments = new Map([["proj-payments", { needs: "Needs a password", brief: null, line: "", agentRunId: null, since: null, registry: { host: "pkgs.acme.example", kind: "nuget" as const, reason: "missing" as const } }]]);
    expect(settings({ registries: missing })).toBe("Needs a password");
    expect(settings({ registries: missing }, "proj-ledger")).toBeNull();
    expect(marks({ registries: missing }).packages).toBe("pkgs.acme.example needs a password");
    expect(settings({ environments })).toBe("Needs a password");
    expect(settings({ environments, registries: { registries: [], needed: [] } })).toBeNull();
    expect(marks({ registries: { registries: [], needed: [], storedUnreadable: true } }).packages).toBe("The passwords cannot be read");
  });

  it("is a setup that is not finished, and results that GitHub refuses", () => {
    const changed = (change: object) => ({ ...SNAPSHOT, projects: SNAPSHOT.projects.map((project) => project.project.id === "proj-payments" ? { ...project, ...change } : project) });
    expect(settings({})).toBeNull();
    expect(settings({}, "proj-payments", changed({ playbook: null }))).toBe("Setup is not finished");
    const { pullRequestSources } = SNAPSHOT.projects.find(({ project }) => project.id === "proj-payments")!;
    const refused = (failureReason: string) => changed({ pullRequestSources: pullRequestSources.map((source) => ({ ...source, publishVerdicts: true, verdictPublication: { failureReason } })) });
    expect(settings({}, "proj-payments", refused("permissionDenied"))).toBe("Results are not published");
    expect(settings({}, "proj-payments", refused("rateLimited"))).toBeNull();
  });
});

describe("what the menu lists", () => {
  const readiness = (change: Partial<SetupReadiness> = {}) => ({ github: { ok: true, title: "", detail: "" }, agents: [{ agentId: "claude", label: "Claude Code", models: [], reasoning: [], modelReasoning: [], usable: true, check: { ok: true, title: "", detail: "" }, setup: null }], ...change }) as SetupReadiness;
  const listed = (projectId: string | null, notes: Partial<AttentionNotes>, snapshot = SNAPSHOT, docker?: "programMissing" | "engineNotAnswering") => {
    const all = { ...NOTHING, ...notes };
    return missingFor(projectId, attentionMarks(snapshot, all, docker), all).map(({ words, route }) => [words, routeHref(route)]);
  };

  it("has one line for the setup agent, which leads to its run", async () => {
    const answer = await createFixtureTransport({ scenario: "admin" }).runs!.list({ projectId: "proj-mobile" }, { limit: 1 });
    const now = answer.ok ? answer.value.current : [];
    const environments = new Map([["proj-mobile", environmentNote(fixturePrepared("proj-mobile", NOW))]]);
    const lines = (runs: readonly AgentRunDto[]) => activeWork("proj-mobile", { ...NOTHING, environments, runs }).map(({ words, href }) => [words, href]);
    expect(lines(now)[0]).toEqual(["Setup agent", "#/runs/proj-mobile/setup/setup-mobile"]);
    expect(lines(now).filter(([words]) => words === "Setup agent")).toHaveLength(1);
    // The list of runs may be behind.
    expect(lines([])).toEqual([["Setup agent", "#/runs/proj-mobile/setup/setup-mobile"]]);
    expect(activeWork("proj-mobile", { ...NOTHING, runs: now })[0]!.title).toBe("The setup agent is working out how to build the Project. Running ./gradlew test --offline");
  });

  it("says what to do for what is missing, and nothing once all is there", () => {
    expect(listed("proj-payments", { readiness: readiness() })).toEqual([]);
    const registries = { registries: [{ host: "pkgs.dev.azure.com", state: "rejected", projectIds: ["proj-payments"] }], needed: [{ host: "pkgs.acme.example", kind: "nuget", projectIds: ["proj-payments"] }] } as unknown as PackageRegistryStatusDto;
    expect(listed("proj-payments", { registries })).toEqual([["Add password for pkgs.acme.example", "#/projects/proj-payments/settings/run-environment"], ["Replace password for pkgs.dev.azure.com", "#/projects/proj-payments/settings/run-environment"]]);
    expect(listed(null, { registries }).map(([, href]) => href)).toEqual(["#/packages", "#/packages"]);
    // Nobody of its developers is turned on.
    expect(listed("proj-mailer", {})).toEqual([["Turn on a developer", "#/projects/proj-mailer/developers"]]);
  });

  it("starts with the server, whose first page has all of it while there is no Project", () => {
    const none = { github: { ok: false, title: "", detail: "" }, agents: [] };
    expect(listed(null, { readiness: readiness(none) }, SNAPSHOT, "engineNotAnswering")).toEqual([["Start Docker", "#/docker"], ["Sign in an agent program", "#/runtimes"], ["Connect GitHub", "#/github"]]);
    const first = listed(null, { readiness: readiness(none) }, { ...SNAPSHOT, projects: [] }, "programMissing");
    expect(first.map(([words]) => words)).toEqual(["Install Docker", "Sign in an agent program", "Connect GitHub", "Add a Project"]);
    expect(new Set(first.map(([, href]) => href)).size).toBe(1);
  });

  it("misses a branch to follow only when the server could say so", () => {
    const snapshot = { ...SNAPSHOT, projects: SNAPSHOT.projects.map((project) => project.project.id === "proj-payments" ? { ...project, pullRequestSources: [] } : project) };
    expect(listed("proj-payments", {}, snapshot).map(([words]) => words)).toEqual(["Choose a branch to follow"]);
    expect(listed("proj-payments", {}, { ...snapshot, unavailable: [{ method: "taskSource.list", projectIds: ["proj-payments"] }] })).toEqual([]);
  });

  it("says what each agent does to what, those that wait last", () => {
    const run = (id: string, change: Partial<AgentRunDto>): AgentRunDto => ({ id, kind: "check", projectId: "p", result: "running", outcome: "running", atEpochMs: NOW - 60_000, startedAtEpochMs: NOW - 60_000, ...change });
    const runs = [
      run("e", { kind: "containerHelp" }), run("d", { kind: "work", outcome: "queued", title: "Refund endpoint", atEpochMs: NOW - 90_000 }), run("c", { kind: "request", requestId: "r", title: "Search payments", atEpochMs: NOW - 10_000 }),
      run("b", { kind: "fix", pullRequestNumber: 409, atEpochMs: NOW - 30_000 }), run("a", { pullRequestNumber: 412 }), run("x", { projectId: "q" }), run("o", { finishedAtEpochMs: NOW }),
    ];
    const environments = new Map([["p", environmentNote(fixturePrepared("proj-ledger", NOW))]]);
    const lines = activeWork("p", { ...NOTHING, runs, environments });
    expect(lines.map(({ words }) => words)).toEqual(["Downloading packages", "Reviewing #412", "Fixing #409", "Answering: Search payments", "Waiting to write: Refund endpoint"]);
    expect(lines[3]!.href).toBe("#/projects/p/requests/r");
    expect([...runningCounts({ ...NOTHING, runs })]).toEqual([["p", 3], ["q", 1]]);
  });

  it("names the step a check answers, as not every check is a review", () => {
    const check = (outcome: "running" | "queued") => ({ id: outcome, kind: "check", projectId: "p", outcome, atEpochMs: NOW, stepTitle: "Unit tests", pullRequestNumber: 412 }) as AgentRunDto;
    expect(activeWork("p", { ...NOTHING, runs: [check("running"), check("queued")] }).map(({ words }) => words)).toEqual(["Unit tests #412", "Waiting to run Unit tests #412"]);
    const trials = [{ ...check("running"), first: true }, { ...check("queued"), trial: true }];
    expect(activeWork("p", { ...NOTHING, runs: trials }).map(({ words }) => words)).toEqual(["Trial: Unit tests #412", "Trial: Waiting to run Unit tests #412"]);
  });
});

describe("the watch", () => {
  const setUp = () => {
    let now = NOW;
    const source = createFixtureTransport({ scenario: "admin", latencyMs: 0, advanceAfterMs: null }) as unknown as ProjectionSource;
    const environment = vi.spyOn(source.runEnvironment!, "read");
    const registries = vi.spyOn(source.registries!, "list");
    const slack = vi.spyOn(source.slack!, "status");
    return { watch: new AttentionWatch(source, () => now), environment, registries, slack, later: (ms: number) => { now += ms; } };
  };
  const flush = () => new Promise((resolve) => setTimeout(resolve, 450));

  it("reads the chosen Project soon again and the others rarely, only when asked to look", async () => {
    const { watch, environment, registries, slack, later } = setUp();
    const ids = ["proj-infra", "proj-payments", "proj-orders"];
    const look = async () => { watch.look(ids, "proj-infra", true); await flush(); };
    await look();
    expect(environment.mock.calls.map(([id]) => id)).toEqual(ids);
    expect(watch.getNotes().environments.get("proj-orders")!.needs).toBe("Agents cannot work here");
    later(5_000);
    await look();
    expect(environment).toHaveBeenCalledTimes(3);
    later(15_000);
    await look();
    expect(environment.mock.calls.slice(3).map(([id]) => id)).toEqual(["proj-infra"]);
    expect([registries.mock.calls.length, slack.mock.calls.length]).toEqual([2, 1]);
    later(5 * 60_000);
    await look();
    expect(environment).toHaveBeenCalledTimes(7);
  });

  it("tells a viewer what goes on, and asks nothing else", async () => {
    const { watch, environment, registries, slack } = setUp();
    watch.look(["proj-payments", "proj-infra"], "proj-payments", false);
    await flush();
    watch.rest();
    expect(watch.getNotes().runs.length).toBeGreaterThan(0);
    expect([environment.mock.calls.length, registries.mock.calls.length, slack.mock.calls.length]).toEqual([1, 0, 0]);
  });

  it("reads what changed too soon once more, and then no more", async () => {
    vi.useFakeTimers({ now: NOW });
    try {
      const source = createFixtureTransport({ scenario: "admin", latencyMs: 0, advanceAfterMs: null }) as unknown as ProjectionSource;
      const list = vi.spyOn(source.runs!, "list");
      const watch = new AttentionWatch(source);
      watch.look([], null, false);
      await vi.advanceTimersByTimeAsync(500);
      watch.look([], null, false);
      watch.look([], null, false);
      expect(list).toHaveBeenCalledTimes(1);
      await vi.advanceTimersByTimeAsync(1_600);
      expect(list).toHaveBeenCalledTimes(2);
      await vi.advanceTimersByTimeAsync(120_000);
      expect(list).toHaveBeenCalledTimes(2);
    } finally { vi.useRealTimers(); }
  });

  it("notes what a page reads, and does not read it again", async () => {
    const { watch, environment } = setUp();
    const heard = vi.fn();
    watch.subscribe(heard);
    await watch.source.runEnvironment!.read("proj-infra");
    expect(watch.getNotes().environments.get("proj-infra")).toMatchObject({ needs: "Needs a password", registry: { host: "pkgs.acme.example" } });
    expect(heard).toHaveBeenCalledTimes(1);
    watch.look(["proj-infra"], "proj-infra", true);
    await flush();
    expect(environment).toHaveBeenCalledTimes(1);
  });

  it("keeps the newer of two answers, and stops with the page", async () => {
    const { watch, environment, later } = setUp();
    let first!: (value: Awaited<ReturnType<NonNullable<ProjectionSource["runEnvironment"]>["read"]>>) => void;
    environment.mockImplementationOnce(() => new Promise((resolve) => { first = resolve; }));
    const slow = watch.source.runEnvironment!.read("proj-infra");
    later(1);
    await watch.source.runEnvironment!.read("proj-infra");
    first({ ok: true, value: { configuration: fixtureEnvironment("proj-payments"), runtime: FIXTURE_RUNTIME, ...fixturePrepared("proj-payments", NOW) } });
    await slow;
    expect(watch.getNotes().environments.get("proj-infra")!.needs).toBe("Needs a password");
    environment.mockClear();
    watch.look(["a", "b", "c"], null, true);
    watch.rest();
    await flush();
    expect(environment.mock.calls.length).toBeLessThanOrEqual(1);
  });
});
