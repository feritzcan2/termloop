import { TermLoopControlError, type AgentRunActivityEntryDto, type AgentRunDto, type AgentRunGetResult, type AgentRunOutcome } from "@termloop/contract/current";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { formatDuration } from "../src/renderer/model/duration.js";
import { runDays, runDetailView, runView } from "../src/renderer/model/run-model.js";
import { activityView, nowWords } from "../src/renderer/model/run-activity.js";
import { withNewest, withOlder, type RunFilter, type RunsPort } from "../src/renderer/state/runs.js";
import { daemonRuns, RUN_METHODS } from "../src/renderer/transport/daemon/runs.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { createFixtureTransport } from "../src/renderer/transport/fixture/fixture-transport.js";
import { RunDetail } from "../src/renderer/ui/Run.js";
import { RunRows, RunsView } from "../src/renderer/ui/Runs.js";
import type { ControlConnection } from "../src/renderer/access/access-connection.js";
import { ControlFailure } from "./fake-access-server.js";

const NOW = Date.UTC(2026, 11, 23, 12, 0);
const SNAPSHOT = demoSnapshot(NOW);
const run = (change: Partial<AgentRunDto> = {}): AgentRunDto => ({ id: "r1", kind: "check", projectId: "proj-payments", result: "yes", outcome: "passed", atEpochMs: NOW - 60_000, startedAtEpochMs: NOW - 60_000, finishedAtEpochMs: NOW, ...change });
const ended = (id: string) => run({ id });
const none = () => ({ current: [], entries: [] });

describe("the runs of a list", () => {
  it("keeps the older ones already read when the newest are read again", () => {
    const first = withNewest(null, { current: [], entries: [ended("c"), ended("b")], nextCursor: "at-b" });
    const both = withOlder(first, "at-b", { current: [], entries: [ended("b"), ended("a")] });
    expect(both.entries.map((value) => value.id)).toEqual(["c", "b", "a"]);
    const again = withNewest(both, { current: [run({ id: "e", outcome: "running" })], entries: [ended("d"), ended("c")], nextCursor: "at-c" });
    expect(again.entries.map((value) => value.id)).toEqual(["d", "c", "b", "a"]);
    expect(again.next).toBeNull();
  });

  it("starts over when more came in than one page holds, and drops a page that was asked for before", () => {
    const known = withNewest(null, { current: [], entries: [ended("b"), ended("a")], nextCursor: "at-a" });
    const over = withNewest(known, { current: [], entries: [ended("z"), ended("y")], nextCursor: "at-y" });
    expect(over.entries.map((value) => value.id)).toEqual(["z", "y"]);
    expect(withOlder(over, "at-a", { current: [], entries: [ended("0")] })).toBe(over);
  });

  it("stand by day, with today and yesterday named", () => {
    const at = (id: string, ago: number) => runView(run({ id, atEpochMs: NOW - ago }), SNAPSHOT, NOW);
    const days = runDays([at("a", 0), at("b", 11 * 3_600_000), at("c", 13 * 3_600_000), at("d", 40 * 3_600_000)], NOW);
    expect(days.map((day) => [day.label, day.runs.length])).toEqual([["Today", 2], ["Yesterday", 1], ["2026-12-21", 1]]);
  });
});

