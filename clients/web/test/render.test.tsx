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

  it("shows where a change is, in order of arrival, with its furthest branch", () => {
    const secret = findChange(snapshot, "proj-payments", "task-secret")!;
    const markup = renderToStaticMarkup(createElement(ChangeDetailView, { change: secret, now: NOW }));
    expect(markup).toContain("Where this change is");
    expect(markup.indexOf("</span> development<")).toBeGreaterThan(-1);
    expect(markup.indexOf("</span> development<")).toBeLessThan(markup.indexOf("</span> master<"));
    expect(markup).toContain("#381 <span class=\"carrier\">(its own pull request)</span>");
    expect(markup).toContain("#386 <span class=\"carrier\">(a promotion pull request)</span>");
    expect(markup).toMatch(/<dt>Furthest branch<\/dt><dd class="mono wrap">master<\/dd>/);
    const refunds = findChange(snapshot, "proj-payments", "task-refunds")!;
    const empty = renderToStaticMarkup(createElement(ChangeDetailView, { change: refunds, now: NOW }));
    expect(empty).toContain("Not on any tracked branch yet");
    expect(empty).toMatch(/<dt>Furthest branch<\/dt><dd class="quiet">none yet<\/dd>/);
  });
});

describe("a pull request closed without merging", () => {
  const payments = snapshot.projects.find((value) => value.project.id === "proj-payments")!;
  const LABEL = "Closed without merging";

  it("reads as text and icon on the card, in the list row and in the attention filter", () => {
    const board = renderToStaticMarkup(createElement(BoardView, { board: projectBoard(payments), attentionOnly: true, now: NOW }));
    expect(board).toContain("Charge cross-border fees per transaction");
    expect(board).toContain(`tone-closedUnmerged`);
    expect(board).toContain(`<svg width="14" height="14" viewBox="0 0 14 14" aria-hidden="true" focusable="false" class="status-icon tone-closedUnmerged">`);
    expect(board).toMatch(new RegExp(`tone-closedUnmerged.*?</svg>${LABEL}</span>`));
    const list = renderToStaticMarkup(createElement(BoardView, { board: projectBoard(payments), attentionOnly: true, layout: "list", now: NOW }));
    expect(list).toContain(`title="${LABEL}"`);
    expect(list).toContain("Pull request closed without merging");
  });

  it("leads the overview's needs-a-person list", () => {
    const markup = renderToStaticMarkup(createElement(OverviewView, { overview: overview(snapshot), now: NOW }));
    const first = markup.indexOf("Charge cross-border fees per transaction");
    expect(first).toBeGreaterThan(-1);
    expect(first).toBeLessThan(markup.indexOf("Retry webhook delivery with jitter"));
  });

  it("shows in the change detail headline and properties, and says nothing landed", () => {
    const fees = findChange(snapshot, "proj-payments", "task-fees")!;
    const markup = renderToStaticMarkup(createElement(ChangeDetailView, { change: fees, now: NOW }));
    expect(markup).toMatch(/<header class="detail-head">.*Pull request closed without merging/);
    expect(markup).toMatch(new RegExp(`<dt>Status</dt><dd><span class="status-chip status-closedUnmerged asks">.*?</svg>${LABEL}</span>`));
    expect(markup).toContain("closed without merging, so nothing landed");
  });
});

describe("a change's second pull request", () => {
  const page = (taskId: string, value = snapshot) => renderToStaticMarkup(createElement(ChangeDetailView, { change: findChange(value, "proj-billing", taskId)!, now: NOW }));

  it("shows its number, state, match and what an agent found", () => {
    const markup = page("task-credit");
    expect(markup).toContain('href="https://github.com/acme/billing/pull/318"');
    expect(markup).toContain("Only the ticket is the same");
    expect(markup).toContain("No, work is missing");
    expect(markup).toContain("Its test CreditPriceTest is missing");
    expect(markup).toContain("Add the missing work to #318");
  });

  it("says what a person has to do, and nothing when there is nothing to do", () => {
    expect(page("task-iban")).toContain("Compare the two pull requests yourself.");
    expect(page("task-reminder")).toContain("Taken back by #329");
    expect(page("task-reminder")).toContain("Open a new pull request to master.");
    for (const done of ["task-vat", "task-export"]) expect(page(done)).not.toContain("later-pull-todo");
    expect(page("task-export")).toContain("its own later pull request");
    expect(page("task-dunning")).not.toContain("later-heading");
  });

  it("renders the evidence and the link as untrusted", () => {
    const hostile = { ...snapshot, projects: snapshot.projects.map((project) => ({ ...project, tasks: project.tasks.map((task) => task.id !== "task-credit" ? task : {
      ...task, change_pull_requests: task.change_pull_requests!.map((pull) => ({ ...pull, url: "javascript:alert(1)", comparison: { ...pull.comparison!, evidence: "<img src=x> \u202e [a](https://evil.test)" } })),
    }) })) };
    const markup = page("task-credit", hostile);
    expect(markup).toContain("&lt;img src=x&gt;");
    expect(markup).not.toMatch(/<img|javascript:|\u202e|href="https:\/\/evil/);
  });
});
