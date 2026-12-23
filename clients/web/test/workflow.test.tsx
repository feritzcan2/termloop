// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PlaybookDeterministicCheckDto, PlaybookDto, WorkflowAssistantDto, WorkflowProposalDto } from "@termloop/contract/current";
import { ProjectionStore } from "../src/renderer/state/projection-store.js";
import { routeHref, type WorkflowAsk } from "../src/renderer/state/route.js";
import type { WorkflowPort } from "../src/renderer/state/workflow.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { fixtureProposal, fixtureWorkflow } from "../src/renderer/transport/fixture/fixture-workflow.js";
import { createFixtureTransport } from "../src/renderer/transport/fixture/fixture-transport.js";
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

const cards = () => [...host.querySelectorAll<HTMLElement>(".flow-node")];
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
const forms = () => host.querySelectorAll("input, select, .workflow-read textarea").length;

describe("the flow", () => {
  it("draws only the exits that are not the default, says every exit in words, and shows live counts", async () => {
    await show({ project: MOBILE, admin: false });
    expect(host.querySelector(".flow-end.start")!.getAttribute("title")).toBe("Starts when a PR opens against main");
    const said = cards().map((card) => document.getElementById(card.querySelector("button")!.getAttribute("aria-describedby")!)!.textContent!);
    expect(said[0]).toContain("If yes: 2 · Merged to main. If no: Code Fixer pushes a commit and the question is asked again. If it is still no: posts a comment on the pull request, then Stopped, needs a person.");
    expect(said[1]).toContain("If yes: posts a comment on the pull request, then 3 · Shipped to TestFlight. If no: wait, ask again.");
    expect(said[2]).toContain("If yes: Done. If no: 1 · PR review.");
    expect(cards().map((card) => card.querySelector(".flow-again") !== null)).toEqual([false, true, false]);
    expect([...host.querySelectorAll(".flow-action")].map((action) => action.textContent)).toEqual(["Code FixerFix the problemelse comments", "Posts a comment"]);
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

  it("opens a step to read, for an admin too, and asks the assistant about it", async () => {
    const sent: unknown[] = [];
    const talk: WorkflowAssistantDto = { projectId: "proj-mobile", messages: [] };
    const port = { send: async (...message: unknown[]) => { sent.push(message); return { ok: true as const, value: talk }; } };
    await show({ project: MOBILE, port });
    await open(0);
    const panel = host.querySelector(".step-panel")!;
    for (const text of ["1 · PR review", "Answered byPR Reviewer", "If yes2 · Merged to main", "Does on noCode Fixer: Fix the problem, then it is asked again", "Comments if not fixed{{step}} answered {{answer}}."]) expect(panel.textContent).toContain(text);
    expect(forms()).toBe(0);
    await press(button("Ask to change this"));
    expect(chat().textContent).toContain("About PR review");
    await write("  Stop here on a no.  ");
    await press(button("Send"));
    expect(sent).toEqual([["proj-mobile", "Stop here on a no.", { kind: "step", id: MOBILE.playbook!.milestones[0]!.id }]]);
    expect(box().value).toBe("");
    expect(chat().textContent).not.toContain("About");
  });

  it("lets a viewer look at everything and ask for nothing", async () => {
    await show({ project: MOBILE, admin: false });
    await open(0);
    expect(host.querySelector(".step-panel")!.textContent).toContain("Question");
    for (const text of ["Ask to change this", "Send", "Apply", "Discard", "Clear"]) expect(button(text)).toBeUndefined();
    expect(host.querySelector("textarea")).toBeNull();
    expect(chat().textContent).toContain("Only an admin can ask for changes.");
    expect(host.querySelector(".chat-start")).toBeNull();
  });

  it("shows all of what a step asks and tells its fixer, and what a fixer without a task of its own does", async () => {
    const long = `Write tests.\n${"- One more rule.\n".repeat(300)}The end.`;
    const [first, ...rest] = MOBILE.playbook!.milestones;
    const step = { ...first!, completeWhen: `${"x".repeat(9_000)} asked` };
    await show({ project: MOBILE, playbook: { ...MOBILE.playbook!, milestones: [{ ...step, fixerJob: { name: "Write tests", instructions: long } }, ...rest] } });
    await open(0);
    const facts = () => new Map([...host.querySelectorAll(".step-panel .facts > div")].map((fact) => [fact.querySelector("dt")!.textContent, fact.querySelector("dd")!.textContent]));
    expect(facts().get("Question")).toBe(step.completeWhen);
    expect(facts().get("Told to")).toBe(long);
    await show({ project: MOBILE });
    expect(facts().get("Told to")).toBe("Resolve what the answering agent reported, and nothing else");
  });

  it("lists no Jobs, and says so when a proposal's Jobs cannot be compared", async () => {
    const jobs: WorkflowPort["jobs"] = async () => ({ ok: false, message: "Reading the Jobs failed." });
    await show({ port: { jobs } });
    expect(host.textContent).not.toContain("Jobs");
    await act(async () => root.render(null));
    const proposal: WorkflowProposalDto = { ...fixtureProposal(PAYMENTS.playbook), content: { removedJobIds: ["job-release-note"] } };
    await show({ port: { jobs, assistant: async () => ({ ok: true, value: { projectId: "proj-payments", messages: [], proposal } }) } });
    expect(host.querySelector(".workflow-read [role=alert]")!.textContent).toBe("Reading the Jobs failed.");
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
    expect(host.querySelectorAll(".flow-line.fresh").length).toBeGreaterThan(2);
    await press(button("Current"));
    expect(cards()).toHaveLength(5);
    expect(host.querySelector(".flow-line.fresh")).toBeNull();
  });

  it("calls out who may write code, and shows the agent's instructions before Apply", async () => {
    await show({ port: talk(PROPOSAL) });
    expect(host.querySelector(".proposal-attention")!.textContent).toBe("New agent Test Writer may write code and have it pushed to pull requests.");
    expect(host.querySelector(".proposal-changes")!.textContent).toContain(PROPOSAL.content.teamAgents![0]!.instructions);
    expect(host.querySelectorAll(".button.primary")).toHaveLength(1);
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
    expect(host.querySelectorAll(".proposal button")).toHaveLength(0);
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
    expect(chat().querySelectorAll(".chat-start button")).toHaveLength(4);
    await press(button("Wait for green CI before the review."));
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 5)); });
    expect(box().value).toBe("Wait for green CI before the review.");
    expect(document.activeElement).toBe(box());
    expect(sent).toEqual([]);
    await act(async () => root.render(null));
    await show({ port: standing(null) });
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
    expect(button("Send").disabled).toBe(true);
    await press(button("Cancel"));
    expect(cancelled).toEqual(["t1"]);
    expect(chat().textContent).toContain("Cancelled.");
    expect(button("Send").disabled).toBe(false);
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
    expect(chat().querySelector("b, img")).toBeNull();
    expect(chat().textContent).toContain("<img src=x> done");
  });

  it("does not send a message the server would find too long", async () => {
    await show();
    await write("ş".repeat(2_049));
    expect(chat().textContent).toContain("This message is too long.");
    expect(button("Send").disabled).toBe(true);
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
      await press(button("Send"));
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
    const did = host.querySelector('[aria-label="Comments of this step"]')!;
    expect(did.textContent).toContain("PostedComment on no");
    expect(did.querySelector("a")!.getAttribute("href")).toBe("https://github.com/acme/mobile-app/pull/238#issuecomment-1001");
    await go(routeHref({ view: "change", projectId: "proj-mobile", taskId: "task-push" }));
    await wait(20);
    expect(host.querySelector('[aria-label="Comments of this step"]')!.textContent).toMatch(/Not postedComment on yes.*never posted with the server's own login/);
    store.stop();
  });
});
