// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { validateMethodResult, type WorkflowAssistantDto } from "@termloop/contract/current";
import { findChange } from "../src/renderer/model/board-model.js";
import { NOT_FOLLOWED } from "../src/renderer/model/change-lines.js";
import { decisionChoices, planDecision } from "../src/renderer/model/decision-plan.js";
import { changeAnswer, changesCounted, namedChange, changeNote, countedParts, needsYou, lineCounts } from "../src/renderer/model/line-changes.js";
import { projectChanges, type ChangeView } from "../src/renderer/model/change-model.js";
import { workflowLines } from "../src/renderer/model/workflow-lines.js";
import { proposedFlow } from "../src/renderer/model/workflow-proposal.js";
import { ProjectionStore } from "../src/renderer/state/projection-store.js";
import { parseRoute, routeHref } from "../src/renderer/state/route.js";
import type { TeamsProjectSnapshot, TeamsSnapshot } from "../src/renderer/state/teams-snapshot.js";
import type { WorkflowPort } from "../src/renderer/state/workflow.js";
import { milestone } from "../src/renderer/transport/fixture/fixture-builders.js";
import { demoSnapshot, FIXTURE_ADMIN } from "../src/renderer/transport/fixture/fixture-data.js";
import { applyFixtureDecision } from "../src/renderer/transport/fixture/fixture-decide.js";
import { createFixtureTransport } from "../src/renderer/transport/fixture/fixture-transport.js";
import { fixtureLinesProposal, fixtureProposal, fixtureWorkflow } from "../src/renderer/transport/fixture/fixture-workflow.js";
import { App } from "../src/renderer/ui/App.js";
import { WorkflowView } from "../src/renderer/ui/Workflow.js";

const NOW = Date.UTC(2026, 11, 22, 12, 0);
const SNAPSHOT = demoSnapshot(NOW);
const project = (id: string, from: TeamsSnapshot = SNAPSHOT) => from.projects.find((value) => value.project.id === id)!;
const ORDERS = project("proj-orders");
const change = (taskId: string, from: TeamsProjectSnapshot = ORDERS): ChangeView => findChange({ ...SNAPSHOT, projects: [from] }, from.project.id, taskId)!;
const words = (value: ChangeView) => value.lines.map((line) => [line.line.short, line.word]);
const on = (id: string, baseBranch: string) => milestone({ id, title: id, check: { kind: "changeReachedBranch", baseBranch } });
const step = (id: string) => milestone({ id, title: id });
const path = { kind: null, tracked: ["development", "master"] };

/** The same Project as a server that knows no lines reports it. */
function older({ runtime, ...rest }: TeamsProjectSnapshot): TeamsProjectSnapshot {
  const { taskLines: _unknown, ...known } = runtime!;
  return { ...rest, runtime: known };
}

describe("the lines of a workflow", () => {
  const shape = (...steps: ReturnType<typeof step>[]) => workflowLines(steps, path).map((line) => [line.name, line.detail, line.start, line.first, line.end]);

  it("begin at the pull request and at each branch a step waits for", () => {
    expect(shape(step("a"), on("dev", "development"), step("b"), step("c"), on("live", "master"))).toEqual([
      ["PR opened", "to development", null, 0, 1], ["Merged to development", "", "dev", 1, 4], ["On master", "merged or picked", "live", 4, 5],
    ]);
    // Nothing to do for an open pull request: it has no line.
    expect(shape(on("dev", "development"), step("b"))).toEqual([["Merged to development", "", "dev", 0, 2]]);
    expect(shape()).toEqual([]);
  });

  it("do not begin at another check, and not at a step a proposal removes", () => {
    const merged = milestone({ id: "merged", title: "merged", check: { kind: "pullRequestMerged", baseBranch: "development" } });
    expect(shape(step("a"), merged, step("b"))).toHaveLength(1);
    expect(workflowLines([step("a"), on("dev", "development"), step("b")], path, new Set(["dev"]))).toHaveLength(1);
  });
});

