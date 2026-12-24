import { describe, expect, it } from "vitest";
import { parseRoute, routeHref, type Route } from "../src/renderer/state/route.js";

describe("routes", () => {
  it.each<Route>([
    { view: "overview" },
    { view: "github" },
    { view: "slack" },
    { view: "requests", projectId: "proj payments/ü" },
    { view: "request", projectId: "p/1", requestId: "req ü/1?" },
    { view: "newWork" },
    { view: "runs", filter: {} },
    { view: "runs", filter: { agentId: "agent/ü&x", projectId: "p 1", taskId: "task=1?", result: "waiting" } },
    { view: "run", run: { projectId: "p/1", kind: "action", id: "run ü/1" } },
    { view: "board", projectId: "proj-payments", attentionOnly: false },
    { view: "board", projectId: "proj payments/ü", attentionOnly: true },
    { view: "board", projectId: "p1", attentionOnly: false, layout: "list" },
    { view: "board", projectId: "p1", attentionOnly: true, layout: "list" },
    { view: "board", projectId: "p1", attentionOnly: false, layout: "list", step: "in dev/ü&attention" },
    { view: "projectSettings", projectId: "proj payments/ü" },
    { view: "workflow", projectId: "proj payments/ü" },
    { view: "workflow", projectId: "p1", ask: "new-agent" },
    { view: "workflow", projectId: "p1", ask: { kind: "teamAgent", id: "agent/ü:1&x" } },
    { view: "change", projectId: "proj-payments", taskId: "task/with?odd#chars" },
  ])("round-trips %j", (route) => {
    expect(parseRoute(routeHref(route))).toEqual(route);
  });

  it("falls back to the overview for unknown or malformed links", () => {
    expect(parseRoute("")).toEqual({ view: "overview" });
    expect(parseRoute("#/nope")).toEqual({ view: "overview" });
    expect(parseRoute("#/projects/%E0%A4%A")).toEqual({ view: "overview" });
  });

  it("asks about nothing it does not know", () => {
    for (const query of ["ask=", "ask=step:", "ask=secret:x", "ask=job:x", "ask=step:%E0%A4%A"]) expect(parseRoute(`#/projects/p1/workflow?${query}`)).toEqual({ view: "workflow", projectId: "p1" });
  });

  it("falls back to the board for an unknown sub-path", () => {
    expect(parseRoute("#/projects/p1/whatever")).toEqual({ view: "board", projectId: "p1", attentionOnly: false });
  });

  it.each<[string, Route, string]>([
    ["#/work", { view: "runs", filter: {} }, "#/runs"],
    ["#/team", { view: "teamAgents" }, "#/agents"],
    ["#/team/agents", { view: "teamAgents" }, "#/agents"],
    ["#/team/agents/pr-reviewer", { view: "teamAgent", agentId: "pr-reviewer" }, "#/agents/pr-reviewer"],
    ["#/team/tools", { view: "teamTools" }, "#/tools"],
    ["#/team/members", { view: "teamMembers" }, "#/members"],
    ["#/team/runtimes", { view: "teamRuntimes" }, "#/runtimes"],
    // These never moved.
    ["#/", { view: "overview" }, "#/"],
    ["#/github", { view: "github" }, "#/github"],
    ["#/health", { view: "health" }, "#/health"],
    ["#/docker", { view: "docker" }, "#/docker"],
    ["#/add-project", { view: "addProject" }, "#/add-project"],
    ["#/projects/p1", { view: "board", projectId: "p1", attentionOnly: false }, "#/projects/p1"],
    ["#/projects/p1/settings", { view: "projectSettings", projectId: "p1" }, "#/projects/p1/settings"],
    ["#/projects/p1/developers", { view: "developers", projectId: "p1" }, "#/projects/p1/developers"],
    ["#/projects/p1/workflow", { view: "workflow", projectId: "p1" }, "#/projects/p1/workflow"],
    ["#/projects/p1/changes/t1", { view: "change", projectId: "p1", taskId: "t1" }, "#/projects/p1/changes/t1"],
  ])("still opens the old link %s", (old, route, link) => {
    expect(parseRoute(old)).toEqual(route);
    expect(routeHref(route)).toBe(link);
  });

  it("leaves out a filter it does not know and shows every run for a broken link", () => {
    expect(parseRoute("#/runs?result=maybe&agent=%E0%A4%A&color=red")).toEqual({ view: "runs", filter: {} });
    for (const hash of ["#/runs/p1", "#/runs/p1/secret/x", "#/runs/p1/check", "#/runs/p1/check/a/b"]) expect(parseRoute(hash)).toEqual({ view: "runs", filter: {} });
  });
});
