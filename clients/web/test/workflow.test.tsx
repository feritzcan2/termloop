// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PlaybookDeterministicCheckDto, PlaybookDto, WorkflowAssistantDto, WorkflowProposalDto } from "@termloop/contract/current";
import { projectChanges } from "../src/renderer/model/change-model.js";
import { changePathOf } from "../src/renderer/model/change-path.js";
import { flowChanges } from "../src/renderer/model/flow-changes.js";
import { lineCounts } from "../src/renderer/model/line-changes.js";
import { offChange } from "../src/renderer/model/off-change.js";
import { stepGroups } from "../src/renderer/model/step-groups.js";
import { ProjectionStore } from "../src/renderer/state/projection-store.js";
import { routeHref, type WorkflowAsk } from "../src/renderer/state/route.js";
import type { WorkflowPort } from "../src/renderer/state/workflow.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { fixtureActProposal, fixtureCommentProposal, fixtureGitHubProposal, fixturePathProposal, fixtureProposal, fixtureWorkflow } from "../src/renderer/transport/fixture/fixture-workflow.js";
import { createFixtureTransport } from "../src/renderer/transport/fixture/fixture-transport.js";
import { App } from "../src/renderer/ui/App.js";
import type { RunActionTrial, RunStepTrial } from "../src/renderer/ui/RunTrial.js";
import { WorkflowView } from "../src/renderer/ui/Workflow.js";

const NOW = Date.UTC(2026, 11, 22, 12, 0);
const SNAPSHOT = demoSnapshot(NOW);
const AGENTS = SNAPSHOT.teamAgents!.agents;
const project = (id: string) => SNAPSHOT.projects.find((value) => value.project.id === id)!;
const PAYMENTS = project("proj-payments");
const MOBILE = project("proj-mobile");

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

type Shown = Readonly<{ project?: typeof PAYMENTS; playbook?: PlaybookDto | null; admin?: boolean; port?: Partial<WorkflowPort>; ask?: WorkflowAsk; taskId?: string; onRunStepTrial?: RunStepTrial; onRunActionTrial?: RunActionTrial }>;

/** The page over the fixture, with an assistant that stands as `port` says. */
async function show(options: Shown = {}) {
  const project = options.project ?? PAYMENTS;
  const playbook = options.playbook === undefined ? project.playbook : options.playbook;
  const admin = options.admin ?? true;
  const port: WorkflowPort = {
    ...fixtureWorkflow({ admin: true, actor: { kind: "local" }, playbookOf: () => playbook, putPlaybook: () => {}, putAgents: () => {}, now: () => NOW, answerAfterMs: 60_000 }),
    ...options.port,
  };
  await act(async () => root.render(createElement(WorkflowView, { project: { ...project, playbook }, agents: AGENTS, access: { port, admin, connected: true }, ask: options.ask, taskId: options.taskId, onRunStepTrial: options.onRunStepTrial ?? null, onRunActionTrial: options.onRunActionTrial ?? null, now: NOW })));
}

const lines = () => [...host.querySelectorAll<HTMLElement>("section.line")];
const cards = () => [...host.querySelectorAll<HTMLElement>("article.line-card:not(.line-act)")];
const names = () => lines().map((line) => line.querySelector("h3")!.textContent);
const said = (value: Element | null | undefined) => value?.textContent ?? "";
/** A line's event, and with it what a change has to do to get there. */
const event = (at: number) => lines()[at]!.querySelector<HTMLElement>(".line-event")!;
const start = () => event(0).querySelector("button")!;
/** What follows a step or a line's start: each answer, and in it what starts
    together with all that is behind it. */
type Drawn = readonly [word: string, ...leads: (readonly [name: string, ...Drawn[]])[]];
const drawn = (of: Element | null | undefined): Drawn[] => [...of?.querySelectorAll(":scope > .line-ways > .line-way") ?? []].map((way): Drawn => [said(way.querySelector(":scope > .line-word")), ...[...way.querySelectorAll(":scope > .line-leads > .line-lead")].map((lead) => [said(lead.querySelector(":scope > .line-main > article h4, :scope > .line-main > p")), ...drawn(lead)] as const)]);
const line = (at: number) => drawn(lines()[at]!.querySelector(".line-scroll"));
const beside = (at: number) => cards()[at]!.closest(".line-lead")!;
const answers = () => cards().map((card) => [...card.querySelectorAll(".line-counts li")].map(said).join(", "));
/** What stands beside the lines, if anything. */
const side = () => host.querySelector<HTMLElement>(".workflow-side");
const notices = () => host.querySelector(".flow-notices")?.textContent ?? "";
const button = (text: string) => [...host.querySelectorAll("button")].find((value) => value.textContent === text)!;
const press = (value: HTMLElement) => act(async () => value.click());
const open = (step: number) => press(cards()[step]!.querySelector("h4 button")!);
const openEvent = (line: number) => press(event(line).querySelector("button")!);
const box = () => host.querySelector<HTMLTextAreaElement>(".chat textarea")!;
const chat = () => host.querySelector(".chat")!;
const write = (text: string) => act(async () => {
  Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(box(), text);
  box().dispatchEvent(new Event("input", { bubbles: true }));
});
/** Every control that could change something by hand. */
const forms = () => host.querySelectorAll("input, select, .workflow-side textarea").length;

