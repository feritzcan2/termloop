// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PlaybookDeterministicCheckDto, PlaybookDto } from "@termloop/contract/current";
import { ProjectionStore } from "../src/renderer/state/projection-store.js";
import { routeHref } from "../src/renderer/state/route.js";
import { PLAYBOOK_CHANGED } from "../src/renderer/state/step-agents.js";
import type { WorkflowPort, WorkflowSaveResult } from "../src/renderer/state/workflow.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { createFixtureTransport } from "../src/renderer/transport/fixture/fixture-transport.js";
import { FIXTURE_CHECKS } from "../src/renderer/transport/fixture/fixture-workflow.js";
import { App } from "../src/renderer/ui/App.js";
import { WorkflowView } from "../src/renderer/ui/Workflow.js";

const NOW = Date.UTC(2026, 11, 22, 12, 0);
const SNAPSHOT = demoSnapshot(NOW);
const AGENTS = SNAPSHOT.teamAgents!.agents;
const PAYMENTS = SNAPSHOT.projects.find((value) => value.project.id === "proj-payments")!;
const MOBILE = SNAPSHOT.projects.find((value) => value.project.id === "proj-mobile")!;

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
  vi.restoreAllMocks();
  window.location.hash = "";
});

async function show(options: Readonly<{ project?: typeof PAYMENTS; playbook?: PlaybookDto; admin?: boolean; save?: (draft: PlaybookDto) => WorkflowSaveResult }> = {}) {
  const project = options.project ?? PAYMENTS;
  const list = async () => ({ ok: true as const, value: { revision: 1, checks: [...FIXTURE_CHECKS] } });
  const port: WorkflowPort = { checks: list, save: async (draft) => options.save!(draft), saveCheck: list, deleteCheck: list };
  await act(async () => root.render(createElement(WorkflowView, {
    project: { ...project, playbook: options.playbook ?? project.playbook }, agents: AGENTS, access: { port, admin: options.admin ?? true, connected: true },
  })));
}

const cards = () => [...host.querySelectorAll<HTMLElement>(".flow-node")];
const button = (text: string) => [...host.querySelectorAll("button")].find((value) => value.textContent === text)!;
const press = (value: HTMLElement) => act(async () => value.click());
const open = (step: number) => press(cards()[step]!.querySelector("button")!);
const field = (label: string) => {
  const id = [...host.querySelectorAll<HTMLLabelElement>(".step-panel label")].find((value) => value.textContent!.startsWith(label))?.htmlFor;
  return id ? document.getElementById(id) as HTMLSelectElement : null;
};
const toggle = (label: string) => [...host.querySelectorAll<HTMLElement>(".step-toggle")].find((value) => value.textContent!.startsWith(label))!.querySelector("input")!;
const comment = (answer: string) => host.querySelector<HTMLTextAreaElement>(`[aria-label="Comment on ${answer}"]`)!;
const write = (value: HTMLElement, text: string) => act(async () => {
  const type = value.tagName === "SELECT" ? HTMLSelectElement : value.tagName === "TEXTAREA" ? HTMLTextAreaElement : HTMLInputElement;
  Object.getOwnPropertyDescriptor(type.prototype, "value")!.set!.call(value, text);
  value.dispatchEvent(new Event(value.tagName === "SELECT" ? "change" : "input", { bubbles: true }));
});