/** The agent of one step has no access to a service it needs. */
const waiting = change("task-orders-refund").standings[0]!.milestoneId;
const unreachable: TeamsProjectSnapshot = { ...ORDERS, runtime: { ...ORDERS.runtime!, actionRuns: [], steps: ORDERS.runtime!.steps.map((value) => value.milestoneId !== waiting ? value : {
  ...value, progress: value.progress.map((given) => given.taskId === "task-orders-refund" ? { ...given, verdict: "blocked" as const, waitingOn: { kind: "connector" as const, reference: "newrelic" } } : given),
}) } };

describe("one change on every line", () => {
  it("has a state on each, however the others stand", () => {
    // Merged although the review said no: both are told.
    expect(words(change("task-orders-limit"))).toEqual([["PR", "Merged without a yes"], ["development", "Running now"], ["master", "Has not happened yet"]]);
    expect(changeNote(change("task-orders-limit"))).toBe('Merged although "PR review" said no.');
    // People decided, so nobody waits for it.
    expect(needsYou(change("task-orders-limit"))).toBe(false);
    expect(change("task-orders-limit")).toMatchObject({ attention: null, position: { milestoneId: "works-dev" } });
    // On master while development still says no.
    expect(words(change("task-orders-refund")).map(([, word]) => word)).toEqual(["Finished", expect.stringMatching(/no/), "Reached"]);
    expect(words(change("task-orders-index")).map(([, word]) => word)).toEqual(["Finished", "Finished", "Reached"]);
    expect(words(change("task-orders-currency"))[1]).toEqual(["development", NOT_FOLLOWED]);
    expect(NOT_FOLLOWED).toBe("Reached before this was turned on, not checked");
    expect(words(change("task-orders-note"))[0]).toEqual(["PR", "Answered no, being fixed"]);
  });

  it("is what the server reports, and the contract knows it", () => {
    for (const { runtime } of SNAPSHOT.projects) if (runtime) expect(validateMethodResult("playbook.runtime", runtime)).toBe(true);
  });

  it("falls back to its one position where the server reports no lines", () => {
    const old = older(ORDERS);
    for (const task of old.tasks) expect(change(task.id, old).lines).toHaveLength(3);
    expect(words(change("task-orders-export", old))[0]).toEqual(["PR", "Running now"]);
    expect(words(change("task-orders-index", old)).map(([, word]) => word)).toEqual(["Finished", "Finished", "Reached"]);
  });

  it("is told line by line in a chain too, from where it stands", () => {
    const billing = project("proj-billing");
    const live = projectChanges(billing).filter((value) => value.position.kind === "done" || value.lines[1]!.state !== "notStarted");
    expect(live.length).toBeGreaterThan(0);
    // Nothing on a later line begins before the earlier one is through.
    for (const value of live) expect(value.lines[0]!.state).toBe("done");
  });

  it("counts for all changes at each step and each line", () => {
    const { steps, reached } = lineCounts(projectChanges(ORDERS));
    expect(reached).toEqual([6, 4, 2]);
    expect(steps.get("pr-review")).toEqual({ passed: 4, no: 0, needs: 0, unchecked: 0, fixing: 0, waiting: 0, checking: 1, merged: 1 });
    expect(steps.get("release-note")).toEqual({ passed: 3, no: 0, needs: 0, unchecked: 0, fixing: 1, waiting: 0, checking: 0, merged: 0 });
  });

  it("tells a check that could not be made from a no", () => {
    const counts = lineCounts(projectChanges(unreachable)).steps.get(waiting)!;
    expect(counts).toMatchObject({ no: 0, unchecked: 1, cause: "no access to New Relic" });
    expect(countedParts(counts)).toContainEqual({ key: "unchecked", count: 1, word: "technical error", tone: "error" });
    expect(changesCounted(projectChanges(unreachable), waiting, "unchecked", { kind: null }).map(({ taskId }) => taskId)).toEqual(["task-orders-refund"]);
    const answer = changeAnswer(change("task-orders-refund", unreachable), waiting, undefined);
    expect(answer.parts).toEqual([{ text: "Technical error: no access to New Relic", tone: "error" }]);
  });

  it("counts what came of each side action", () => {
    const { actions } = lineCounts(projectChanges(ORDERS));
    expect([...actions.values()].map((parts) => parts.map((part) => part.text).join(", "))).toEqual(expect.arrayContaining(["3 sent, 1 technical error", "1 done"]));
  });

  it("names the changes behind every number, as many as it counts", () => {
    const changes = projectChanges(ORDERS);
    for (const [stepId, counts] of lineCounts(changes).steps) for (const { key, count } of countedParts(counts)) {
      expect(changesCounted(changes, stepId, key, { kind: null })).toHaveLength(count);
    }
  });

  it("says a ticket once", () => {
    expect(namedChange("PAY-86", "[PAY-86] Retry")).toBe("[PAY-86] Retry");
    expect(namedChange("pay-86", "PAY-86: Retry")).toBe("PAY-86: Retry");
    expect(namedChange("PAY-8", "PAY-86: Retry")).toBe("PAY-8 PAY-86: Retry");
    expect(namedChange("#301", "Retry")).toBe("#301 Retry");
  });
});

