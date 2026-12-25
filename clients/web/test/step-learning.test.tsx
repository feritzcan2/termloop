// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { PlaybookMilestoneDto, WorkflowProposalDto } from "@termloop/contract/current";
import { proposalChanges, proposedFlow } from "../src/renderer/model/workflow-proposal.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { fixtureWorkflow } from "../src/renderer/transport/fixture/fixture-workflow.js";
import type { RunStepTrial } from "../src/renderer/ui/RunTrial.js";
import type { SetTrial } from "../src/renderer/ui/StepLearning.js";
import { WorkflowView } from "../src/renderer/ui/Workflow.js";

const NOW = Date.UTC(2026, 11, 22, 12, 0);
const SNAPSHOT = demoSnapshot(NOW);
const AGENTS = SNAPSHOT.teamAgents!.agents;
const NOTIFY = SNAPSHOT.projects.find(({ project }) => project.id === "proj-notify")!;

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
});

async function show(onSetTrial: SetTrial | null, project = NOTIFY, onRunStepTrial: RunStepTrial | null = null) {
  const port = fixtureWorkflow({ admin: true, actor: { kind: "local" }, playbookOf: () => project.playbook, putPlaybook: () => {}, putAgents: () => {}, now: () => NOW, answerAfterMs: 60_000 });
  await act(async () => root.render(createElement(WorkflowView, { project, agents: AGENTS, access: { port, admin: onSetTrial !== null, connected: true }, onSetTrial, onRunStepTrial, onRunActionTrial: onRunStepTrial, now: NOW })));
}

const card = (title: string) => [...host.querySelectorAll<HTMLElement>("article.line-card")].find((value) => value.querySelector("h4")!.textContent!.startsWith(title))!;
const under = (title: string) => [...card(title).querySelectorAll(".line-under:not(.line-reach)")].map((value) => value.textContent);
const side = () => host.querySelector<HTMLElement>(".workflow-side")!;
const button = (text: string, within: ParentNode = host) => [...within.querySelectorAll("button")].find((value) => value.textContent === text);
const press = (value: HTMLElement) => act(async () => value.click());

