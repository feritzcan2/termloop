// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PlaybookDeterministicCheckDto, PlaybookDto, WorkflowAssistantDto, WorkflowProposalDto } from "@termloop/contract/current";
import { ProjectionStore } from "../src/renderer/state/projection-store.js";
import { routeHref, type WorkflowAsk } from "../src/renderer/state/route.js";
import type { WorkflowPort } from "../src/renderer/state/workflow.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { fixtureActProposal, fixturePathProposal, fixtureProposal, fixtureWorkflow } from "../src/renderer/transport/fixture/fixture-workflow.js";
import { createFixtureTransport } from "../src/renderer/transport/fixture/fixture-transport.js";
import { App } from "../src/renderer/ui/App.js";
import { FindAfterSetup } from "../src/renderer/ui/PathFacts.js";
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

type Shown = Readonly<{ project?: typeof PAYMENTS; playbook?: PlaybookDto | null; admin?: boolean; port?: Partial<WorkflowPort>; ask?: WorkflowAsk }>;

/** The page over the fixture, with an assistant that stands as `port` says. */
async function show(options: Shown = {}) {
  const project = options.project ?? PAYMENTS;
  const playbook = options.playbook === undefined ? project.playbook : options.playbook;
  const admin = options.admin ?? true;
  const port: WorkflowPort = {
    ...fixtureWorkflow({ admin: true, actor: { kind: "local" }, playbookOf: () => playbook, putPlaybook: () => {}, putAgents: () => {}, now: () => NOW, answerAfterMs: 60_000 }),
    ...options.port,
  };
  await act(async () => root.render(createElement(WorkflowView, { project: { ...project, playbook }, agents: AGENTS, access: { port, admin, connected: true }, ask: options.ask, now: NOW })));
}

const cards = () => [...host.querySelectorAll<HTMLElement>(".flow-steps > li")];
const zones = () => [...host.querySelectorAll(".flow-zone > strong")].map((zone) => zone.textContent);
const start = () => host.querySelector<HTMLElement>(".flow-node.start")!;
/** What stands beside the flow, if anything. */
const side = () => host.querySelector<HTMLElement>(".workflow-side");
const notices = () => host.querySelector(".flow-notices")?.textContent ?? "";
/** The words of everything drawn at a step. */
const texts = (at: number) => [...cards()[at]!.querySelectorAll(".flow-text")].map((text) => [...text.querySelectorAll("strong, small")].map((line) => line.textContent));
const button = (text: string) => [...host.querySelectorAll("button")].find((value) => value.textContent === text)!;
const press = (value: HTMLElement) => act(async () => value.click());
const open = (step: number) => press(cards()[step]!.querySelector("button")!);
const box = () => host.querySelector<HTMLTextAreaElement>(".chat textarea")!;
const chat = () => host.querySelector(".chat")!;
const write = (text: string) => act(async () => {
  Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(box(), text);
  box().dispatchEvent(new Event("input", { bubbles: true }));
});
/** Every control that could change something by hand. */
const forms = () => host.querySelectorAll("input, select, .workflow-side textarea").length;

