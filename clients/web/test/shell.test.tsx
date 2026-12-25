import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { overview } from "../src/renderer/model/board-model.js";
import { nextActor } from "../src/renderer/model/next-actor.js";
import type { ProjectionState } from "../src/renderer/state/projection-store.js";
import { parseRoute, type Route } from "../src/renderer/state/route.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { PageHead } from "../src/renderer/ui/parts.js";
import { Shell } from "../src/renderer/ui/Shell.js";

const SNAPSHOT = demoSnapshot(Date.UTC(2026, 11, 22, 12, 0));
const PROJECT = "proj-catalog";
const STATE: ProjectionState = { phase: "live", snapshot: SNAPSHOT, message: null, retrying: false, identity: { kind: "unreported" } };

function shell(route: Route, projectId: string | null): string {
  return renderToStaticMarkup(createElement(Shell, { state: STATE, route, projectId, account: undefined, canAddProject: false, children: null }));
}
const labels = (html: string) => [...html.matchAll(/class="nav-item"[^>]*><svg.*?<\/svg><span class="nav-label">([^<]+)/g)].map(([, label]) => label);
const marked = (html: string) => [...html.matchAll(/aria-current="(\w+)"><svg.*?<\/svg><span class="nav-label">([^<]+)/g)].map(([, how, label]) => [how, label]);

describe("the menu", () => {
  it("lists one Project's pages, or what there is for all, above the server's", () => {
    expect(labels(shell({ view: "workflow", projectId: PROJECT }, PROJECT))).toEqual(["Changes", "Requests", "Workflow", "Developers", "Runs", "Project settings", "Agents", "Server"]);
    expect(labels(shell({ view: "overview" }, null))).toEqual(["Overview", "Runs", "Agents", "Server"]);
  });

  it("shows the server's pages as tabs of one, Docker only once it is known", () => {
    const tabs = (route: Route, docker?: string | null) => renderToStaticMarkup(createElement(Shell, { state: STATE, route, projectId: null, account: undefined, docker, canAddProject: false, children: createElement(PageHead, { crumbs: [{ label: "Name" }] }) })).split('<nav class="tabs"')[1];
    const names = (html: string) => [...html.matchAll(/href="(#\/\w+)"/g)].map(([, href]) => href);
    expect(names(tabs({ view: "slack" })!)).toEqual(["#/github", "#/slack", "#/members", "#/health"]);
    expect(tabs({ view: "slack" })).toContain('href="#/slack" aria-current="page"');
    expect(names(tabs({ view: "health" }, null)!)).toContain("#/docker");
    expect(tabs({ view: "teamAgents" }, null)).toBeUndefined();
  });

  it("shows the passwords for packages only where they can be seen", () => {
    const html = (packages: boolean) => renderToStaticMarkup(createElement(Shell, { state: STATE, route: { view: "packages" }, projectId: null, account: undefined, packages, canAddProject: false, children: createElement(PageHead, { crumbs: [{ label: "Packages" }] }) }));
    expect(html(true)).toContain('href="#/packages" aria-current="page"');
    expect(html(false)).not.toContain("#/packages");
  });

  it("leads from Server to what is wrong there", () => {
    const at = (docker: string | null) => renderToStaticMarkup(createElement(Shell, { state: STATE, route: { view: "overview" }, projectId: null, account: undefined, docker, canAddProject: false, children: null }));
    expect(at(null)).toMatch(/href="#\/github"><svg.*?Server<\/span><\/a>/);
    expect(at("Docker is too small")).toMatch(/href="#\/docker"><svg.*?Server<\/span>.*?Docker is too small/);
  });

  it.each<[string, string | null, string[] | null]>([
    ["#/", null, ["page", "Overview"]],
    [`#/projects/${PROJECT}`, PROJECT, ["page", "Changes"]],
    [`#/projects/${PROJECT}?attention&list&step=works`, PROJECT, ["page", "Changes"]],
    [`#/projects/${PROJECT}/changes/task-1`, PROJECT, ["true", "Changes"]],
    [`#/projects/${PROJECT}/workflow?change=task-1`, PROJECT, ["page", "Workflow"]],
    [`#/projects/${PROJECT}/developers`, PROJECT, ["page", "Developers"]],
    [`#/projects/${PROJECT}/requests`, PROJECT, ["page", "Requests"]],
    [`#/projects/${PROJECT}/requests/r1`, PROJECT, ["true", "Requests"]],
    [`#/projects/${PROJECT}/settings`, PROJECT, ["page", "Project settings"]],
    ["#/runs", null, ["page", "Runs"]],
    ["#/work", null, ["page", "Runs"]],
    [`#/runs?project=${PROJECT}&result=running`, PROJECT, ["page", "Runs"]],
    [`#/runs/${PROJECT}/check/r1`, PROJECT, ["true", "Runs"]],
    ["#/runs/new", PROJECT, ["true", "Runs"]],
    ["#/agents", PROJECT, ["page", "Agents"]],
    ["#/team", null, ["page", "Agents"]],
    ["#/team/agents/pr-reviewer", null, ["true", "Agents"]],
    ["#/tools", null, ["true", "Agents"]],
    ["#/team/runtimes", null, ["true", "Agents"]],
    ["#/github", null, ["page", "Server"]],
    ["#/slack", null, ["page", "Server"]],
    ["#/packages", null, ["page", "Server"]],
    ["#/team/members", null, ["page", "Server"]],
    ["#/add-project", null, null],
  ])("marks where %s belongs", (hash, projectId, row) => {
    expect(marked(shell(parseRoute(hash), projectId))).toEqual(row ? [row] : []);
  });

  it("says what its numbers count", () => {
    const html = shell({ view: "board", projectId: PROJECT, attentionOnly: false }, PROJECT);
    const project = overview(SNAPSHOT).projects.find((value) => value.projectId === PROJECT)!;
    expect(html).toContain(`, ${project.changeCount} open</span>`);
    expect(html).toContain(`: ${project.attentionCount} needs a person</span>`);
    expect(html).toContain(", 11 opened a pull request</span>");
    expect(shell({ view: "overview" }, null)).toContain(`, ${overview(SNAPSHOT).needsPerson.length} need a person</span>`);
    // Everyone's pull requests are worked on there, so nobody is listed.
    expect(shell({ view: "board", projectId: "proj-orders", attentionOnly: false }, "proj-orders")).not.toContain("opened a pull request");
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
