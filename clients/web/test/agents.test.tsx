// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import type { AgentRunDto } from "@termloop/contract/current";
import type { RunsPort } from "../src/renderer/state/runs.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { activityOf, AgentsView, sortedAgents, type AgentActivity } from "../src/renderer/ui/Agents.js";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
const NOW = Date.UTC(2026, 11, 22, 12, 0);
const HOUR = 3_600_000;
const AGENTS = demoSnapshot(NOW).teamAgents!.agents;
const run = (id: string, result: AgentRunDto["result"], atEpochMs: number, finishedAtEpochMs?: number): AgentRunDto => ({ id, kind: "check", projectId: "p", result, outcome: "running", atEpochMs, ...(finishedAtEpochMs ? { finishedAtEpochMs } : {}) });

afterEach(() => { document.body.innerHTML = ""; });

describe("the agents table", () => {
  it("tells what an agent does now and when it last did something", () => {
    expect(activityOf({ current: [], entries: [], total: 0 })).toEqual({ state: "idle", lastAtEpochMs: null, runs: 0 });
    expect(activityOf({ current: [run("a", "waiting", 5)], entries: [run("b", "yes", 1, 9)], total: 2 })).toEqual({ state: "queued", lastAtEpochMs: 9, runs: 2 });
    // A server that does not count leaves the number out.
    expect(activityOf({ current: [run("a", "waiting", 5), run("c", "running", 7)], entries: [] })).toEqual({ state: "working", lastAtEpochMs: 7, runs: null });
  });

  it("sorts by name, last activity and runs, those without either last", () => {
    const known = new Map<string, AgentActivity>([[AGENTS[1]!.id, { state: "idle", lastAtEpochMs: 5, runs: 9 }], [AGENTS[2]!.id, { state: "idle", lastAtEpochMs: 8, runs: 1 }]]);
    expect(sortedAgents(AGENTS, known, "last").slice(0, 2)).toEqual([AGENTS[2], AGENTS[1]]);
    expect(sortedAgents(AGENTS, known, "runs").slice(0, 2)).toEqual([AGENTS[1], AGENTS[2]]);
    const names = sortedAgents(AGENTS, known, "name").map((agent) => agent.name);
    expect(names).toEqual([...names].sort());
  });

  it("asks for each agent once, fills the row and finds one by name", async () => {
    const asked: string[] = [];
    const port: RunsPort = {
      list: async (filter, page) => {
        asked.push(`${filter.agentId}:${page.limit}`);
        return filter.agentId === "pr-reviewer" ? { ok: true, value: { current: [run("a", "running", NOW - HOUR)], entries: [], total: 41 } } : { ok: false, message: "No answer" };
      },
      get: async () => ({ ok: false, message: "" }),
    };
    const host = document.body.appendChild(document.createElement("div"));
    const root = createRoot(host);
    await act(async () => root.render(createElement(AgentsView, { agents: AGENTS, runs: { port, connected: true }, changed: 1, now: NOW, askHref: null })));
    expect(asked.sort()).toEqual(AGENTS.map((agent) => `${agent.id}:1`).sort());
    const rows = () => [...host.querySelectorAll("tbody tr")].map((row) => row.textContent ?? "");
    expect(rows()[0]).toMatch(/^PR Reviewer.*Working.*Run commands.*1h ago41$/);
    // What could not be read is not told as "never".
    expect(rows()[1]).toMatch(/——$/);

    const search = host.querySelector<HTMLInputElement>("input[type=search]")!;
    const type = (value: string) => act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(search, value);
      search.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await type("fixer");
    expect(rows()).toHaveLength(1);
    await type("nobody");
    expect(host.textContent).toContain("No agent matches");
    await act(async () => root.unmount());
  });
});
