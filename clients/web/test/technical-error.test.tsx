// @vitest-environment jsdom
import type { PlaybookActionRunDto, PlaybookStepProgressDto } from "@termloop/contract/current";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { stepActionRuns } from "../src/renderer/model/action-model.js";
import { changeView, candidatesByTask } from "../src/renderer/model/change-model.js";
import { saidOf } from "../src/renderer/model/flow-words.js";
import { technicalErrorOf } from "../src/renderer/model/technical-error.js";
import { stepFacts } from "../src/renderer/model/workflow-facts.js";
import { proposalAttention } from "../src/renderer/model/workflow-proposal.js";
import { ProjectionStore } from "../src/renderer/state/projection-store.js";
import { routeHref, type Route } from "../src/renderer/state/route.js";
import type { TeamsProjectSnapshot } from "../src/renderer/state/teams-snapshot.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { createFixtureTransport } from "../src/renderer/transport/fixture/fixture-transport.js";
import { fixtureGitHubProposal } from "../src/renderer/transport/fixture/fixture-workflow.js";
import { App } from "../src/renderer/ui/App.js";

const NOW = Date.UTC(2026, 11, 23, 12, 0);
const SEARCH = demoSnapshot(NOW).projects.find((value) => value.project.id === "proj-search")!;
const TASK = "task-search-typos";
const STEP = "no-errors";

const view = (project: TeamsProjectSnapshot) => changeView(project.tasks.find((task) => task.id === TASK)!, project, candidatesByTask(project.pullRequestCandidates).get(TASK));
const withProgress = (change: Partial<PlaybookStepProgressDto>): TeamsProjectSnapshot => ({ ...SEARCH, runtime: { ...SEARCH.runtime!, steps: SEARCH.runtime!.steps.map((step) => step.milestoneId !== STEP ? step : { ...step, progress: step.progress.map((given) => given.taskId === TASK ? { ...given, ...change } : given) }) } });

describe("a technical error", () => {
  it("is no answer, whatever verdict comes with it, and says what is missing", () => {
    for (const verdict of ["waiting", "blocked"] as const) {
      const change = view(withProgress({ verdict }));
      expect(change.standings[0]).toMatchObject({ verdict: "waiting", error: { cause: "no access to New Relic" } });
      expect(change.attention!.label).toMatch(/^Technical error: New Relic is not connected/);
      expect(change.lines[1]).toMatchObject({ tone: "error", word: "Technical error" });
    }
    expect(view(withProgress({ verdict: "passed" })).steps.find((step) => step.milestoneId === STEP)!.error).toBeNull();
  });

  it("names the service of a missing tool, and else gives the message as its cause", () => {
    const progress = SEARCH.runtime!.steps.find((step) => step.milestoneId === STEP)!.progress.find((given) => given.taskId === TASK)!;
    const told = (needs?: string) => technicalErrorOf({ ...progress, technicalError: { message: "Claude\u202e stopped.", sinceEpochMs: 1, ...(needs ? { needs } : {}) } }, undefined);
    expect(told("mcp__claude_ai_Logs__query_logs")).toEqual({ message: "Claude stopped.", cause: "no access to Logs" });
    expect(told()).toEqual({ message: "Claude stopped.", cause: "Claude stopped." });
  });
});

describe("an agent that works on GitHub", () => {
  const run = (change: Partial<PlaybookActionRunDto>) => stepActionRuns("m", "t", { ...SEARCH, runtime: { ...SEARCH.runtime!, actionRuns: [{
    id: "r", taskId: "t", milestoneId: "m", milestoneTitle: "M", kind: "agent", answer: "yes", name: "Pick it", headCommit: "a".repeat(40), state: "done", createdAtEpochMs: NOW, ...change,
  }] } }, null)[0]!;

  it("links what it opened only to safe addresses", () => {
    expect(run({ pullRequests: [{ number: 5, url: "https://github.com/octo/search/pull/5" }, { number: 6, url: "javascript:alert(1)" }] }).pullRequests).toEqual([{ number: 5, url: "https://github.com/octo/search/pull/5" }, { number: 6, url: null }]);
    expect(run({}).pullRequests).toEqual([]);
  });

  it("warns before it may be done twice, and calls what a person stopped no error", () => {
    expect(run({ state: "unclear", reason: "timedOut" })).toMatchObject({ label: "Technical error", mayRepeat: true, repeatId: "r" });
    expect(run({ state: "failed", reason: "githubNotConnected" })).toMatchObject({ label: "Technical error", mayRepeat: false, repeatId: "r", reason: expect.stringContaining("not connected to GitHub") });
    expect(run({ state: "failed", reason: "cancelled" })).toMatchObject({ label: "Not done", error: false, repeatId: "r" });
  });

  it("is told in the details of its step", () => {
    const steps = SEARCH.playbook!.milestones;
    const index = steps.findIndex((step) => step.id === "merged-main");
    expect(stepFacts(steps, index, [])).toContainEqual({ label: "May use on yes", text: "the repository and GitHub" });
    expect(saidOf(steps, index, [])).toContain('Claude does "Bring it to the release branch" with the repository and GitHub;');
  });

  it("is pointed at before it is applied, also where the server does not", () => {
    const proposal = { ...fixtureGitHubProposal(SEARCH.playbook!), attention: [] };
    // One that is there already is no news.
    expect(proposalAttention(proposal, SEARCH.playbook)).toMatchObject([{ kind: "outsideAction", repository: true, actionName: "Approve and tell the team" }]);
  });
});

describe("in the dashboard", () => {
  let host: HTMLElement;
  let root: Root;
  let store: ProjectionStore;
  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    host = document.body.appendChild(document.createElement("div"));
    root = createRoot(host);
  });
  afterEach(async () => {
    await act(async () => root.unmount());
    store.stop();
    host.remove();
    window.location.hash = "";
  });
  const wait = (ms: number) => act(async () => { await new Promise((resolve) => setTimeout(resolve, ms)); });
  const open = async (scenario: "admin" | "viewer", route: Route) => {
    store = new ProjectionStore(createFixtureTransport({ scenario, latencyMs: 0 }));
    window.location.hash = routeHref(route);
    store.start();
    await act(async () => root.render(createElement(App, { source: store })));
    await wait(20);
  };
  const tries = () => [...host.querySelectorAll("button")].filter((button) => button.textContent === "Try again");
  const change = { view: "change", projectId: "proj-search", taskId: TASK } as const;

  it("has the step asked again from the change's page", async () => {
    await open("admin", change);
    const step = () => host.querySelector(".path-step.current")!;
    expect(step().textContent).toContain("Technical error: New Relic is not connected");
    await act(async () => step().querySelector<HTMLElement>(".step-error button")!.click());
    await wait(250);
    expect(step().textContent).not.toContain("Technical error");
  });

  it("shows a viewer the same without the button", async () => {
    await open("viewer", change);
    expect(host.querySelector(".step-error")!.textContent).toContain("Technical error:");
    expect(tries()).toHaveLength(0);
  });

  it("offers it in the list too", async () => {
    await open("admin", { view: "board", projectId: "proj-search", attentionOnly: false, layout: "list" });
    expect(tries()).toHaveLength(1);
    await act(async () => tries()[0]!.click());
    await wait(250);
    expect(tries()).toHaveLength(0);
  });
});