describe("the flow", () => {
  it("draws only the exits that are not the default, says every exit in words, and shows live counts", async () => {
    await show({ project: MOBILE, admin: false });
    expect(host.querySelector(".flow-end.start")!.getAttribute("title")).toBe("Starts when a PR opens against main");
    const said = cards().map((card) => document.getElementById(card.querySelector("button")!.getAttribute("aria-describedby")!)!.textContent!);
    expect(said[0]).toContain("If yes: 2 · Merged to main. If no: Code Fixer pushes a fix and the question is asked again. If it is not fixed: posts a comment on the pull request, then Stopped, needs a person.");
    expect(said[1]).toContain("If yes: posts a comment on the pull request, then 3 · Shipped to TestFlight. If no: wait, ask again.");
    expect(said[2]).toContain("If yes: Done. If no: 1 · PR review.");
    expect(cards().map((card) => card.querySelector(".flow-again") !== null)).toEqual([false, true, false]);
    expect([...host.querySelectorAll(".flow-action")].map((action) => action.textContent)).toEqual(["Code Fixerpushes a fixelse comments", "Posts a comment"]);
    // Only what an agent does looks like an agent.
    expect([...host.querySelectorAll(".flow-action")].map((action) => action.querySelector(".kind-automatic") !== null)).toEqual([true, false]);
    expect([...host.querySelectorAll(".flow-label")].map((label) => label.textContent).sort()).toEqual(["asks again", "no", "no", "not fixed", "yes"]);
    expect(host.querySelectorAll(".flow-canvas .flow-line.next")).toHaveLength(4);
    // A zero is only read out.
    expect([...host.querySelectorAll(".flow-count")].map((count) => count.textContent)).toEqual(["1 change", "1 change", "1 change"]);
    expect(cards()[0]!.textContent).toContain("0 changes");
    expect(host.querySelector(".flow-end.stopped a")!.getAttribute("href")).toBe("#/projects/proj-mobile?attention&list");
    expect(host.textContent!).not.toMatch(/evaluator|milestone|gate\b/i);
  });

  it("tells who answers a step apart by more than colour, and names the kinds it has", async () => {
    await show();
    expect(cards().map((card) => card.querySelector(".kind-badge")!.textContent)).toEqual(["Agent, Working", "Branch", "Agent", "Branch", "Approval"]);
    expect(cards().map((card) => card.querySelector(".flow-by")?.textContent ?? null)).toEqual(["PR Reviewer", null, "Environment Verifier", null, "release captain"]);
    expect(cards().map((card) => card.querySelector(".kind-mark.working") !== null)).toEqual([true, false, false, false, false]);
    const legend = host.querySelector(".flow-legend")!.textContent!;
    for (const kind of ["An agent answers", "Waits for the change to reach a branch", "Needs a person's approval"]) expect(legend).toContain(kind);
  });

  it("names no kind the flow does not have", async () => {
    await show({ project: MOBILE });
    expect(host.querySelector(".flow-legend")!.textContent).not.toContain("approval");
    await open(1);
    expect(host.querySelector(".step-panel .kind-badge")!.textContent).toBe("Branch");
  });

  it("names the branch an automatic step waits for, and only of a step that waits for one", async () => {
    const long = "release/2026-12-very-long-name";
    const [first, second, ...rest] = PAYMENTS.playbook!.milestones;
    const checked = (id: string, kind: PlaybookDeterministicCheckDto["kind"], baseBranch: string | null) => ({ ...second!, id, title: id, deterministicCheck: { kind, baseBranch } });
    await show({ playbook: { ...PAYMENTS.playbook!, milestones: [first!, checked("ci", "pullRequestChecksPassing", null), checked("merged", "pullRequestMerged", null), checked("released", "changeReachedBranch", long), ...rest] } });
    expect(cards().slice(0, 4).map((card) => card.querySelector(".kind-badge")!.textContent)).toEqual(["Agent, Working", "Automatic", "Automatic", "Branch"]);
    expect(cards().slice(0, 4).map((card) => card.querySelector(".flow-awaited")?.textContent ?? null)).toEqual([null, null, null, long]);
    const released = cards()[3]!.querySelector("button")!;
    expect(released.textContent).toBe(`4 · released. Branch step, waits for the change to reach ${long}`);
    expect(released.title).toContain(long);
    const legend = host.querySelector(".flow-legend")!.textContent!;
    for (const kind of ["TermLoop reads it itself, no agent", "Waits for the change to reach a branch"]) expect(legend).toContain(kind);
  });

  it("marks the selected step's own lines, and draws no end nothing leads to", async () => {
    await show();
    expect(host.querySelector(".flow-end.stopped")).toBeNull();
    expect(host.querySelector(".flow-line.own")).toBeNull();
    await open(1);
    expect(cards()[1]!.querySelector("button")!.getAttribute("aria-pressed")).toBe("true");
    expect(host.querySelectorAll(".flow-line.own")).toHaveLength(1);
  });

  it("lets a viewer look at a step but change nothing", async () => {
    await show({ project: MOBILE, admin: false });
    await open(0);
    const panel = host.querySelector(".step-panel")!;
    expect(panel.textContent).toContain("Action on noCode Fixer pushes a fix. If it is not fixed, posts a comment:{{step}} answered {{answer}}.");
    expect(panel.querySelector("input, select, textarea")).toBeNull();
    expect(host.querySelector(".flow-insert")).toBeNull();
    for (const text of ["Save workflow", "Add step", "New Check"]) expect(button(text)).toBeUndefined();
    expect(host.textContent).toContain("Only an admin can change the workflow.");
    expect(host.textContent).toContain("Release note written");
  });
});