describe("a decision by hand", () => {
  it("never crosses a line, and moves no other", () => {
    const limit = change("task-orders-limit");
    expect(limit.decisionBasis!.passedMilestoneCount).toBe(3);
    // Not back into the line before.
    expect(decisionChoices(limit)).toEqual({ pass: true, recheck: true, sendBackTargets: [] });
    const plan = planDecision(limit, "pass")!;
    expect([plan.title, plan.to]).toEqual(["Pass 4. Works on development?", "Finished"]);
    const { outcome, project: after } = applyFixtureDecision(ORDERS, {
      projectId: "proj-orders", taskId: limit.taskId, kind: "pass", fromPassedMilestoneCount: 3, toPassedMilestoneCount: 4, expectedPlaybookRevision: plan.playbookRevision, reason: "Tried it by hand.",
    }, FIXTURE_ADMIN, NOW);
    expect(outcome.kind).toBe("recorded");
    expect(words(change(limit.taskId, after)).slice(1)).toEqual([["development", "Finished"], ["master", "Has not happened yet"]]);
  });
});

describe("the address", () => {
  it("names the change that is followed", () => {
    const route = { view: "workflow", projectId: "proj-orders", taskId: "task / 1" } as const;
    expect(routeHref(route)).toContain("change=");
    expect(parseRoute(routeHref(route))).toEqual(route);
    expect(parseRoute("#/projects/proj-orders/workflow")).toEqual({ view: "workflow", projectId: "proj-orders" });
  });
});