describe("the lines", () => {
  it("draws a row for what starts by itself, each step as a card, and says where every answer leads", async () => {
    await show({ project: MOBILE, admin: false });
    expect(names()).toEqual(["PR opened"]);
    expect(said(event(0))).toContain("to main");
    const told = cards().map((card) => card.querySelector("button")!.getAttribute("aria-describedby")!.split(" ").map((id) => document.getElementById(id)!.textContent).join(" "));
    expect(told[0]).toContain("If yes: Merged to main. If no: Code Fixer pushes a commit and the question is asked again. If it is still no: posts a comment on the pull request, then Stopped, needs a person.");
    expect(told[1]).toContain('If yes: posts a comment on the pull request, then Shipped to TestFlight. After a yes, Claude does "Tell Dana in Chat" outside TermLoop; the change does not wait for it. If no: wait, ask again.');
    expect(told[2]).toContain("If yes: Done. If no: PR review.");
    // A yes goes on beside what else it sets off; a no is below all of that.
    expect(line(0)).toEqual([["", ["PR review",
      ["yes", ["Merged to main",
        ["yes", ["Shipped to TestFlight", ["no", ["Back to PR review"]]], ["Comment on the pull request"], ["Tell Dana in Chat"]],
      ]],
      // Its fixer comes first; the rest only once that did not help.
      ["no", ["Fix it", ["no", ["Comment on the pull request"]]]],
    ]]]);
    expect(said(beside(0).querySelector(".line-exit"))).toBe("Back to PR review");
    expect(said(beside(0).querySelector(":scope > .line-ways > .line-way:last-child .line-act"))).toBe("Fix itCode FixerChanges code in DockerElse it stops");
    // A no that leads nowhere has no branch, only a stub that says so.
    expect(said(beside(1).querySelector(":scope > .line-main > .line-nothing"))).toBe("no Nothing is done");
    expect(host.querySelectorAll(".line-nothing")).toHaveLength(1);
    expect([...beside(1).querySelectorAll(".line-act .line-act-state")].map(said)).toEqual(["1 technical error", "1 technical error, 1 done"]);
    expect(host.textContent!).not.toMatch(/evaluator|milestone|gate\b/i);
  });

  it("points at the step a no goes to, and goes there on a click", async () => {
    await show({ project: MOBILE });
    const way = beside(2).querySelector<HTMLElement>(".line-exit button")!;
    await act(async () => way.focus());
    expect(cards().map((card) => card.classList.contains("pointed"))).toEqual([true, false, false]);
    await press(way);
    expect(document.activeElement).toBe(cards()[0]!.querySelector("h4 button"));
    expect(cards().some((card) => card.classList.contains("pointed"))).toBe(false);
    expect(side()).toBeNull();
  });

  it("tells who answers a step in words, and names a tool only where it sets the step apart", async () => {
    await show();
    expect(cards().map((card) => said(card.querySelector(".line-who")))).toEqual(["PR Reviewer", "Read by TermLoop", "Environment Verifier, uses Logs", "Approval: release captain"]);
    // A face for who answers, and the program a Team agent runs on.
    expect(cards().map((card) => card.querySelector(".line-who .face")!.classList.contains("plain"))).toEqual([false, true, false, true]);
    expect(cards().map((card) => card.querySelector(".program-mark")?.getAttribute("title") ?? null)).toEqual(["Runs on Claude", null, "Runs on Claude", null]);
    expect(host.textContent).not.toContain("Code and CI");
  });

  it("keeps a step that waits for no named branch on the line it is on", async () => {
    const long = "release/2026-12-very-long-name";
    const [first, second, ...rest] = PAYMENTS.playbook!.milestones;
    const checked = (id: string, kind: PlaybookDeterministicCheckDto["kind"], baseBranch: string | null) => ({ ...second!, id, title: id, deterministicCheck: { kind, baseBranch } });
    await show({ playbook: { ...PAYMENTS.playbook!, milestones: [first!, checked("ci", "pullRequestChecksPassing", null), checked("merged", "pullRequestMerged", null), checked("released", "changeReachedBranch", long), ...rest] } });
    expect(lines()).toHaveLength(3);
    expect(lines().map((line) => line.querySelectorAll("article").length)).toEqual([3, 1, 1]);
    expect(names()[1]).toContain(long);
  });

  it("counts the changes at their step, and beside it links each to its own page", async () => {
    await show();
    expect(answers()).toEqual(["5 passed, 1 no, 1 checking", "3 passed", "2 passed", "1 passed, 1 needs you"]);
    // Not yet is no answer, and is told apart from them.
    expect(cards().map((card) => said(card.querySelector(".line-later")))).toEqual(["2 not yet, asked again", "2 not yet, asked again", "1 not yet, asked again", ""]);
    expect(cards().map((card) => said(card.querySelector(".line-live")))).toEqual(["Reviewing #418", "", "", ""]);
    expect(said(host.querySelector(".flow-counts"))).toBe("8 changes under way, 3 need you");
    await open(0);
    // The same numbers as on the card, what waits for a person first.
    expect([...side()!.querySelectorAll(".step-group h4")].map(said)).toEqual(["No 1", "Checking 1", "Not yet 2", "Passed 5"]);
    expect(side()!.querySelector<HTMLDetailsElement>(".step-how")!.open).toBe(false);
    const first = side()!.querySelector(".step-group li")!;
    expect(said(first.querySelector(".step-change-name"))).toBe("Retry webhook delivery with jitter");
    expect(said(first.querySelector(".step-change-number"))).toBe("#409");
    expect(said(first.querySelector(".step-change-brief"))).toContain("The retry ceiling changed from 5 to 12 attempts");
    expect(first.querySelector("a")!.getAttribute("href")).toMatch(/^#\/projects\/proj-payments\/changes\//);
    expect(first.querySelector(".step-change-more p")!.textContent).toBe("Needs you, answered no");
    expect(first.querySelector(".step-change-full")!.textContent).toContain("The retry ceiling changed from 5 to 12 attempts");
    expect(first.querySelector(".step-change-links a:last-child")!.getAttribute("href")).toMatch(/^https:\/\/github\.com\/.*\/409$/);
    await show({ project: project("proj-checkout") });
    expect(answers()[0]).toContain("29 no");
    await open(0);
    const group = side()!.querySelector(".step-group")!;
    expect([said(group.querySelector("h4")), group.querySelectorAll("li").length]).toEqual(["No 29", 5]);
    await press(button("Show more, 24 left"));
    expect(group.querySelectorAll("li")).toHaveLength(25);
  });

  it("folds away the changes whose developer is off, and counts them apart", () => {
    const all = projectChanges(PAYMENTS);
    const path = changePathOf(PAYMENTS);
    const here = flowChanges(PAYMENTS, path, NOW)!.at.get("pr-review")!;
    const off = all.map((change) => change.taskId === here[0]!.taskId ? offChange(change) : change);
    const groups = stepGroups(off, here, lineCounts(off).steps.get("pr-review"), "pr-review", path);
    expect(groups.map(({ word, changes }) => `${word} ${changes.length}`)).toEqual(["Checking 1", "Not yet 2", "Passed 5", "Off for this developer 1"]);
  });

  it("opens the filtered list from a number", async () => {
    const store = new ProjectionStore(createFixtureTransport({ scenario: "viewer", latencyMs: 0 }));
    window.location.hash = "#/projects/proj-checkout?attention&list&step=pr-review";
    store.start();
    await act(async () => root.render(createElement(App, { source: store })));
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 20)); });
    expect(host.querySelectorAll('main a[href^="#/projects/proj-checkout/changes/"]')).toHaveLength(29);
    store.stop();
  });

  it("draws what an agent does as a card in the line, without a question of its own", async () => {
    await show({ project: project("proj-checkout") });
    expect(cards()).toHaveLength(1);
    expect(line(1)).toEqual([["", ["Tell Dana in Chat"]]]);
    expect(said(lines()[1]!.querySelector(".line-act"))).toContain("Tell Dana in ChatDefault agent");
    expect(host.querySelector(".line-act .line-counts")).toBeNull();
    await openEvent(1);
    // Everything the drawing does not say.
    for (const text of ["TermLoop looks every 10 minutes", "Find Dana Kaya in Chat", "Chat: find_person, send_message", "It waits and is asked again"]) expect(side()!.textContent).toContain(text);
    expect(said(event(2))).toContain("in a second PR");
    expect(line(2)[1]).toEqual(["no", ["If it differs from the first pull request, waits for you"]]);
    await openEvent(2);
    for (const text of ["otherwise an agent compares the two. This check is built in.", "Work is missingIt waits for you.", "The agent cannot tellIt waits for you."]) expect(side()!.textContent).toContain(text);
  });

  it("shows a release pull request at its line, and beside the lines what it carries", async () => {
    await show({ project: project("proj-storefront") });
    expect(said(event(1))).toContain("in a release PR");
    expect(said(event(1))).toContain("Release PR #1215: at least 2 changes, 1 ready");
    await openEvent(1);
    expect([...host.querySelectorAll(".step-release li")].map((line) => line.textContent)).toEqual([
      "#1151 Show promo banner countdown in the shopper's time zoneReady", "#1167 Move checkout to the new cart serviceNot tested yet", "Some changes could not be checked yet, so it may carry more.",
    ]);
  });

  it("tells of a second pull request for each change, named by its ticket", async () => {
    await show({ project: project("proj-billing") });
    expect(names()).toEqual(["PR opened", "Merged to development", "On master"]);
    expect(said(event(2))).toContain("in a second PR1 change4 wait for it, 3 need you");
    expect(notices()).toBe("#340 matches several changes: PAY-86, PAY-85. Decide which one it belongs to. Once it is merged, pass the step of that change by hand. TermLoop follows it as a change of its own.");
    await open(2);
    expect(side()!.querySelector(".step-change-name")!.textContent).toContain("PAY-70");
    // How changes travel is told at the start, not above the lines.
    await press(start());
    expect(side()!.textContent).toContain("Every change goes to master in a second pull request of its own. TermLoop matches the two by commits, code or ticket.");
  });

  it("states no way to the next branch until it is chosen, and offers to ask for it", async () => {
    const LABEL = "Find out how changes reach master";
    let asked = 0;
    const counting: WorkflowAssistantDto = { projectId: "proj-payments", messages: [], turn: { id: "t", messageId: "m", state: "waiting", waitReason: "countingChanges", countsChanges: true } };
    const port: Partial<WorkflowPort> = { findChangePath: async () => { asked += 1; return { ok: true, value: counting }; } };
    await show({ port });
    expect(notices()).toContain("How changes reach master is not chosen yet.");
    expect(said(event(1))).toContain("merged or picked");
    // Looking at the page starts nothing.
    expect(asked).toBe(0);
    await press(button(LABEL));
    expect(asked).toBe(1);
    expect(notices()).toContain("Counting how changes travelled in the last 90 days.");
    expect(chat().textContent).toContain("Counting how changes travelled");
    expect(button(LABEL)).toBeUndefined();
    await act(async () => root.render(null));
    await show({ admin: false });
    expect(button(LABEL)).toBeUndefined();
  });

  it("shows the numbers for the chosen path, and says when it no longer fits", async () => {
    await show({ project: project("proj-billing") });
    await press(start());
    expect(side()!.querySelector(".path-story")!.textContent).toContain("In the last 90 days 73 of 81 changes reached master in a second pull request. Counted on 21 Dec 2026.");
    await act(async () => root.render(null));
    await show({ project: project("proj-storefront") });
    const facts = () => notices();
    await press(start());
    expect(side()!.textContent).toContain("88 of 96 changes reached master in a release pull request.");
    expect(facts()).toContain("This Project now seems to give every change a pull request of its own to master: 11 pull requests since 3 Dec 2026.");
    expect(button("Find out how changes reach master")).toBeDefined();
    await act(async () => root.render(null));
    await show({ project: project("proj-storefront"), admin: false });
    expect(facts()).toContain("now seems to");
    expect(button("Find out how changes reach master")).toBeUndefined();
  });

  it("says why nothing was counted, and counts again when it is sent again", async () => {
    let asked = 0;
    const failed: WorkflowAssistantDto = {
      projectId: "proj-payments", messages: [{ id: "m", author: "admin", actor: { kind: "local" }, text: "Find out how changes reach master.", sentAtEpochMs: NOW }],
      turn: { id: "t", messageId: "m", state: "failed", failure: "changesNotCounted", countFailure: "accessRefused", countsChanges: true },
    };
    const send: WorkflowPort["send"] = async () => { throw new Error("it must count again"); };
    await show({ port: { assistant: async () => ({ ok: true, value: failed }), send, findChangePath: async () => { asked += 1; return { ok: false, message: "Busy." }; } } });
    expect(chat().textContent).toContain("Nothing was counted. GitHub does not let this server read the repository.");
    expect(chat().querySelector(".turn a")!.getAttribute("href")).toBe("#/github");
    await press(button("Send again"));
    expect(asked).toBe(1);
  });

  it("opens a step beside the lines, tells what it does, and asks the assistant about it", async () => {
    const sent: unknown[] = [];
    const talk: WorkflowAssistantDto = { projectId: "proj-mobile", messages: [] };
    const port = { send: async (...message: unknown[]) => { sent.push(message); return { ok: true as const, value: talk }; } };
    await show({ project: MOBILE, port });
    expect(side()).toBeNull();
    await open(0);
    expect(cards().map((card) => card.querySelector("h4 button")!.getAttribute("aria-pressed"))).toEqual(["true", "false", "false"]);
    expect(side()!.querySelector("h3")!.textContent).toBe("PR review");
    expect(side()!.querySelector(".step-story")!.textContent).toBe("PR Reviewer answers. While it cannot tell yet, it looks again after 10 minutes.");
    expect([...side()!.querySelectorAll(".step-exits dd")].map((exit) => exit.textContent)).toEqual(["It goes on to Merged to main.", "Code Fixer fixes the problem and pushes a commit, then the question is asked again. If that does not help, a comment is posted on the pull request, then it stops and waits for you."]);
    for (const text of ["What Code Fixer is toldResolve what", "Comments if not fixed{{step}} answered {{answer}}.", "A change comes to one step 3 times"]) expect(side()!.textContent).toContain(text);
    // Its agent may run commands, and this Project has no run environment.
    expect(side()!.querySelector(".step-note")!.textContent).toBe("Cannot run tests here Why?");
    expect(side()!.querySelector(".step-how")!.textContent).toContain("This agent runs no tests here, because the Project is not ready for them.");
    expect(forms()).toBe(0);
    await open(1);
    expect(side()!.querySelector(".step-note")).toBeNull();
    expect(side()!.textContent).toContain("TermLoop looks every 10 minutes whether the change has reached main. No agent runs.");
    await open(0);
    await press(button("Ask to change this"));
    expect(chat().textContent).toContain("About PR review");
    await write("  Stop here on a no.  ");
    await press(button("Ask"));
    expect(sent).toEqual([["proj-mobile", "Stop here on a no.", { kind: "step", id: MOBILE.playbook!.milestones[0]!.id }]]);
    expect(box().value).toBe("");
    expect(chat().textContent).not.toContain("About");
    // The page would be left on an Escape nobody took.
    const escape = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
    await act(async () => { side()!.querySelector("button")!.dispatchEvent(escape); });
    expect([side(), escape.defaultPrevented]).toEqual([null, true]);
  });

  it("says beside a step what it does after an answer, how that stands and why", async () => {
    await show({ project: MOBILE, admin: false });
    await open(1);
    const errors = side()!.querySelector(".step-actions")!;
    // As many as the cards count.
    expect(said(errors.querySelector("h4"))).toBe("Technical errors 2");
    expect([...errors.querySelectorAll(".step-action-what")].map(said)).toEqual(["Comment on yes", "Tell Dana in Chat, on yes"]);
    expect(errors.textContent).toContain("Its agent took too long and was stopped, so it may have happened.");
    expect(errors.querySelector("a")!.getAttribute("href")).toContain("#/projects/proj-mobile/changes/task-push");
    expect(errors.querySelector("button")).toBeNull();
    // What is over is there too, folded.
    const done = side()!.querySelector<HTMLDetailsElement>("details.step-actions")!;
    expect([said(done.querySelector("summary")), done.open]).toEqual(["Done 1", false]);
    expect(done.textContent).toContain("Wrote Dana Kaya a direct message");
    // One at work leads to its agent.
    const runtime = MOBILE.runtime!;
    const running = runtime.actionRuns!.map((run) => run.id === "act-push" ? { ...run, state: "running" as const, reason: undefined, finishedAtEpochMs: undefined } : run);
    await show({ project: { ...MOBILE, runtime: { ...runtime, actionRuns: running as NonNullable<typeof runtime.actionRuns> } }, admin: false });
    expect([...side()!.querySelectorAll(".step-actions > :first-child")].map(said)).toEqual(["Technical error 1", "Running 1", "Done 1"]);
    const watch = [...side()!.querySelectorAll("a")].find((link) => link.textContent === "Watch the agent")!;
    expect(watch.getAttribute("href")).toBe("#/runs/proj-mobile/action/act-push");
  });

  it("opens what a card behind an answer does, not the step before it", async () => {
    await show({ project: MOBILE });
    const tell = () => beside(1).querySelectorAll<HTMLElement>(".line-act h4 button")[1]!;
    await press(tell());
    expect(said(side()!.querySelector("h3"))).toBe("Tell Dana in Chat");
    expect([tell().getAttribute("aria-pressed"), cards()[1]!.querySelector("h4 button")!.getAttribute("aria-pressed")]).toEqual(["true", "false"]);
    // Only its own runs, not those of the comment beside it.
    expect([...side()!.querySelectorAll(".step-actions > :first-child")].map(said)).toEqual(["Technical error 1", "Done 1"]);
    expect(said(side()!.querySelector(".step-told summary"))).toBe("What the default agent is told");
    expect(button("Run trial")).toBeUndefined();
    await press(button("Merged to main"));
    expect(said(side()!.querySelector("h3"))).toBe("Merged to main");

    await press(beside(0).querySelector<HTMLElement>(":scope > .line-ways > .line-way:last-child .line-act h4 button")!);
    expect(said(side()!.querySelector("h3"))).toBe("Fix it");
    expect(side()!.textContent).toContain("Code FixerRuns after a no at PR review");
    expect(side()!.textContent).toContain("What Code Fixer is told");
  });

  it("runs the trial of an action for real, and no card counts it", async () => {
    const tried: unknown[] = [];
    const onRunActionTrial: RunActionTrial = async (at) => { tried.push(at); return null; };
    const step = MOBILE.playbook!.milestones[1]!.id;
    const tell = () => beside(1).querySelectorAll<HTMLElement>(".line-act h4 button")[1]!;
    await show({ project: MOBILE, onRunActionTrial });
    await press(tell());
    await press(button("Run trial"));
    const form = side()!.querySelector(".step-trial-form")!;
    expect(form.textContent).toContain("The agent really does it. The change does not move.");
    const taskId = form.querySelector("select")!.value;
    await press(form.querySelector("button")!);
    expect(tried).toEqual([{ projectId: "proj-mobile", taskId, milestoneId: step, answer: "yes", kind: "agent" }]);

    const before = [...host.querySelectorAll(".line-card")].map(said);
    const trial = { id: "try-1", taskId, milestoneId: step, milestoneTitle: "Merged", kind: "agent" as const, answer: "yes" as const, name: "Tell Dana in Chat", headCommit: "a".repeat(40), state: "done" as const, createdAtEpochMs: NOW - 90_000, finishedAtEpochMs: NOW - 60_000, message: "Told Dana.", pullRequests: [{ number: 12, url: "https://github.com/a/b/pull/12" }] };
    const project = { ...MOBILE, runtime: { ...MOBILE.runtime!, actionTrials: [trial, { ...trial, id: "other", kind: "comment" as const }] } };
    await show({ project, onRunActionTrial });
    expect([...host.querySelectorAll(".line-card")].map(said)).toEqual(before);
    const tests = side()!.querySelector(".step-trials")!;
    expect([...tests.querySelectorAll(".step-action-what")].map(said)).toEqual(["Done1m ago"]);
    expect(tests.textContent).toContain("Told Dana.");
    expect([...tests.querySelectorAll("a")].map((link) => link.getAttribute("href")).slice(1)).toEqual(["#/runs/proj-mobile/action/try-1", "https://github.com/a/b/pull/12"]);
    // A fixer has no trial.
    await press(beside(0).querySelector<HTMLElement>(":scope > .line-ways > .line-way:last-child .line-act h4 button")!);
    expect(button("Run trial")).toBeUndefined();
  });

  it("runs the trial of a step with a chosen change, says whether it counts, and shows what came of it", async () => {
    const tried: unknown[] = [];
    let answer: string | null = "Running the trial failed: a trial of this is at work right now";
    const onRunStepTrial: RunStepTrial = async (at) => { tried.push(at); return answer; };
    const step = MOBILE.playbook!.milestones[0]!.id;
    await show({ project: MOBILE, onRunStepTrial });
    await open(0);
    expect(side()!.querySelector(".step-trials, .step-trial-form")).toBeNull();
    await press(button("Run trial"));
    const form = side()!.querySelector(".step-trial-form")!;
    const choice = form.querySelector("select")!;
    const last = choice.options[choice.options.length - 1]!.value;
    await act(async () => { choice.value = last; choice.dispatchEvent(new Event("change", { bubbles: true })); });
    expect(form.textContent).toContain("The answer is only shown. The change does not move.");
    await press(form.querySelector("button")!);
    expect(tried).toEqual([{ projectId: "proj-mobile", taskId: last, milestoneId: step }]);
    expect(said(form.querySelector("[role=alert]"))).toContain("at work right now");
    answer = null;
    await press(form.querySelector("button")!);
    expect(form.querySelector("[role=alert]")).toBeNull();

    const counts = cards().map(said);
    const trial = { id: "t2", milestoneId: step, taskId: last, taskTitle: "As it was", outcome: "inProgress" as const, startedAtEpochMs: NOW - 60_000, hasRun: true };
    const over = { ...trial, id: "t1", taskId: "gone", outcome: "blocked" as const, finishedAtEpochMs: NOW - 5 * 60_000, evidence: "No test for it." };
    const failed = { ...over, id: "t0", outcome: "failed" as const, hasRun: false, evidence: "Every work folder is in use." };
    const project = { ...MOBILE, runtime: { ...MOBILE.runtime!, stepTrials: [trial, over, failed, { ...over, id: "other", milestoneId: "another" }] } };
    await show({ project, onRunStepTrial });
    // A trial that did not count is no answer: no card counts it.
    expect(cards().map(said)).toEqual(counts);
    const tests = side()!.querySelector(".step-trials")!;
    expect([...tests.querySelectorAll(".step-action-what")].map(said)).toEqual(["Running1m ago", "No, did not count5m ago", "Did not finish, did not count5m ago"]);
    expect([...tests.querySelectorAll("a")].filter((link) => /agent|run/.test(said(link))).map((link) => [said(link), link.getAttribute("href")])).toEqual([["Watch the agent", "#/runs/proj-mobile/check/t2"], ["See the run", "#/runs/proj-mobile/check/t1"]]);
    expect(tests.querySelector("details")!.textContent).toContain("No test for it.As it was");
    expect((button("Running…") as HTMLButtonElement).disabled).toBe(true);

    // TermLoop itself answers this one, and a viewer only sees the trials.
    await open(1);
    expect(button("Run trial")).toBeUndefined();
    await show({ project, admin: false });
    await open(0);
    expect(side()!.querySelector(".step-trials")).not.toBeNull();
    expect(button("Run trial")).toBeUndefined();
  });

  it("lets a viewer look at everything and ask for nothing", async () => {
    await show({ project: MOBILE, admin: false });
    await open(0);
    expect(side()!.textContent).toContain("What PR Reviewer is asked");
    for (const text of ["Ask to change this", "Ask", "Apply", "Discard", "Clear", "Add a step"]) expect(button(text)).toBeUndefined();
    expect(host.querySelector("textarea, .line-empty button")).toBeNull();
    expect(chat().textContent).toContain("Only an admin can ask for changes.");
    expect(host.querySelector(".chat-start")).toBeNull();
  });

  it("shows all of what a step asks and tells its fixer, and what a fixer without a task of its own does", async () => {
    const long = `Write tests.\n${"- One more rule.\n".repeat(300)}The end.`;
    const [first, ...rest] = MOBILE.playbook!.milestones;
    const step = { ...first!, completeWhen: `${"x".repeat(9_000)} asked` };
    await show({ project: MOBILE, playbook: { ...MOBILE.playbook!, milestones: [{ ...step, fixerJob: { name: "Write tests", instructions: long } }, ...rest] } });
    await open(0);
    const told = () => new Map([...host.querySelectorAll(".step-told")].map((part) => [part.querySelector("summary")!.textContent, part.querySelector("p")!.textContent]));
    expect(told().get("What PR Reviewer is asked")).toBe(step.completeWhen);
    expect(told().get("What Code Fixer is told")).toBe(long);
    await show({ project: MOBILE });
    expect(told().get("What Code Fixer is told")).toBe("Resolve what the answering agent reported, and nothing else");
  });

  it("starts the fitting sentence in a step, and sends nothing", async () => {
    const sent: string[] = [];
    await show({ port: { send: async (_project, text) => { sent.push(text); return { ok: false, message: "" }; } } });
    await open(0);
    const offers = [...side()!.querySelectorAll<HTMLElement>(".step-add li button")];
    const named = offers.map((offer) => offer.querySelector("strong")?.textContent ?? offer.textContent);
    expect(named).toEqual(["Tests cover the change?", "Write missing tests", "CI is green", "Comment on the pull request", "Release note written", "Something else", "Something else, after a no"]);
    await press(offers[2]!);
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 5)); });
    expect(document.activeElement).toBe(box());
    expect(box().value).toBe('After "PR review", wait for "CI is green".');
    await press(offers.at(-2)!);
    expect(box().value).toBe('After "PR review", wait for "CI is green".\nAfter "PR review", ');
    await write("");
    await press(offers.at(-1)!);
    expect(box().value).toBe('When "PR review" says no, ');
    expect(sent).toEqual([]);
  });

  it("says so when a proposal's Jobs cannot be compared", async () => {
    const jobs: WorkflowPort["jobs"] = async () => ({ ok: false, message: "Reading the Jobs failed." });
    const proposal: WorkflowProposalDto = { ...fixtureProposal(PAYMENTS.playbook), content: { removedJobIds: ["job-release-note"] } };
    await show({ port: { jobs, assistant: async () => ({ ok: true, value: { projectId: "proj-payments", messages: [], proposal } }) } });
    expect(host.querySelector(".workflow-side [role=alert]")!.textContent).toBe("Reading the Jobs failed.");
  });
});