describe("one run", () => {
  const page = (detail: AgentRunGetResult) => renderToStaticMarkup(createElement(RunDetail, { run: runDetailView(detail, SNAPSHOT, NOW) }));

  it("keeps the name it had, and says what is gone instead of guessing", () => {
    const old = runView(run({ teamAgentId: "gone", agentName: "Night Watch", taskId: "gone", title: "An old change" }), SNAPSHOT, NOW);
    expect(old).toMatchObject({ agentName: "Night Watch", agentId: null, taskId: null, title: "An old change" });
    expect(runView(run({ teamAgentId: "gone" }), SNAPSHOT, NOW)).toMatchObject({ agentName: "Deleted agent", title: "Untitled change", pullRequest: null });
    expect(runView(run({ provider: "codex" }), SNAPSHOT, NOW).agentName).toBe("Codex");
    // A trial is told apart, whether it counted or not.
    expect(runView(run({ outcome: "blocked", trial: true }), SNAPSHOT, NOW).label).toBe("Trial: No");
    expect(runView(run({ outcome: "passed", first: true }), SNAPSHOT, NOW).label).toBe("Trial: Yes");
  });

  it("has words for every outcome", () => {
    const outcomes: AgentRunOutcome[] = ["queued", "preparing", "running", "passed", "waiting", "blocked", "rewound", "interrupted", "pushed", "nothingPushed", "done", "unclear", "pullRequestOpened", "nothingToSubmit", "cancelled", "failed", "asked", "replied", "defined"];
    const labels = outcomes.map((outcome) => runView(run({ outcome }), SNAPSHOT, NOW).label);
    expect(new Set(labels).size).toBe(outcomes.length);
    expect(runView(run({ outcome: "beamedUp" as never }), SNAPSHOT, NOW).label).toBe("beamedUp");
  });

  it("tells how each command and submission went, and keeps quiet about what is held back", () => {
    const at = NOW - 60_000;
    const view = (entries: AgentRunActivityEntryDto[], running = false) => activityView({ run: running ? { ...run({ result: "running", outcome: "running" }), finishedAtEpochMs: undefined } as never : run(), activity: { leftOut: 0, entries } })!;
    const results = view([
      { kind: "command", text: "a", atEpochMs: at, finishedAtEpochMs: at, timedOut: true }, { kind: "command", text: "b", atEpochMs: at },
      { kind: "submission", text: "c", atEpochMs: at, finishedAtEpochMs: at, answer: "accepted" }, { kind: "submission", text: "pkgs.acme.example", atEpochMs: at, finishedAtEpochMs: at, answer: "noted" }, { kind: "said", text: "d", atEpochMs: at },
    ]).entries.map((entry) => entry.result?.label);
    expect(results).toEqual(["Timed out", "Not finished", "Submitted, and it works on the server", "Submitted that it needs a password", undefined]);
    const [hidden, kept] = view([{ kind: "command", withheld: true, exitCode: 0, atEpochMs: at }, { kind: "command", text: "env", withheld: true, exitCode: 0, atEpochMs: at }]).entries;
    expect([hidden!.text.all, hidden!.outputHidden, kept!.text.all, kept!.outputHidden]).toEqual(["A command, hidden because it may hold a secret", false, "env", true]);
    // Thinking, unless an entry is under way; nothing at all from an older server.
    expect(view([{ kind: "said", text: "d", atEpochMs: at }], true).now).toEqual({ words: "Thinking", sinceEpochMs: null });
    expect(view([{ kind: "command", text: "b", atEpochMs: at }], true).now).toBeNull();
    expect(activityView({ run: { ...run({ outcome: "running" }), finishedAtEpochMs: undefined } as never })).toBeNull();
    const long = view([{ kind: "command", text: "x", output: Array.from({ length: 20 }, (_, line) => `line ${line}`).join("\n"), exitCode: 0, atEpochMs: at }]).entries[0]!.output!;
    expect(long.part).toBe("line 14\nline 15\nline 16\nline 17\nline 18\nline 19");
  });

  it("says whether a helper learns a step or an action of it", () => {
    const help = run({ kind: "stepHelp", title: "Deployed to dev", stepTitle: "Deployed to dev" });
    expect(page({ run: help })).toContain("Finds out how &quot;Deployed to dev&quot; is best answered.");
    const html = page({ run: { ...help, title: "Write the tests", actionName: "Write the tests" } });
    expect(html).toContain("Finds out how the action &quot;Write the tests&quot; of &quot;Deployed to dev&quot; is best done.");
  });

  it("shows every use of a tool by its name, what it was given and how it went", () => {
    const at = NOW - 60_000;
    const inputs = [{ name: "channel", text: "releases" }, { name: "message", text: "One\nTwo\nThree\nFour" }];
    const entries: AgentRunActivityEntryDto[] = [
      { kind: "tool", server: "Slack", text: "send message", inputs, atEpochMs: at, finishedAtEpochMs: at + 1_000 },
      { kind: "tool", text: "Read", count: 12, failed: 1, inputs: [{ name: "file_path", text: "a.ts" }], inputsCut: true, atEpochMs: at, finishedAtEpochMs: at },
      { kind: "tool", server: "Slack", text: "send message", withheld: true, failed: 1, atEpochMs: at, finishedAtEpochMs: at },
      { kind: "tool", withheld: true, atEpochMs: at },
    ];
    const views = activityView({ run: run(), activity: { leftOut: 0, entries } })!.entries;
    expect(views.map((entry) => [entry.name, entry.text.all, entry.result?.label])).toEqual([["Slack", "send message", ""], ["Read", "×12", "1 failed"], ["Slack", "send message", "failed"], ["", "A tool, hidden because it may hold a secret", "Not finished"]]);
    expect(views[0]!.output).toEqual({ all: "channel: releases\nmessage: One\nTwo\nThree\nFour", part: "channel: releases\nmessage: One\nTwo\nThree" });
    expect(views[1]!.output!.all).toBe("file_path: a.ts\n…");
    const html = page({ run: run(), activity: { leftOut: 0, entries } });
    expect(html).toContain("<strong>Slack</strong> send message");
    expect(html).toContain("Input hidden, it may hold a secret");
    const working = { ...run({ outcome: "running", result: "running", now: { kind: "tool", server: "Slack", tool: "send message", sinceEpochMs: at } }), finishedAtEpochMs: undefined } as never;
    expect(activityView({ run: working })!.now).toEqual({ words: "Using Slack send message", sinceEpochMs: at });
    expect(nowWords({ kind: "tool", sinceEpochMs: at })).toBe("Using a tool");
  });

  it("has no title over a course that is empty", () => {
    expect(page({ run: run(), activity: { leftOut: 0, entries: [] } })).not.toContain("What it did");
    expect(page({ run: run(), activity: { leftOut: 2, entries: [] } })).toContain("What it did");
  });

  it("names a turn of a request by its channel, and leads to the request", () => {
    const turn = run({ kind: "request", result: "failed", outcome: "failed", requestFailure: "noAnswer", requestId: "req/1", channelName: "product", title: "Refund part of a payment" });
    expect(runView(turn, SNAPSHOT, NOW)).toMatchObject({ at: "Slack #product", label: "No answer", tone: "blocked", href: "#/projects/proj-payments/requests/req%2F1" });
    expect(runView({ ...turn, requestFailure: "beamedUp" as never }, SNAPSHOT, NOW).label).toBe("Did not finish");
    expect(runView(run({ kind: "request", outcome: "defined" }), SNAPSHOT, NOW)).toMatchObject({ label: "Wrote a definition", title: "Untitled request" });
    const html = page({ run: turn, conversation: "startedOver" });
    expect(html).toContain('href="#/projects/proj-payments/requests/req%2F1"');
    expect(html).toContain("The agent ended without an answer.");
    expect(html).toContain("read the whole thread again");
  });

  it("counts a running one up to now", () => {
    const { finishedAtEpochMs: _, ...running } = run({ outcome: "running", startedAtEpochMs: NOW - 190_000 });
    expect(runView(running, SNAPSHOT, NOW)).toMatchObject({ over: false, duration: "3m 10s" });
    expect([formatDuration(0, 42_900), formatDuration(0, 180_000), formatDuration(0, 3_900_000), formatDuration(9, 0)]).toEqual(["42s", "3m", "1h 5m", "0s"]);
  });

  it("leaves out what was not recorded", () => {
    const html = page({ run: run({ title: "An old change" }) });
    expect(html).toContain("Nothing more was kept of this run.");
    for (const label of ["Commit", "Commands", "Step", "Runs on", "Change", "Pull request", "What was asked"]) expect(html).not.toContain(`>${label}<`);
  });

  it("says in the agent's own words why nothing was changed", () => {
    const nothing = run({ kind: "work", result: "no", outcome: "nothingToSubmit", workState: "nothingToSubmit" });
    const view = runDetailView({ run: nothing, detail: "The page is right already." }, SNAPSHOT, NOW);
    expect(view).toMatchObject({ label: "Changed nothing", said: "The page is right already.", why: "" });
    expect(page({ run: nothing, detail: "The page is right already." })).toContain('<p class="run-text">The page is right already.</p>');
    const failed = run({ kind: "work", result: "failed", outcome: "failed", workState: "failed" });
    expect(runDetailView({ run: failed, summary: "I left the lock file alone.", detail: "Too large" }, SNAPSHOT, NOW)).toMatchObject({ said: "I left the lock file alone.", why: "Too large" });
  });

  it("shows what an agent wrote as text only", () => {
    const evil = "<img src=x onerror=alert(1)>\u202e<b>x</b>";
    const html = page({
      run: run({ title: evil, agentName: evil, stepTitle: evil, actionName: evil, model: evil }), asked: evil, evidence: evil, detail: evil, branch: evil, baseBranch: evil, commit: evil,
      criteria: [{ criterion: evil, status: "met", evidence: evil }],
    });
    expect(html).not.toMatch(/<img|<b>|\u202e|href="javascript/);
    const rows = renderToStaticMarkup(createElement(RunRows, { runs: { current: [], entries: [run({ title: evil, agentName: evil, stepTitle: evil })], next: null }, snapshot: SNAPSHOT, now: NOW }));
    expect(rows).not.toMatch(/<img|<b>|\u202e/);
  });
});

describe("the page", () => {
  const port: RunsPort = { list: async () => ({ ok: true, value: none() }), get: async () => ({ ok: false, message: "x" }) };
  const page = (filter: RunFilter, canAsk = false) => renderToStaticMarkup(createElement(RunsView, { snapshot: SNAPSHOT, access: { port, connected: true }, filter, canAsk, now: NOW }));

  it("offers giving work only to who may, and keeps a deleted agent in its filter", () => {
    expect(page({})).not.toContain("#/runs/new");
    expect(page({}, true)).toContain("#/runs/new");
    expect(page({ agentId: "gone" })).toContain('<option value="gone" selected="">Deleted agent</option>');
  });
});

describe("reading runs from the server", () => {
  const daemon = (answer: () => unknown) => {
    const calls: { method: string; params: unknown }[] = [];
    const connection = {
      call: async (method: string, params: unknown) => {
        calls.push({ method, params });
        const value = answer();
        if (value instanceof ControlFailure) throw new TermLoopControlError(value.message, value.code, undefined);
        return value;
      },
    } as unknown as ControlConnection;
    return { calls, runs: daemonRuns(() => ({ connection })) };
  };

  it("sends the filters and the page, and nothing that changes anything", async () => {
    const { calls, runs } = daemon(none);
    expect(await runs.list({ agentId: "a", projectId: "p", taskId: "t", result: "no" }, { limit: 50, cursor: "c" })).toEqual({ ok: true, value: none() });
    expect(calls.at(-1)).toEqual({ method: "agentRun.list", params: { teamAgentId: "a", projectId: "p", taskId: "t", result: "no", limit: 50, cursor: "c" } });
    expect(RUN_METHODS).toEqual(["agentRun.list", "agentRun.get"]);
  });

  it("says when the server is older or has no such run", async () => {
    expect(await daemon(() => new ControlFailure("methodNotFound", "x")).runs.list({}, { limit: 10 })).toMatchObject({ ok: false, message: expect.stringContaining("older version") });
    expect(await daemon(() => new ControlFailure("notFound", "x")).runs.get({ projectId: "p", kind: "fix", id: "x" })).toMatchObject({ ok: false, message: expect.stringContaining("no such run") });
    expect(await daemonRuns(() => null).list({}, { limit: 10 })).toMatchObject({ ok: false });
  });
});

describe("the fixture", () => {
  it("lists every result, pages, and answers a viewer the same", async () => {
    const runs = createFixtureTransport({ scenario: "viewer" }).runs!;
    const all = await runs.list({}, { limit: 100 });
    if (!all.ok) throw new Error(all.message);
    expect(new Set([...all.value.current, ...all.value.entries].map((value) => value.result))).toEqual(new Set(["running", "yes", "no", "waiting", "failed"]));
    const first = await runs.list({}, { limit: 3 });
    expect(first).toMatchObject({ ok: true, value: { nextCursor: "3" } });
    expect(await runs.list({}, { limit: 3, cursor: "3" })).toMatchObject({ ok: true, value: { current: [], entries: all.value.entries.slice(3, 6) } });
  });
});