describe("the page", () => {
  let host: HTMLElement;
  let root: Root;
  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    host = document.body.appendChild(document.createElement("div"));
    root = createRoot(host);
  });
  afterEach(async () => {
    await act(async () => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
    window.location.hash = "";
  });
  const show = (of: TeamsProjectSnapshot, more: Readonly<{ admin?: boolean; taskId?: string; port?: Partial<WorkflowPort> }> = {}) => {
    const port: WorkflowPort = { ...fixtureWorkflow({ admin: true, actor: { kind: "local" }, playbookOf: () => of.playbook, putPlaybook: () => {}, putAgents: () => {}, now: () => NOW, answerAfterMs: 60_000 }), ...more.port };
    return act(async () => root.render(createElement(WorkflowView, { project: of, agents: SNAPSHOT.teamAgents!.agents, access: { port, admin: more.admin ?? true, connected: true }, taskId: more.taskId, now: NOW })));
  };
  const lines = () => [...host.querySelectorAll<HTMLElement>("section.line")];
  const all = (selector: string) => [...host.querySelectorAll<HTMLElement>(selector)].map((value) => value.textContent!);
  const ANSWER = ".line-answer > p:first-child";
  /** What a line's heading says, without the action under it. */
  const headings = () => lines().map((line) => [...line.querySelectorAll(".line-event > p:not(.visually-hidden)")].map((text) => text.textContent));
  const button = (text: string) => [...host.querySelectorAll("button")].find((value) => value.textContent === text)!;
  const talk = (more: Partial<WorkflowAssistantDto>): Partial<WorkflowPort> => ({ assistant: async () => ({ ok: true, value: { projectId: "proj-orders", messages: [], ...more } }) });

  it("shows one change with its answers, and which line it has not reached", async () => {
    await show(ORDERS, { taskId: "task-orders-limit" });
    expect(all(".lines-head h3")).toEqual(["Limit order size per customer"]);
    expect(all(ANSWER)).toEqual(["No", "Checking now"]);
    expect(lines().map((line) => line.classList.contains("off"))).toEqual([false, false, true]);
    expect(host.textContent).toContain("Merged although");
    await show(ORDERS, { taskId: "task-orders-currency" });
    expect(lines()[1]!.textContent).toContain(NOT_FOLLOWED);
    expect(all(ANSWER)).toEqual(["Yes", "Yes"]);
    await show(ORDERS, { taskId: "gone" });
    expect(host.querySelector(".lines-head")!.textContent).toContain("no change with that link");
  });

  it("says each state once: in the card, or in the heading where no card has it", async () => {
    await show(ORDERS, { taskId: "task-orders-limit" });
    expect(headings()).toEqual([["to development", "3d ago"], ["14m ago"], ["in a release PR", "Has not happened yet"]]);
    await show(ORDERS, { taskId: "task-orders-refund" });
    expect(headings()[2]).toEqual(["in a release PR", "Reached, 2d ago"]);
    expect(host.textContent).toContain("Code Fixer, opens a PR and waitsChanges code in Docker#308 was closed without merging");
    await show(ORDERS, { taskId: "task-orders-note" });
    expect(all(ANSWER)).toEqual(["Yes", "No, fixing, 1st try"]);
    expect(host.querySelector(".lines .says-no, .lines .says-ask")).toBeNull();
    await show(project("proj-search"), { taskId: "task-search-synonyms" });
    expect(all(ANSWER)).toEqual(["Yes", "Waits for approval"]);
    expect(all(".lines .says-ask")).toEqual(["Waits for approval"]);
    // The step that starts a line has no card, so its heading tells.
    const billing = project("proj-billing");
    const compared = projectChanges(billing).find((value) => value.title.includes("PAY-79") || value.pullRequest?.headBranch.includes("PAY-79"))!;
    await show(billing, { taskId: compared.taskId });
    expect(headings()[2]!.join(" ")).toContain("Needs you, #318 misses work");
  });

  it("says nothing at a step nobody has reached", async () => {
    await show(project("proj-notify"));
    expect(all(".line-counts li")).toEqual(["1 passed", "1 passed"]);
    expect(all(".line-later")).toEqual(["1 not yet, asked again"]);
    expect(host.textContent).not.toMatch(/0 passed|Nobody|Each line/);
  });

  it("tells a technical error on its own line, apart from the yes and the no", async () => {
    await show(unreachable);
    expect(all(".line-card.asks h4")).toEqual(["Works on development?"]);
    expect(all(".line-error")).toEqual(["1 technical error: no access to New Relic"]);
    expect(all(".line-counts li").join()).not.toContain("error");
    expect(host.querySelectorAll(".line-bar .is-unchecked")).toHaveLength(0);
    await show(ORDERS);
    expect(host.querySelector(".line-card.asks")).toBeNull();
  });

  it("starts a sentence for an empty line, and sends nothing", async () => {
    const send = vi.fn();
    await show(ORDERS, { port: { send } });
    // The box below is the way to ask for everything else.
    expect(host.querySelectorAll(".line-empty button")).toHaveLength(1);
    await act(async () => lines()[2]!.querySelector<HTMLElement>(".line-empty button")!.click());
    expect(host.querySelector("textarea")!.value).toBe("Once a change is on master, ");
    expect(send).not.toHaveBeenCalled();
  });

  it("gives a viewer everything to read and nothing to ask", async () => {
    await show(ORDERS, { admin: false });
    expect(lines()).toHaveLength(3);
    expect(lines()[2]!.querySelector(".line-empty")!.textContent).toBe("No steps");
  });

  it("draws a proposal in the rows, and keeps the lines a proposal does not mention", async () => {
    await show(ORDERS, { port: talk({ proposal: fixtureProposal(ORDERS.playbook) }) });
    expect(lines().map((line) => line.querySelectorAll("article:not(.line-act)").length)).toEqual([3, 1, 0]);
    expect(all(".lines .mark-word")).toEqual(["+Added"]);
    expect(host.querySelector(".lines-head")).toBeNull();
    const billing = project("proj-billing");
    const flow = proposedFlow(fixtureLinesProposal(billing.playbook!), { projectId: "proj-billing", playbook: billing.playbook, agents: [], jobs: [] })!;
    expect(flow.playbook.independentLines).toBe(true);
    await act(async () => root.render(null));
    await show(billing, { port: talk({ proposal: fixtureLinesProposal(billing.playbook!) }) });
  });

  it("opens the changes behind a number, a part at a time, and leads to following one", async () => {
    await show(project("proj-checkout"));
    const number = [...host.querySelectorAll<HTMLElement>(".line-counts button")].find((value) => value.textContent === "29 no")!;
    await act(async () => number.click());
    const items = () => all(".workflow-side .step-changes li").length;
    expect(host.querySelector(".workflow-side h4 span")!.textContent).toBe("29 no");
    expect(items()).toBe(20);
    expect(host.querySelector(".workflow-side li a")!.getAttribute("href")).toMatch(/^#\/projects\/proj-checkout\/workflow\?change=/);
    await act(async () => button("Show more, 9 left").click());
    expect(items()).toBe(29);
    await act(async () => button("About this step").click());
    expect(host.querySelector(".workflow-side .step-story")).not.toBeNull();
  });

  it("works with a server that reports no lines", async () => {
    await show(older(ORDERS));
    expect(lines()).toHaveLength(3);
    await show(older(ORDERS), { taskId: "task-orders-limit" });
    expect(all(".lines-head h3")).toEqual(["Limit order size per customer"]);
  });

  it("follows a change by its address, leads back to all, and lists none beside the Projects", async () => {
    const store = new ProjectionStore(createFixtureTransport({ scenario: "viewer", latencyMs: 0 }));
    const go = (hash: string) => act(async () => { window.location.hash = hash; window.dispatchEvent(new Event("hashchange")); await new Promise((resolve) => setTimeout(resolve, 20)); });
    window.location.hash = "#/projects/proj-orders/workflow";
    store.start();
    try {
      await act(async () => root.render(createElement(App, { source: store })));
      await go("#/projects/proj-orders/workflow");
      expect(host.querySelector(".side-nav")!.textContent).not.toContain("refund id");
      await go("#/projects/proj-orders/workflow?change=task-orders-refund");
      expect(host.querySelector(".lines-head h3")!.textContent).toBe("Return the refund id with every order");
      const back = [...host.querySelectorAll<HTMLAnchorElement>(".lines-head a")].find((link) => link.textContent === "Show all changes")!;
      await go(back.getAttribute("href")!);
      expect(host.querySelector(".lines-head")).toBeNull();
      await go("#/projects/proj-storefront/workflow");
      expect(host.querySelector(".lines-head h3")).toBeNull();
    } finally {
      store.stop();
    }
  });
});