describe("the flow", () => {
  it("draws the branches as zones, each step as a node, and says where every answer leads", async () => {
    await show({ project: MOBILE, admin: false });
    expect(zones()).toEqual(["Pull request", "main"]);
    expect(start().getAttribute("aria-label")).toBe("PR opened, to main. How changes travel");
    expect(texts(1)[0]).toEqual(["Merged", "to main"]);
    const said = cards().map((card) => document.getElementById(card.querySelector("button")!.getAttribute("aria-describedby")!)!.textContent!);
    expect(said[0]).toContain("If yes: Merged to main. If no: Code Fixer pushes a commit and the question is asked again. If it is still no: posts a comment on the pull request, then Stopped, needs a person.");
    expect(said[0]).toContain("Uses: Reads the repository, the pull request and its CI results.");
    expect(said[1]).toContain('If yes: posts a comment on the pull request, then Shipped to TestFlight. After a yes, Claude does "Tell Dana in Chat" outside TermLoop; the change does not wait for it. If no: wait, ask again.');
    expect(said[2]).toContain("If yes: Done. If no: PR review.");
    // A no: a fixer and a stop, nothing for a merge, a way back.
    expect(texts(0)).toContainEqual(["Fix the problem", "Code Fixer", "then it is asked again"]);
    expect(cards()[0]!.querySelector(".flow-stop")).not.toBeNull();
    expect(cards()[1]!.querySelector(".flow-word.no")).toBeNull();
    expect([...host.querySelectorAll(".flow-world > div > .flow-word.no")].map((word) => word.textContent)).toEqual(["back to PR review"]);
    expect(host.textContent!).not.toMatch(/evaluator|milestone|gate\b/i);
  });

  it("tells who answers a step by more than colour", async () => {
    await show();
    expect(cards().map((_, at) => texts(at)[0])).toEqual([["PR review", "PR Reviewer"], ["Merged", "to development"], ["Verified on dev", "Environment Verifier"], ["Reached master"], ["Verified in production", "Approval: release captain"]]);
    expect(cards().map((card) => card.querySelector("button")!.getAttribute("aria-label")!.endsWith("at work now"))).toEqual([true, false, false, false, false]);
    // What an agent can use hangs at its own node only.
    expect(cards().map((card) => [...card.querySelectorAll(".flow-tool-name")].map((name) => name.textContent))).toEqual([["Code and CI"], [], ["Code and CI", "Logs"], [], []]);
  });

  it("keeps a step that waits for no named branch on the branch it is on", async () => {
    const long = "release/2026-12-very-long-name";
    const [first, second, ...rest] = PAYMENTS.playbook!.milestones;
    const checked = (id: string, kind: PlaybookDeterministicCheckDto["kind"], baseBranch: string | null) => ({ ...second!, id, title: id, deterministicCheck: { kind, baseBranch } });
    await show({ playbook: { ...PAYMENTS.playbook!, milestones: [first!, checked("ci", "pullRequestChecksPassing", null), checked("merged", "pullRequestMerged", null), checked("released", "changeReachedBranch", long), ...rest] } });
    expect([1, 2, 3].map((at) => texts(at)[0])).toEqual([["ci", "read by TermLoop"], ["merged", "read by TermLoop"], ["released", `to ${long}`]]);
    expect(zones()).toEqual(["Pull request", long, "master"]);
  });

  const badges = () => cards().map((card) => { const node = card.querySelector(".flow-node")!; return [node.querySelector(".flow-badge")?.textContent ?? null, /tone-(\w+)/.exec(node.className)![1]]; });

  it("counts the changes at their node, and beside it links each to its own page", async () => {
    await show();
    expect(badges()).toEqual([["4", "no"], ["1", "needs"], ["1", "good"], [null, "good"], ["1", "needs"]]);
    expect(cards()[1]!.querySelector(".flow-word.waiting")!.textContent).toBe("2 waiting");
    expect(host.querySelector(".flow-counts")!.textContent).toBe("8 changes in the flow, 3 need you");
    await open(0);
    expect([...side()!.querySelectorAll(".step-changes h4 a")].map((link) => [link.textContent, link.getAttribute("href")])).toEqual([["4 here", "#/projects/proj-payments?list&step=pr-review"], ["1 needs you", "#/projects/proj-payments?attention&list&step=pr-review"]]);
    const first = side()!.querySelector(".step-changes li")!;
    expect(first.querySelector("a")!.textContent).toBe("#409 Retry webhook delivery with jitter");
    expect(first.querySelector("a")!.getAttribute("href")).toMatch(/^#\/projects\/proj-payments\/changes\//);
    expect(first.querySelector(".step-change-state")!.textContent).toBe("Needs you, answered no");
    expect(first.querySelector(".step-change-reason")!.textContent).toContain("The retry ceiling changed from 5 to 12 attempts");
    expect(first.querySelector(".step-change-pull")!.getAttribute("href")).toMatch(/^https:\/\/github\.com\/.*\/409$/);
    await show({ project: project("proj-checkout") });
    expect(badges()[0]).toEqual(["30", "no"]);
    await open(0);
    expect(side()!.querySelectorAll(".step-changes li")).toHaveLength(20);
    expect(side()!.textContent).toContain("All 30");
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

  it("draws what an agent does after an answer as an agent, with its own tools, that opens its step", async () => {
    await show({ project: project("proj-checkout") });
    const merge = cards()[1]!;
    const action = merge.querySelector<HTMLElement>(".flow-node.item")!;
    expect([...action.querySelectorAll("strong, small")].map((line) => line.textContent)).toEqual(["Tell Dana in Chat", "Acts, no answer"]);
    expect(action.getAttribute("aria-label")).toBe("Tell Dana in Chat, Acts, no answer. After a yes at Merged");
    expect([...merge.querySelectorAll(".flow-tool-name")].map((name) => name.textContent)).toEqual(["Chat"]);
    // Read after the merge as well.
    expect(merge.querySelector(".flow-node.small")!.compareDocumentPosition(action) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    await press(action);
    // Everything the drawing does not say.
    for (const text of ["TermLoop looks every 10 minutes", "Find Dana Kaya in Chat", "Chat: find_person, send_message", "It waits and is asked again"]) expect(side()!.textContent).toContain(text);
    expect(texts(2)[0]).toEqual(["Merged", "in a second PR", "must match the first", "if it differs: waits for you"]);
    await open(2);
    for (const text of ["otherwise an agent compares the two. This check is built in.", "Work is missingIt waits for you.", "The agent cannot tellIt waits for you."]) expect(side()!.textContent).toContain(text);
  });

  it("shows a release pull request at its merge, and beside the flow what it carries", async () => {
    await show({ project: project("proj-storefront") });
    expect(texts(3)[0]!.slice(1)).toEqual(["in release PR #1215", "at least 2 changes, 1 ready"]);
    await open(3);
    expect([...host.querySelectorAll(".step-release li")].map((line) => line.textContent)).toEqual([
      "#1151 Show promo banner countdown in the shopper's time zoneReady", "#1167 Move checkout to the new cart serviceNot tested yet", "Some changes could not be checked yet, so it may carry more.",
    ]);
  });

  it("draws a second pull request for each change, named by its ticket", async () => {
    await show({ project: project("proj-billing") });
    expect(zones()).toEqual(["Pull request", "development", "master"]);
    expect(badges()[3]).toEqual(["3", "needs"]);
    expect(cards()[3]!.querySelector(".flow-word.waiting")!.textContent).toBe("4 waiting");
    expect(notices()).toBe("#340 matches several changes: PAY-86, PAY-85. Decide which one it belongs to. Once it is merged, pass the step of that change by hand. TermLoop follows it as a change of its own.");
    await open(4);
    expect(side()!.querySelector(".step-change-title")!.textContent).toContain("PAY-70");
    // How changes travel is told at the start, not above the flow.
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
    expect(texts(3)[0]).toEqual(["Reached master"]);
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

  it("opens a step beside the flow, tells what it does, and asks the assistant about it", async () => {
    const sent: unknown[] = [];
    const talk: WorkflowAssistantDto = { projectId: "proj-mobile", messages: [] };
    const port = { send: async (...message: unknown[]) => { sent.push(message); return { ok: true as const, value: talk }; } };
    await show({ project: MOBILE, port });
    expect(side()).toBeNull();
    await open(0);
    expect(cards().map((card) => card.querySelector("button")!.getAttribute("aria-pressed"))).toEqual(["true", "false", "false"]);
    expect(side()!.querySelector("h3")!.textContent).toBe("PR review");
    expect(side()!.querySelector(".step-story")!.textContent).toBe("PR Reviewer answers. While it cannot tell yet, it looks again after 10 minutes.");
    expect([...side()!.querySelectorAll(".step-exits dd")].map((exit) => exit.textContent)).toEqual(["It goes on to Merged to main.", "Code Fixer fixes the problem and pushes a commit, then the question is asked again. If that does not help, a comment is posted on the pull request, then it stops and waits for you."]);
    for (const text of ["What Code Fixer is toldResolve what", "Comments if not fixed{{step}} answered {{answer}}.", "A change comes to one step 3 times"]) expect(side()!.textContent).toContain(text);
    // Its agent may run commands, and this Project has no run environment.
    expect(side()!.querySelector(".step-note")!.textContent).toBe("This agent runs no tests or other commands here, because the Project has no run environment turned on. It answers from what it reads.");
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

  it("lets a viewer look at everything and ask for nothing", async () => {
    await show({ project: MOBILE, admin: false });
    await open(0);
    expect(side()!.textContent).toContain("What PR Reviewer is asked");
    for (const text of ["Ask to change this", "Ask", "Apply", "Discard", "Clear", "Add after this"]) expect(button(text)).toBeUndefined();
    expect(host.querySelector("textarea, .flow-plus")).toBeNull();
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

  it("starts the fitting sentence behind a no and behind a step, and sends nothing", async () => {
    const sent: string[] = [];
    await show({ port: { send: async (_project, text) => { sent.push(text); return { ok: false, message: "" }; } } });
    const plus = cards()[0]!.querySelector<HTMLButtonElement>(".flow-plus")!;
    expect(plus.getAttribute("aria-label")).toBe("Say what happens after a no at PR review");
    await press(plus);
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 5)); });
    expect(box().value).toBe('When "PR review" says no, ');
    expect(document.activeElement).toBe(box());
    await write("");
    await open(0);
    const offers = [...side()!.querySelectorAll<HTMLElement>(".step-add li button")];
    expect(offers.map((offer) => offer.querySelector("strong")?.textContent ?? offer.textContent)).toEqual(["Tests cover the change?", "Write missing tests", "CI is green", "Comment on the pull request", "Release note written", "Something else"]);
    await press(offers[2]!);
    expect(box().value).toBe('After "PR review", wait for "CI is green".');
    await press(offers.at(-1)!);
    expect(box().value).toBe('After "PR review", wait for "CI is green".\nAfter "PR review", ');
    expect(sent).toEqual([]);
  });

  it("zooms by steps and back to what fits", async () => {
    await show();
    const zoom = () => host.querySelector<HTMLElement>(".flow-world")!.style.getPropertyValue("zoom") || (host.querySelector<HTMLElement>(".flow-world")!.style as unknown as { zoom: string }).zoom;
    const by = (label: string) => press(host.querySelector<HTMLElement>(`[aria-label="${label}"]`)!);
    const fitted = zoom();
    await by("Zoom in");
    const larger = zoom();
    expect(Number(larger)).toBeGreaterThan(Number(fitted));
    for (let count = 0; count < 12; count += 1) await by("Zoom out");
    expect(zoom()).toBe("0.5");
    await press(button("Fit"));
    expect(zoom()).toBe(fitted);
  });

  it("is a list with a box for each branch on a phone", async () => {
    vi.stubGlobal("matchMedia", (query: string) => ({ matches: query.includes("700px"), addEventListener: () => {}, removeEventListener: () => {} }));
    try {
      await show({ project: project("proj-billing") });
      expect(host.querySelector(".flow-world")).toBeNull();
      expect(zones()).toEqual(["Pull request", "development", "master"]);
      expect(cards()).toHaveLength(5);
      expect(texts(3)[0]).toEqual(["Merged", "in a second PR", "must match the first", "if it differs: waits for you"]);
      expect(texts(0)).toContainEqual(["Fix the problem", "Code Fixer", "then it is asked again"]);
      expect(cards()[2]!.querySelector(".flow-exit")!.textContent).toBe("no it stops and waits for you");
    } finally {
      vi.unstubAllGlobals();
    }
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

  it("is drawn on the flow, marked in words, beside the workflow as it is", async () => {
    await show({ port: talk(PROPOSAL) });
    expect(cards()).toHaveLength(6);
    expect(cards()[1]!.textContent).toContain("Added");
    expect(cards().filter((card) => /Added|Changed|Removed/.test(card.textContent!))).toHaveLength(1);
    expect(host.querySelectorAll(".flow-line.fresh").length).toBeGreaterThan(0);
    expect(cards()[1]!.querySelector(".flow-node.item")!.className).toContain("is-added");
    expect(host.querySelector(".flow-plus")).toBeNull();
    // Everything it would change is open without a click.
    expect(side()!.getAttribute("aria-label")).toBe("All changes");
    await press(button("Current"));
    expect(cards()).toHaveLength(5);
    expect(host.querySelector(".flow-line.fresh")).toBeNull();
  });

  it("marks an action it adds or removes on the action, not on its step", async () => {
    const proposal = fixtureActProposal(PAYMENTS.playbook!);
    await show({ port: talk(proposal) });
    const marked = () => [...host.querySelectorAll(".flow-steps .mark-word")].map((mark) => [mark.closest("button")?.querySelector(".flow-text strong")?.textContent, mark.textContent]);
    expect(marked()).toEqual([["Tell Lee in Chat", "+Added"]]);
    expect(host.querySelector(".flow-node.item.is-added")).not.toBeNull();
    const acting = { ...PAYMENTS.playbook!, milestones: PAYMENTS.playbook!.milestones.map((step, index) => index ? step : { ...step, onYesActions: proposal.content.workflow!.steps[0]!.onYesActions! }) };
    const without: WorkflowProposalDto = { ...proposal, attention: [], content: { workflow: { ...proposal.content.workflow!, steps: proposal.content.workflow!.steps.map(({ onYesActions: _gone, ...step }) => step) } } };
    await act(async () => root.render(null));
    await show({ playbook: acting, port: talk(without) });
    expect(marked()).toEqual([["Tell Lee in Chat", "−Removed"]]);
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
    expect(texts(3)[0]).toContain("must match the first");
    expect(host.querySelector(".proposal-changes")!.textContent).toContain("How changes reach the next branch");
    await press(button("Current"));
    expect(texts(3)[0]).not.toContain("must match the first");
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
      await press(start());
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
    expect(note.textContent).toContain("<b>tr-TR</b>");
    expect(note.querySelector("b")).toBeNull();
    expect(host.querySelector(".route-note")!.textContent).toContain("Its path: PR review");
    expect(host.querySelector(".path-step.current")!.textContent).toContain("Stopped here");
    expect([...host.querySelectorAll(".path-step .kind-badge")].map((badge) => badge.textContent)).toEqual(["Agent", "Branch", "Agent"]);
    // What its step did about the answer, and why another could not.
    const did = host.querySelector('[aria-label="What this step did"]')!;
    expect(did.textContent).toContain("PostedComment on no");
    expect(did.querySelector("a")!.getAttribute("href")).toBe("https://github.com/acme/mobile-app/pull/238#issuecomment-1001");
    await go(routeHref({ view: "change", projectId: "proj-mobile", taskId: "task-push" }));
    await wait(20);
    expect(host.querySelector('[aria-label="What this step did"]')!.textContent).toMatch(/Not postedComment on yes.*never posted with the server's own login/);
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
    expect(did().textContent).toMatch(/UnclearTell Dana in Chat, on yes.*so it may have happened/);
    expect(did().querySelector("button")).toBeNull();
    store.stop();
    store = await open("admin", "task-push");
    expect(did().textContent).toContain("running it again does it twice");
    await press(did().querySelector("button")!);
    await wait(250);
    expect(did().textContent).toContain("WaitingTell Dana in Chat");
    expect(did().querySelector("button")).toBeNull();
    store.stop();
  });
});

describe("after a Project was added", () => {
  it("looks at its history only by the button, and then goes to its workflow", async () => {
    const asked: string[] = [];
    let ok = false;
    const port = { findChangePath: async (projectId: string) => { asked.push(projectId); return ok ? { ok: true, value: { projectId, messages: [] } } : { ok: false, message: "No agent program on the server can answer. See Runtimes." }; } } as unknown as WorkflowPort;
    window.location.hash = "#/add-project";
    await act(async () => root.render(createElement(FindAfterSetup, { projectId: "p1", port, connected: true, branches: ["development", "master"] })));
    expect(asked).toEqual([]);
    await press(button("Find out how changes reach master"));
    expect(host.querySelector("[role=alert]")!.textContent).toContain("See Runtimes");
    expect(window.location.hash).toBe("#/add-project");
    ok = true;
    await press(button("Find out how changes reach master"));
    expect(asked).toEqual(["p1", "p1"]);
    expect(window.location.hash).toBe("#/projects/p1/workflow");
  });
});
