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
    { view: "projectSettings", projectId: "proj payments/ü" },
    { view: "workflow", projectId: "proj payments/ü" },
    { view: "change", projectId: "proj-payments", taskId: "task/with?odd#chars" },
  ])("round-trips %j", (route) => {
    expect(parseRoute(routeHref(route))).toEqual(route);
  });

  it("falls back to the overview for unknown or malformed links", () => {
    expect(parseRoute("")).toEqual({ view: "overview" });
    expect(parseRoute("#/nope")).toEqual({ view: "overview" });
    expect(parseRoute("#/projects/%E0%A4%A")).toEqual({ view: "overview" });
  });

  it("falls back to the board for an unknown sub-path", () => {
    expect(parseRoute("#/projects/p1/whatever")).toEqual({ view: "board", projectId: "p1", attentionOnly: false });
  });
});