describe("editing", () => {
  it("saves the whole draft once, and shows what was saved", async () => {
    const sent: PlaybookDto[] = [];
    await show({ save: (draft) => { sent.push(draft); return { ok: true, playbook: { ...draft, revision: draft.revision + 1 } }; } });
    expect(button("Save workflow").disabled).toBe(true);
    await open(0);
    await write(field("If no, go to")!, "stop");
    await write(field("Name")!, "Review");
    await write(field("On no, push a fix")!, "agent-code-fixer");
    await press(toggle("On no, post"));
    await press(toggle("On yes, post"));
    await write(comment("no"), "Look, {{who}}.");
    expect(host.querySelector(".step-panel [role=alert]")!.textContent).toContain("On no: The comment can only fill in {{step}} and {{answer}}.");
    expect(button("Save workflow").disabled).toBe(true);
    await write(comment("no"), "Look, @octocat.");
    await press(toggle("On yes, post"));
    expect(host.textContent).toContain("Unsaved changes");
    await press(button("Save workflow"));
    const [first, ...rest] = PAYMENTS.playbook!.milestones;
    expect(sent).toEqual([{ ...PAYMENTS.playbook!, milestones: [{ ...first, title: "Review", onNo: { kind: "stop" }, fixerTeamAgentId: "agent-code-fixer", onNoActions: [{ kind: "comment", text: "Look, @octocat." }] }, ...rest] }]);
    expect(host.textContent).toContain("Saved.");
    expect(host.textContent).not.toContain("Unsaved changes");
    expect(cards()[0]!.textContent).toContain("Review");
  });

  it("puts a new step where the plus on the line is", async () => {
    await show();
    await press(host.querySelector<HTMLElement>('[aria-label="Insert a step before 2 · Merged to development"]')!);
    expect(cards()).toHaveLength(6);
    expect(cards()[1]!.textContent).toContain("New step");
    expect(host.querySelector(".step-panel h3")!.textContent).toBe("2 · New step");
  });

  it("marks the steps that led to a removed one, and does not save until they are fixed", async () => {
    await show({ project: MOBILE });
    await open(0);
    await press(button("Remove step"));
    expect(cards()).toHaveLength(2);
    expect(cards()[1]!.className).toContain("wrong");
    expect(cards()[1]!.textContent).toContain("\"If no\" leads to a step that is not in this workflow");
    expect(button("Save workflow").disabled).toBe(true);
    await open(1);
    expect(host.querySelector(".step-panel [role=alert]")!.textContent).toContain("Choose another");
    expect(field("If no, go to")!.selectedOptions[0]!.text).toBe("A step that was removed");
    await write(field("If no, go to")!, "stay");
    expect(button("Save workflow").disabled).toBe(false);
    await press(button("Discard"));
    expect(cards()).toHaveLength(3);
  });

  it("hides the agents of a question TermLoop answers itself", async () => {
    await show();
    await open(1);
    expect(field("Answered by")).toBeNull();
    expect(field("On no, push a fix")).toBeNull();
    expect(toggle("On no, post")).toBeDefined();
    expect((field("Branch") as unknown as HTMLInputElement).value).toBe("development");
    expect([...field("Check")!.options].map((option) => option.text)).toEqual(["Your own question", "Pull request merged into development (no agent)", "PR review", "PR is merged (no agent)", "CI is green (no agent)", "Release note written"]);
    await write(field("Check")!, "check-notes");
    expect(field("Answered by")).not.toBeNull();
    expect((field("Question") as unknown as HTMLTextAreaElement).value).toBe("A user-visible change has a release note under docs/releases.");
    await write(field("Question")!, "Something else.");
    expect(field("Check")!.selectedOptions[0]!.text).toBe("Your own question");
    // Someone's approval is something only an agent can look for.
    await open(4);
    expect([...field("Check")!.options].filter((option) => option.disabled).map((option) => option.value)).toEqual(["pr-merged", "ci-green"]);
  });

  it("shows the server's refusal on the step it names", async () => {
    await show({ save: () => ({ ok: false, message: "The server refused this workflow. Nothing was saved.", refusal: { problem: "neverDone", milestoneId: "verified-dev" } }) });
    await press(button("Add step"));
    await write(field("Question")!, "It is so.");
    await press(button("Save workflow"));
    expect(cards()[2]!.textContent).toContain("No path from this step reaches Done.");
    expect(host.querySelector(".step-panel h3")!.textContent).toBe("3 · Verified on dev");
    expect(host.querySelector(".workflow > [role=alert]")!.textContent).toContain("Nothing was saved");
    // The draft is still there to correct.
    expect(cards()).toHaveLength(6);
  });

  it("keeps the draft when someone else saved first, and loads theirs only when asked", async () => {
    await show({ save: () => PLAYBOOK_CHANGED });
    await open(0);
    await write(field("Name")!, "Mine");
    await press(button("Save workflow"));
    expect(host.querySelector(".workflow > [role=alert]")!.textContent).toContain("Nothing was saved");
    const theirs = { ...PAYMENTS.playbook!, revision: PAYMENTS.playbook!.revision + 1, milestones: PAYMENTS.playbook!.milestones.map((step, index) => index ? step : { ...step, title: "Theirs" }) };
    await show({ save: () => PLAYBOOK_CHANGED, playbook: theirs });
    expect(cards()[0]!.textContent).toContain("Mine");
    await press(button("Load the current workflow"));
    expect(cards()[0]!.textContent).toContain("Theirs");
    expect(host.textContent).not.toContain("Unsaved changes");
  });
});

