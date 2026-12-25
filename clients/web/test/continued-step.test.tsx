// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PlaybookMilestoneDto, PlaybookStepActionDto, WorkflowProposalDto } from "@termloop/contract/current";
import { continuedStep } from "../src/renderer/model/continued-step.js";
import { stepActionRuns } from "../src/renderer/model/action-model.js";
import { sideActions } from "../src/renderer/model/flow-actions.js";
import { stepFacts } from "../src/renderer/model/workflow-facts.js";
import { proposalChanges, proposedFlow } from "../src/renderer/model/workflow-proposal.js";
import { ProjectionStore } from "../src/renderer/state/projection-store.js";
import { milestone } from "../src/renderer/transport/fixture/fixture-builders.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { createFixtureTransport } from "../src/renderer/transport/fixture/fixture-transport.js";
import { App } from "../src/renderer/ui/App.js";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = Date.UTC(2026, 11, 24, 12, 0);
const ORDERS = demoSnapshot(NOW).projects.find((value) => value.project.id === "proj-orders")!;
const AGENTS = [{ id: "reviewer", name: "Reviewer" }];
const tells = (more: Partial<PlaybookStepActionDto> = {}): PlaybookStepActionDto => ({ kind: "agent", name: "Tell them", teamAgentId: "reviewer", instructions: "Say it.", tools: ["mcp__chat__send"], ...more });
const reaches = (baseBranch: string, action: PlaybookStepActionDto) => milestone({ id: `on-${baseBranch}`, title: `On ${baseBranch}`, check: { kind: "changeReachedBranch", baseBranch }, onYesActions: [action] });
const steps = (title: string, action: PlaybookStepActionDto): readonly PlaybookMilestoneDto[] => [
  milestone({ id: "review", title: "PR review", teamAgentId: "reviewer" }), reaches("development", action), milestone({ id: "again", title, teamAgentId: "reviewer" }),
];

describe("an action that continues from a step", () => {
  it("names the step, and its line only where two steps have the same name", () => {
    const from = (title: string, id: string | undefined) => continuedStep(id === undefined ? {} : { continuesStep: id }, steps(title, tells()), ["development"]);
    expect(from("Live?", "review")).toEqual({ id: "review", text: 'continues from "PR review"' });
    expect(from("PR review", "review")!.text).toBe('continues from "PR review" (PR opened)');
    expect(from("PR review", "again")!.text).toBe('continues from "PR review" (Merged to development)');
    expect(from("Live?", undefined)).toBeNull();
  });

  it("is said with the same words on the card and in the details", () => {
    const list = steps("PR review", tells({ continuesStep: "review" }));
    const words = 'continues from "PR review" (PR opened)';
    expect(sideActions(list[1]!, "yes", null, AGENTS, list, ["development"])[0]).toMatchObject({ who: "Reviewer", continues: { id: "review", text: words } });
    expect(stepFacts(list, 1, AGENTS, true, ["development"])).toContainEqual({ label: "Its agent on yes", text: words });
    // Nothing is said about one that starts fresh.
    const fresh = steps("PR review", tells());
    expect(stepFacts(fresh, 1, AGENTS, true).map((fact) => fact.label)).not.toContain("Its agent on yes");
  });

  it("is in the list of what a proposal changes, also when it is taken away", () => {
    const playbook = (action: PlaybookStepActionDto) => ({ projectId: "p", revision: 1, activePipelineName: "x", milestones: [...steps("Live?", action)], savedPipelines: [], updatedAtEpochMs: 1 });
    const told = (was: PlaybookStepActionDto, is: PlaybookStepActionDto) => {
      const base = { projectId: "p", playbook: playbook(was), agents: [], jobs: [] };
      const proposal: WorkflowProposalDto = { id: "p", title: "T", state: "open", movedOn: false, attention: [], content: { workflow: { name: "x", maxStepEntries: null, changePath: null, steps: playbook(is).milestones.map(({ routineId: _routineId, ...step }) => step) } } };
      expect(proposedFlow(proposal, base)!.actions).toMatchObject([{ stepId: "on-development", mark: "changed" }]);
      return proposalChanges(proposal, base)[0]!.facts;
    };
    const words = 'continues from "PR review"';
    expect(told(tells(), tells({ continuesStep: "review" }))).toEqual([{ label: "Its agent on yes", text: words }]);
    expect(told(tells({ continuesStep: "review" }), tells())).toEqual([{ label: "Its agent on yes", text: "", before: words }]);
  });

  it("shows on the change why it started fresh", () => {
    const [run] = ORDERS.runtime!.actionRuns!.filter((value) => value.taskId === "task-orders-limit");
    const note = "Started fresh: the server no longer has the conversation of that answer.";
    const told = { ...ORDERS, runtime: { ...ORDERS.runtime!, actionRuns: [{ ...run!, note }] } };
    expect(stepActionRuns("merged-dev", "task-orders-limit", told, null)[0]!.note).toBe(note);
    expect(stepActionRuns("merged-dev", "task-orders-limit", ORDERS, null)[0]!.note).toBe("");
  });
});

describe("its line on the card", () => {
  let host: HTMLElement;
  let root: Root;
  let still = false;
  const scrolled = vi.fn();
  const card = (title: string) => [...host.querySelectorAll<HTMLElement>(".line-card")].find((value) => value.querySelector("h4")!.textContent === title)!;

  beforeEach(async () => {
    vi.useFakeTimers({ now: NOW });
    window.matchMedia = ((query: string) => ({ matches: still && query.includes("reduced-motion"), addEventListener() {}, removeEventListener() {} })) as never;
    Element.prototype.scrollIntoView = function (options) { scrolled(this, options); };
    window.history.replaceState(null, "", "#/projects/proj-orders/workflow");
    const store = new ProjectionStore(createFixtureTransport({ scenario: "viewer" }));
    host = document.body.appendChild(document.createElement("div"));
    root = createRoot(host);
    act(() => { store.start(); root.render(createElement(App, { source: store })); });
    await act(async () => { await vi.advanceTimersByTimeAsync(1_000); });
  });
  afterEach(() => { act(() => root.unmount()); host.remove(); vi.useRealTimers(); scrolled.mockReset(); still = false; });

  it("goes to the step on another line and marks it for a moment", async () => {
    const link = card("Message the developer").querySelector<HTMLButtonElement>(".line-under button")!;
    expect(link.type).toBe("button");
    act(() => link.click());
    const review = card("PR review");
    expect(scrolled.mock.calls).toEqual([[review, { block: "nearest", inline: "nearest", behavior: "smooth" }]]);
    expect(document.activeElement).toBe(review.querySelector("h4 button"));
    expect(review.classList).toContain("found");
    // The card itself was not clicked: no details opened.
    expect(host.querySelector('.line-card.selected, .line-event [aria-pressed="true"]')).toBeNull();
    await act(async () => { await vi.advanceTimersByTimeAsync(2_500); });
    expect(review.classList).not.toContain("found");
  });

  it("moves nothing for someone who wants no motion", () => {
    still = true;
    act(() => card("Message the developer").querySelector<HTMLButtonElement>(".line-under button")!.click());
    expect(scrolled.mock.calls[0]![1]).toMatchObject({ behavior: "auto" });
  });

  it("is missing where the same agent starts fresh", () => {
    const fresh = card("Post a summary");
    expect(fresh.querySelector(".line-under:not(.line-reach)")).toBeNull();
    expect(fresh.querySelector(".face")!.className).toBe(card("PR review").querySelector(".face")!.className);
  });
});
