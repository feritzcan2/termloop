import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { findChange, overview, projectBoard } from "../src/renderer/model/board-model.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { BoardView } from "../src/renderer/ui/Board.js";
import { ChangeDetailView } from "../src/renderer/ui/ChangeDetail.js";
import { OverviewView } from "../src/renderer/ui/Overview.js";

const NOW = Date.UTC(2026, 11, 21, 12, 0);
const snapshot = demoSnapshot(NOW);
const storefront = snapshot.projects.find((value) => value.project.id === "proj-storefront")!;

function hrefs(markup: string): string[] {
  return [...markup.matchAll(/href="([^"]*)"/g)].map((match) => match[1] ?? "");
}

describe("untrusted text in rendered views", () => {
  const change = findChange(snapshot, "proj-storefront", "task-xss")!;
  const detail = renderToStaticMarkup(createElement(ChangeDetailView, { change, now: NOW }));
  const board = renderToStaticMarkup(createElement(BoardView, { board: projectBoard(storefront), attentionOnly: false, now: NOW }));
  const list = renderToStaticMarkup(createElement(BoardView, { board: projectBoard(storefront), attentionOnly: false, layout: "list", now: NOW }));

  it("renders markup in titles, branches and evidence as escaped text", () => {
    for (const markup of [detail, board, list]) {
      expect(markup).not.toMatch(/<img/i);
      expect(markup).not.toMatch(/<script/i);
      expect(markup).toContain("&lt;img src=x onerror=alert(1)&gt;");
    }
    expect(detail).not.toMatch(/<b>/);
    expect(detail).toContain("&lt;b&gt;not bold&lt;/b&gt;");
  });

  it("links only to https URLs or in-app hash routes", () => {
    for (const markup of [detail, board, list]) {
      const links = hrefs(markup);
      expect(links.length).toBeGreaterThan(0);
      for (const href of links) expect(href.startsWith("https://") || href.startsWith("#/")).toBe(true);
    }
  });

  it("strips bidi overrides from the pull request title", () => {
    expect(detail).not.toContain("\u202E");
  });

  it("opens external links without an opener", () => {
    expect(board).toMatch(/target="_blank" rel="noopener noreferrer nofollow"/);
  });
});

describe("views render the fixture", () => {
  it("shows the overview with the needs-a-person list and every Project", () => {
    const markup = renderToStaticMarkup(createElement(OverviewView, { overview: overview(snapshot), now: NOW }));
    expect(markup).toContain("Needs a person");
    for (const project of snapshot.projects) expect(markup).toContain(project.project.name);
    expect(markup).toContain("Move checkout to the new cart service");
  });

  it("filters the board to changes needing a person", () => {
    const markup = renderToStaticMarkup(createElement(BoardView, { board: projectBoard(storefront), attentionOnly: true, now: NOW }));
    expect(markup).toContain("Move checkout to the new cart service");
    expect(markup).not.toContain("Lazy-load hero images");
  });

  it("shows the list layout grouped by step, keeping the filter and layout in its links", () => {
    const markup = renderToStaticMarkup(createElement(BoardView, { board: projectBoard(storefront), attentionOnly: true, layout: "list", now: NOW }));
    expect(markup).toContain("Move checkout to the new cart service");
    expect(markup).not.toContain("Lazy-load hero images");
    expect(markup).toContain('href="#/projects/proj-storefront?list"');
    expect(markup).toContain('href="#/projects/proj-storefront?attention"');
    expect(markup).toMatch(/aria-current="true"[^>]*>.*List/);
  });

  it("shows the empty state for a Project without changes", () => {
    const infra = snapshot.projects.find((value) => value.project.id === "proj-infra")!;
    const markup = renderToStaticMarkup(createElement(BoardView, { board: projectBoard(infra), attentionOnly: false, now: NOW }));
    expect(markup).toContain("No open changes");
  });

  it("shows landings, and says when the server does not report them", () => {
    const secret = findChange(snapshot, "proj-payments", "task-secret")!;
    expect(renderToStaticMarkup(createElement(ChangeDetailView, { change: secret, now: NOW }))).toContain(">master<");
    const push = findChange(snapshot, "proj-mobile", "task-push")!;
    expect(renderToStaticMarkup(createElement(ChangeDetailView, { change: push, now: NOW }))).toContain("does not report which branches");
  });
});