describe("a proposal", () => {
  const PROPOSAL = fixtureProposal(PAYMENTS.playbook);
  const talk = (proposal: WorkflowProposalDto): Partial<WorkflowPort> => ({ assistant: async () => ({ ok: true, value: { projectId: "proj-payments", messages: [], proposal } }) });

  it("is drawn in the same rows, marked in words, beside the workflow as it is", async () => {
    await show({ port: talk(PROPOSAL) });
    expect(cards()).toHaveLength(5);
    expect(cards().map((card) => said(card.querySelector(".mark-word")))).toEqual(["", "+Added", "", "", ""]);
    expect(cards()[1]!.className).toContain("is-added");
    // What is new as a whole is not called changed in part.
    expect(drawn(beside(1)).at(-1)).toEqual(["no", ["Write missing tests"]]);
    expect(said(beside(1).querySelector(":scope > .line-ways > .line-way:last-child"))).toBe("noWrite missing testsTest WriterChanges code in DockerThen it is asked again");
    expect(button("Add a step")).toBeUndefined();
    // Everything it would change is open without a click.
    expect(side()!.getAttribute("aria-label")).toBe("All changes");
    await press(button("Current"));
    expect(cards()).toHaveLength(4);
    expect(host.querySelector(".lines .mark-word")).toBeNull();
  });

  it("forks to everything one answer sets off, with the added and the removed beside each other", async () => {
    const ledger = project("proj-ledger");
    const no = (...leads: string[]) => ["no", ...leads.map((name) => [name])];
    await show({ project: ledger, port: talk(fixtureCommentProposal(ledger.playbook!)) });
    expect(line(1)).toEqual([["", ["Deployed to dev?",
      ["yes", ["Real usage without errors?", ["yes", ["Open a PR to master"]], no("Open a fix PR", "Comment on the pull request", "Message the developer")]],
      no("Open a fix PR", "Message the developer"),
    ]]]);
    expect([...lines()[1]!.querySelectorAll(".mark-word")].map((mark) => mark.textContent)).toEqual(["+Added", "−Removed"]);
    // With the keyboard, the whole yes comes before the no.
    expect([...lines()[1]!.querySelectorAll("h4 button")].map(said).slice(0, 3)).toEqual(["Deployed to dev?", "Real usage without errors?", "Open a PR to master"]);
  });

  it("marks an action it adds or removes on the action, not on its step", async () => {
    const proposal = fixtureActProposal(PAYMENTS.playbook!);
    await show({ port: talk(proposal) });
    const marked = () => [...host.querySelectorAll(".lines .mark-word")].map((mark) => [said(mark.closest(".line-act")?.querySelector(".line-act-name")), mark.textContent]);
    expect(marked()).toEqual([["Tell Lee in Chat", "+Added"]]);
    const acting = { ...PAYMENTS.playbook!, milestones: PAYMENTS.playbook!.milestones.map((step, index) => index ? step : { ...step, onYesActions: proposal.content.workflow!.steps[0]!.onYesActions! }) };
    const without: WorkflowProposalDto = { ...proposal, attention: [], content: { workflow: { ...proposal.content.workflow!, steps: proposal.content.workflow!.steps.map(({ onYesActions: _gone, ...step }) => step) } } };
    await act(async () => root.render(null));
    await show({ playbook: acting, port: talk(without) });
    expect(marked()).toEqual([["Tell Lee in Chat", "−Removed"]]);
  });

  it("says what applying allows, and that work on GitHub is seen by everyone", async () => {
    await show({ port: talk(fixtureGitHubProposal(PAYMENTS.playbook!)) });
    expect([...host.querySelectorAll(".proposal-allows li")].map(said)).toEqual(["Chat: send message, create channel", "Everything in New Relic, once it is connected"]);
    expect(said(host.querySelector(".proposal-attention"))).toBe('Acts outside TermLoop when "PR review" is answered yes: Claude does "Approve and tell the team" with the repository and GitHub; Chat: send_message, create_channel. Everyone who can see the repository sees what it does.');
    expect(host.querySelectorAll(".proposal input")).toHaveLength(0);
    await act(async () => root.render(null));
    await show({ port: talk(PROPOSAL) });
    expect(host.querySelector(".proposal-allows")).toBeNull();
  });

  it("calls out who may write code, and shows the agent's instructions before Apply", async () => {
    await show({ port: talk(PROPOSAL) });
    expect(host.querySelector(".proposal-attention")!.textContent).toBe("New agent Test Writer may write code and have it pushed to pull requests.");
    expect(host.querySelector(".proposal-changes")!.textContent).toContain(PROPOSAL.content.teamAgents![0]!.instructions);
    expect(host.querySelectorAll(".button.primary")).toHaveLength(1);
    await press(host.querySelector<HTMLElement>('[aria-label="Close details"]')!);
    expect(side()).toBeNull();
    await press(button("All changes"));
    expect(side()!.querySelector(".proposal-changes")).not.toBeNull();
  });

  it("shows the way to the next branch before and after", async () => {
    await show({ port: talk(fixturePathProposal(PAYMENTS.playbook!)) });
    expect(notices()).toContain("Before: Not chosen.");
    expect(notices()).toContain("Every change goes to master in a second pull request of its own.");
    expect(said(event(1))).toContain("in a second PR");
    expect(host.querySelector(".proposal-changes")!.textContent).toContain("How changes reach the next branch");
    await press(button("Current"));
    expect(said(event(1))).toContain("merged or picked");
  });

  it("is applied or discarded only on a click", async () => {
    const asked: string[] = [];
    const answer = (what: string) => async (_project: string, id: string) => { asked.push(`${what} ${id}`); return { ok: false as const, message: "Said no.", standing: { projectId: "proj-payments", messages: [], proposal: { ...PROPOSAL, movedOn: true } } }; };
    await show({ port: { ...talk(PROPOSAL), apply: answer("apply"), discard: answer("discard"), send: async (_project, text) => { asked.push(text); return { ok: false, message: "" }; } } });
    expect(asked).toEqual([]);
    await press(button("Apply"));
    expect(asked).toEqual(["apply proposal-tests"]);
    expect(chat().querySelector("[role=alert]")!.textContent).toBe("Said no.");
    // The refusal said the workflow moved on: it can be redone, not applied.
    expect(button("Apply")).toBeUndefined();
    await press(button("Have it redone"));
    expect(asked[1]).toContain("Make the same proposal again");
    await press(button("Discard"));
    expect(asked[2]).toBe("discard proposal-tests");
  });

  it("offers a viewer no decision", async () => {
    await show({ admin: false, port: talk(PROPOSAL) });
    expect(host.querySelector(".proposal")!.textContent).toContain("Ask for tests after the review");
    for (const text of ["Apply", "Discard", "Have it redone"]) expect(button(text)).toBeUndefined();
  });

  it("draws a first workflow where there is none", async () => {
    await show({ playbook: null, port: talk(fixtureProposal(null)) });
    expect(cards()).toHaveLength(1);
    expect(button("Current")).toBeUndefined();
  });
});