describe("the first run of a step", () => {
  it("says on each card how it stands, in few words", async () => {
    await show(async () => null);
    expect(under("Only text or settings?")).toEqual(["Run trial"]);
    expect(under("Code review")).toEqual(["Trial running…"]);
    expect(under("Do tests cover")).toEqual(["How it is done"]);
    expect(under("Mails are delivered?")).toEqual(["The mail log can only be read with a password nobody gave the Project."]);
    expect(under("Take it back")).toContain("Run trial");
    expect(under("Complaints looked at?")).toEqual([]);
    // TermLoop reads this one itself.
    expect(under("CI is green")).toEqual([]);
  });

  it("is turned off with the x", async () => {
    const set: unknown[] = [];
    let answer: string | null = "The server refused it.";
    await show(async (at) => { set.push(at); return answer; });
    const off = () => card("Only text or settings?").querySelector<HTMLElement>(".line-trial-off")!;
    expect(off().getAttribute("aria-label")).toBe("Turn the trial off: Only text or settings?");
    await press(off());
    expect(card("Only text or settings?").querySelector("[role=alert]")!.textContent).toBe("The server refused it.");
    answer = null;
    await press(card("Take it back").querySelector<HTMLElement>(".line-trial-off")!);
    // The x opens nothing.
    expect(side()).toBeNull();
    expect(set).toEqual([
      { projectId: "proj-notify", milestoneId: "small", act: null, on: false },
      { projectId: "proj-notify", milestoneId: "delivered", act: { kind: "pullRequest", answer: "no" }, on: false },
    ]);
  });

  it("opens how the step is done, and has a change asked for", async () => {
    await show(async () => null);
    await press(button("How it is done", card("Do tests cover"))!);
    const learned = side().querySelector(".step-learned")!;
    expect(learned.querySelector("pre")!.textContent).toBe("npm ci\nnpx jest --runInBand --testTimeout=20000 --testPathIgnorePatterns 'cloud|legacy'");
    expect([...learned.querySelectorAll("h5")].map((value) => value.textContent)).toEqual(["Needs", "Cannot be tested here", "Fails without the change too", "Good to know"]);
    expect(learned.textContent).toContain("Tests of the cloud mail store (7): They need a sign-in to a cloud service.");
    expect(learned.textContent).toContain("Seen without any change at 4d4d4d4;");
    expect(learned.textContent).toContain("Usually 4m, 1.9 GB of memory");
    await press(button("Ask for this change", learned)!);
    expect(host.querySelector("textarea")!.value).toBe("Say in the question whether a snapshot counts as a test.");
  });

  it("has a trial started for a change, says that it counts, and starts no second beside it", async () => {
    const started: unknown[] = [];
    const onRunStepTrial = async (at: unknown) => { started.push(at); return null; };
    await show(async () => null, NOTIFY, onRunStepTrial);
    const hint = () => side().querySelector(".step-trial-form .field-hint")!.textContent;
    // The change stands here.
    await press(card("Do tests cover").querySelector<HTMLElement>("h4 button")!);
    await press(button("Run trial", side())!);
    expect(hint()).toBe("The change waits for this answer, so it counts.");
    // Turned off, and its trial can run all the same.
    await press(card("Complaints looked at?").querySelector<HTMLElement>("h4 button")!);
    await press(button("Run trial", side())!);
    expect(hint()).toBe("The answer is only shown. The change does not move.");
    await press(side().querySelector<HTMLElement>(".step-trial-form button")!);
    expect(started).toEqual([{ projectId: "proj-notify", milestoneId: "complaints", taskId: "task-notify-digest" }]);
    await press(card("Code review").querySelector<HTMLElement>("h4 button")!);
    await press(button("Run trial", side())!);
    expect(side().querySelector<HTMLButtonElement>(".step-trial-form button")!.disabled).toBe(true);
  });

  it("opens the choice of the pull request from the card, and starts nothing", async () => {
    const started: unknown[] = [];
    const [set, run] = [async () => null, async (at: unknown) => { started.push(at); return null; }];
    await show(set, NOTIFY, run);
    const chooses = async (title: string) => {
      await press(button("Run trial", card(title))!);
      await act(async () => { await new Promise((resolve) => requestAnimationFrame(resolve)); });
      return side().querySelector("h3")!.textContent;
    };
    expect(await chooses("Only text or settings?")).toBe("Only text or settings?");
    expect(document.activeElement).toBe(side().querySelector(".step-trial-form select"));
    // Closed there, the card opens it once more.
    await press(button("Run trial", side().querySelector(".step-asks")!)!);
    expect(side().querySelector(".step-trial-form")).toBeNull();
    await chooses("Only text or settings?");
    expect(document.activeElement).toBe(side().querySelector(".step-trial-form select"));
    expect(await chooses("Take it back")).toBe("Take it back");
    expect(side().textContent).toContain("The agent really opens a pull request.");
    expect(document.activeElement).toBe(side().querySelector(".step-trial-form select"));
    expect(started).toEqual([]);
  });

  it("opens the panel from the card while the trial runs", async () => {
    await show(async () => null);
    await press(button("Trial running…", card("Code review"))!);
    expect(side().querySelector("h3")!.textContent).toBe("Code review");
    expect(side().querySelector(".step-trial-form")).toBeNull();
  });

  it("lets a viewer only see it", async () => {
    await show(null);
    expect(host.querySelector(".line-trial button")).toBeNull();
    expect(under("Only text or settings?")).toEqual(["Run trial"]);
    await press(button("How it is done", card("Do tests cover"))!);
    expect(side().querySelector(".step-learned pre")).not.toBeNull();
    for (const text of ["Run trial", "Ask for this change"]) expect(button(text, side())).toBeUndefined();
  });

  it("shows the run that counts beside one that did not", async () => {
    const trial = { id: "c1", milestoneId: "small", taskId: "task-notify-digest", taskTitle: "Digest", outcome: "blocked" as const, startedAtEpochMs: NOW - 60_000, finishedAtEpochMs: NOW - 30_000, evidence: "It changes code.", hasRun: true };
    await show(async () => null, { ...NOTIFY, runtime: { ...NOTIFY.runtime!, stepTrials: [{ ...trial, first: true }, { ...trial, id: "c0" }] } });
    await press(card("Only text or settings?").querySelector<HTMLElement>("h4 button")!);
    expect([...side().querySelectorAll(".step-trials .step-action-what")].map((value) => value.firstChild!.textContent)).toEqual(["No", "No, did not count"]);
  });
});

describe("a proposal that changes how a step is done", () => {
  it("tells it before and after, and one that says nothing of it changes nothing", () => {
    const playbook = NOTIFY.playbook!;
    const proposal = (ways?: NonNullable<WorkflowProposalDto["content"]["workflow"]>["steps"][number]["ways"]): WorkflowProposalDto => ({
      id: "p", title: "t", state: "open", movedOn: false, attention: [],
      content: { workflow: {
        name: playbook.activePipelineName, maxStepEntries: playbook.maxStepEntries ?? null, changePath: playbook.changePath ?? null, independentLines: true,
        steps: playbook.milestones.map(({ routineId: _routine, trials: _trials, ...step }) => step.id === "tests" && ways ? { ...step, ways } : step),
      } },
    });
    const base = { projectId: "proj-notify", playbook, agents: AGENTS, jobs: [] };
    expect(proposalChanges(proposal(), base)).toEqual([]);
    const way = { commands: [{ command: "npm test" }], needs: [], leftOut: [], hints: [] };
    const [change, ...others] = proposalChanges(proposal([{ way }]), base);
    expect(others).toEqual([]);
    expect(change).toMatchObject({ what: "Step", mark: "changed", facts: [{ label: "How it is done", text: "npm test", before: expect.stringContaining("npm ci") }] });
    const after = (ways: Parameters<typeof proposal>[0]) => proposedFlow(proposal(ways), base)!.playbook.milestones.find((step: PlaybookMilestoneDto) => step.id === "tests")!.trials![0];
    expect(after([{ way: null }])).not.toHaveProperty("way");
    expect(after(undefined)).toHaveProperty("way");
  });
});