describe("in the dashboard", () => {
  const wait = (ms: number) => act(async () => { await new Promise((resolve) => setTimeout(resolve, ms)); });
  const go = (hash: string) => act(async () => { window.location.hash = hash; window.dispatchEvent(new Event("hashchange")); });

  it("is reached from the sidebar, saves in the fixture, and asks before leaving a draft", async () => {
    const store = new ProjectionStore(createFixtureTransport({ scenario: "admin", latencyMs: 0 }));
    window.location.hash = routeHref({ view: "board", projectId: "proj-payments", attentionOnly: false });
    store.start();
    await act(async () => root.render(createElement(App, { source: store })));
    await wait(20);
    const link = host.querySelector<HTMLAnchorElement>(".nav-sub a")!;
    expect(link.getAttribute("href")).toBe("#/projects/proj-payments/workflow");
    await go(link.getAttribute("href")!);
    await wait(20);
    await open(0);
    await write(field("If no, go to")!, "stop");
    const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
    const leave = new MouseEvent("click", { bubbles: true, cancelable: true });
    await act(async () => { host.querySelector(".nav-list a")!.dispatchEvent(leave); });
    expect(leave.defaultPrevented).toBe(true);
    expect(confirm).toHaveBeenCalledTimes(1);
    await act(async () => { document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); });
    expect(window.location.hash).toBe("#/projects/proj-payments/workflow");
    await press(button("Save workflow"));
    expect(host.textContent).toContain("Saved.");
    expect(store.getState().snapshot!.projects.find((value) => value.project.id === "proj-payments")!.playbook!.milestones[0]!.onNo).toEqual({ kind: "stop" });
    // The Project's own Checks.
    await press(button("New Check"));
    const [name, question] = [...host.querySelectorAll<HTMLElement>(".detail-section form input, .detail-section form textarea")];
    await write(name!, "Docs");
    await write(question!, "The docs say so.");
    await press(button("Save Check"));
    expect([...field("Check")!.options].some((option) => option.text === "Docs")).toBe(true);
    store.stop();
  });

  it("says on a change's page that it stopped, why, and which steps it walked", async () => {
    const store = new ProjectionStore(createFixtureTransport({ scenario: "viewer", latencyMs: 0 }));
    window.location.hash = routeHref({ view: "change", projectId: "proj-mobile", taskId: "task-locale" });
    store.start();
    await act(async () => root.render(createElement(App, { source: store })));
    await wait(20);
    const note = host.querySelector(".stopped-note")!;
    expect(note.textContent).toContain("Stopped: needs a person");
    expect(note.textContent).toContain("PR review was answered no, and the workflow ends there.");
    expect(note.textContent).toContain("<b>tr-TR</b>");
    expect(note.querySelector("b")).toBeNull();
    expect(host.querySelector(".route-note")!.textContent).toContain("Its path: PR review");
    expect(host.querySelector(".path-step.current")!.textContent).toContain("Stopped here");
    expect([...host.querySelectorAll(".path-step .kind-badge")].map((badge) => badge.textContent)).toEqual(["Agent", "Branch", "Agent"]);
    // What its step did about the answer, and why another could not.
    const did = host.querySelector('[aria-label="Comments of this step"]')!;
    expect(did.textContent).toContain("PostedComment on no");
    expect(did.querySelector("a")!.getAttribute("href")).toBe("https://github.com/acme/mobile-app/pull/238#issuecomment-1001");
    await go(routeHref({ view: "change", projectId: "proj-mobile", taskId: "task-push" }));
    await wait(20);
    expect(host.querySelector('[aria-label="Comments of this step"]')!.textContent).toMatch(/Not postedComment on yes.*never posted as a person/);
    store.stop();
  });
});