describe("the conversation", () => {
  const asked = { id: "m1", author: "admin" as const, text: "Add <b>CI</b>", sentAtEpochMs: NOW };
  const standing = (turn: WorkflowAssistantDto["turn"] | null, more: Partial<WorkflowAssistantDto> = {}): Partial<WorkflowPort> => ({ assistant: async () => ({ ok: true, value: { projectId: "proj-payments", messages: [asked], ...(turn ? { turn } : {}), ...more } }) });

  it("starts with examples that only fill the box and focus it", async () => {
    const sent: string[] = [];
    await show({ port: { send: async (_project, text) => { sent.push(text); return { ok: false, message: "" }; } } });
    expect(chat().querySelector(".chat-panel")).toBeNull();
    await press(button("Examples"));
    expect(chat().querySelectorAll(".chat-start button")).toHaveLength(4);
    await press(button("Wait for green CI before the review."));
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 5)); });
    expect(box().value).toBe("Wait for green CI before the review.");
    expect(document.activeElement).toBe(box());
    expect(sent).toEqual([]);
    await act(async () => root.render(null));
    await show({ port: standing(null) });
    await press(button("Conversation"));
    expect(chat().querySelector(".chat-start")).toBeNull();
    await show({ playbook: null });
    expect(host.textContent).toContain("No workflow yet. Ask the assistant for a first one.");
  });

  it("starts about an agent, or about a new one, when it was opened for that", async () => {
    await show({ ask: { kind: "teamAgent", id: "pr-reviewer" } });
    expect(chat().textContent).toContain("About PR Reviewer");
    await act(async () => root.render(null));
    await show({ ask: "new-agent" });
    expect(box().value).toBe("Add an agent that ");
    await act(async () => root.render(null));
    await show({ ask: { kind: "teamAgent", id: "gone" } });
    expect(chat().textContent).not.toContain("About");
  });

  it("takes one message at a time, and can be stopped", async () => {
    const cancelled: string[] = [];
    await show({ port: { ...standing({ id: "t1", messageId: "m1", state: "working" }), cancel: async (_project, id) => { cancelled.push(id); return { ok: true, value: { projectId: "proj-payments", messages: [asked], turn: { id, messageId: "m1", state: "cancelled" } } }; } } });
    expect(chat().querySelector("[role=status]")!.textContent).toContain("Reading the workflow");
    await write("More");
    expect(button("Ask").disabled).toBe(true);
    await press(button("Cancel"));
    expect(cancelled).toEqual(["t1"]);
    expect(chat().textContent).toContain("Cancelled.");
    expect(button("Ask").disabled).toBe(false);
  });

  it("says why there is no answer, and sends the same message again", async () => {
    const sent: string[] = [];
    const send: WorkflowPort["send"] = async (_project, text) => { sent.push(text); return { ok: false, message: "Busy." }; };
    await show({ port: { ...standing({ id: "t1", messageId: "m1", state: "failed", failure: "signInMissing" }), send } });
    const alert = chat().querySelector("[role=alert]")!;
    expect(alert.textContent).toContain("It may not be signed in on the server.");
    expect(alert.querySelector("a")!.getAttribute("href")).toBe(routeHref({ view: "teamRuntimes" }));
    await press(button("Send again"));
    expect(sent).toEqual(["Add <b>CI</b>"]);
    for (const [failure, text] of [["serverRestarted", "The server restarted"], ["proposalInvalid", "could not make a proposal the server accepts. Step 2 leads nowhere"], ["timedOut", "took too long"]] as const) {
      await act(async () => root.render(null));
      await show({ port: standing({ id: "t1", messageId: "m1", state: "failed", failure, ...(failure === "proposalInvalid" ? { detail: "Step 2 leads nowhere" } : {}) }) });
      expect(chat().textContent).toContain(text);
    }
  });

  it("shows what anybody wrote as text", async () => {
    await show({ port: standing(null, { messages: [asked, { id: "m2", author: "assistant", text: "<img src=x>\u202e done", sentAtEpochMs: NOW }] }) });
    await press(button("Conversation"));
    expect(chat().querySelector("b, img")).toBeNull();
    expect(chat().textContent).toContain("<img src=x> done");
  });

  it("does not send a message the server would find too long", async () => {
    await show();
    await write("ş".repeat(2_049));
    expect(chat().textContent).toContain("This message is too long.");
    expect(button("Ask").disabled).toBe(true);
  });
});

