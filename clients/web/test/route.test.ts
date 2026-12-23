import { describe, expect, it } from "vitest";
import { parseRoute, routeHref, type Route } from "../src/renderer/state/route.js";

describe("routes", () => {
  it.each<Route>([
    { view: "overview" },
    { view: "github" },
    { view: "work" },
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
});
