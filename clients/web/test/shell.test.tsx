import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { overview } from "../src/renderer/model/board-model.js";
import { nextActor } from "../src/renderer/model/next-actor.js";
import type { ProjectionState } from "../src/renderer/state/projection-store.js";
import { routeHref, type Route } from "../src/renderer/state/route.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { areaOf, Shell, type ShellOffers } from "../src/renderer/ui/Shell.js";

const SNAPSHOT = demoSnapshot(Date.UTC(2026, 11, 22, 12, 0));
const PROJECT = SNAPSHOT.projects[0]!.project.id;
const STATE: ProjectionState = { phase: "live", snapshot: SNAPSHOT, message: null, retrying: false, identity: { kind: "unreported" } };
const NO_OFFERS: ShellOffers = { addProject: false, addAgent: false };

function shell(route: Route, offers: ShellOffers = NO_OFFERS): string {
  return renderToStaticMarkup(createElement(Shell, { state: STATE, route, account: undefined, offers, children: null }));
}

describe("the shell", () => {
  it("opens the area a page belongs to and marks that page", () => {
    const places: readonly [Route, string][] = [
      [{ view: "overview" }, "work"],
      [{ view: "board", projectId: PROJECT, attentionOnly: false }, "work"],
      [{ view: "work" }, "work"],
      [{ view: "workflow", projectId: PROJECT }, "flow"],
      [{ view: "teamRuntimes" }, "team"],
      [{ view: "projectSettings", projectId: PROJECT }, "settings"],
      [{ view: "github" }, "settings"],
    ];
    for (const [route, area] of places) {
      expect(areaOf(route)).toBe(area);
      const html = shell(route);
      expect(html).toContain(`href="${routeHref(route)}" aria-current="page"`);
      expect(html.match(/aria-current="true"/g)).toHaveLength(1);
    }
  });

  it("offers adding a Project or an agent only to those who may", () => {
    const project = `href="${routeHref({ view: "addProject" })}"`;
    const agent = `href="${routeHref({ view: "workflow", projectId: PROJECT, ask: "new-agent" })}"`;
    expect(shell({ view: "overview" })).not.toContain(project);
    expect(shell({ view: "teamAgents" })).not.toContain(agent);
    const offers = { addProject: true, addAgent: true };
    expect(shell({ view: "overview" }, offers)).toContain(project);
    expect(shell({ view: "teamAgents" }, offers)).toContain(agent);
  });
});

describe("who acts next", () => {
  it("names a person for every change that needs one", () => {
    const { needsPerson } = overview(SNAPSHOT);
    expect(needsPerson.length).toBeGreaterThan(0);
    for (const change of needsPerson) expect(nextActor(change)).toEqual({ kind: "person", label: change.attention!.label });
  });

  it("is nobody once a change is closed", () => {
    expect(nextActor({ ...overview(SNAPSHOT).needsPerson[0]!, closed: true })).toBeNull();
  });
});