describe("in the dashboard", () => {
  const wait = (ms: number) => act(async () => { await new Promise((resolve) => setTimeout(resolve, ms)); });
  const go = (hash: string) => act(async () => { window.location.hash = hash; window.dispatchEvent(new Event("hashchange")); });

  it("asks, applies and restores in the fixture, end to end", async () => {
    const store = new ProjectionStore(createFixtureTransport({ scenario: "admin", latencyMs: 0 }));
    window.location.hash = routeHref({ view: "workflow", projectId: "proj-payments", ask: "new-agent" });
    vi.useFakeTimers();
    try {
      const wait = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
      store.start();
      await act(async () => root.render(createElement(App, { source: store })));
      await wait(50);
      await write("Ask whether tests cover the change.");
      await press(button("Ask"));
      expect(chat().textContent).toContain("Reading the workflow");
      // The page asks again by itself until the turn has ended.
      await wait(8_000);
      const titles = () => store.getState().snapshot!.projects.find((value) => value.project.id === "proj-payments")!.playbook!.milestones.map((step) => step.title);
      const before = titles();
      expect(host.querySelector(".proposal")).not.toBeNull();
      await press(button("Apply"));
      await wait(50);
      expect(titles()).toEqual([before[0], "Tests cover the change?", ...before.slice(1)]);
      expect(store.getState().snapshot!.teamAgents!.agents.map((agent) => agent.name)).toContain("Test Writer");
      expect(host.querySelector(".proposal")).toBeNull();
      // Restoring asks first, and leaves the agent there.
      await press([...host.querySelectorAll<HTMLElement>(".lines .line-event button")][0]!);
      await wait(50);
      await press(button("Restore"));
      expect(titles()).toHaveLength(before.length + 1);
      expect(host.textContent).toContain("Jobs and agents stay as they are now.");
      await press(button("Restore these steps"));
      await wait(50);
      expect(titles()).toEqual(before);
      expect(store.getState().snapshot!.teamAgents!.agents.map((agent) => agent.name)).toContain("Test Writer");
    } finally {
      store.stop();
      vi.useRealTimers();
    }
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
    // Why is said once, at its step, and as text.
    expect(note.textContent).not.toContain("tr-TR");
    const why = host.querySelector(".path-step.current .evidence")!;
    expect(why.textContent).toContain("<b>tr-TR</b>");
    expect(why.querySelector("b")).toBeNull();
    expect(host.querySelector(".route-note")!.textContent).toContain("Its path: PR review");
    expect(host.querySelector(".path-step.current")!.textContent).toContain("Stopped here");
    expect([...host.querySelectorAll(".path-step .kind-badge")].map((badge) => badge.textContent)).toEqual(["Agent", "Branch", "Agent"]);
    // What its step did about the answer, and why another could not.
    const did = host.querySelector('[aria-label="What this step did"]')!;
    expect(did.textContent).toContain("PostedComment on no");
    expect(did.querySelector("a")!.getAttribute("href")).toBe("https://github.com/acme/mobile-app/pull/238#issuecomment-1001");
    await go(routeHref({ view: "change", projectId: "proj-mobile", taskId: "task-push" }));
    await wait(20);
    expect(host.querySelector('[aria-label="What this step did"]')!.textContent).toMatch(/Technical errorComment on yes.*never posted with the server's own login/);
    store.stop();
  });

  it("shows what an agent did outside, and runs an unclear one again only for an admin", async () => {
    const open = async (scenario: "admin" | "viewer", taskId: string) => {
      const store = new ProjectionStore(createFixtureTransport({ scenario, latencyMs: 0 }));
      window.location.hash = routeHref({ view: "change", projectId: "proj-mobile", taskId });
      store.start();
      await act(async () => root.render(createElement(App, { key: `${scenario}-${taskId}`, source: store })));
      await wait(20);
      return store;
    };
    const did = () => host.querySelector('[aria-label="What this step did"]')!;
    let store = await open("viewer", "task-dark");
    expect(did().textContent).toContain("DoneTell Dana in Chat, on yes");
    expect(did().textContent).toContain("Wrote Dana Kaya a direct message");
    store.stop();
    store = await open("viewer", "task-push");
    expect(did().textContent).toMatch(/Technical errorTell Dana in Chat, on yes.*so it may have happened/);
    expect(did().querySelector("button")).toBeNull();
    store.stop();
    store = await open("admin", "task-push");
    expect(did().textContent).toContain("trying again does it twice");
    await press(did().querySelector("button")!);
    await wait(250);
    expect(did().textContent).toContain("WaitingTell Dana in Chat");
    expect(did().querySelector("button")).toBeNull();
    store.stop();
  });
});
