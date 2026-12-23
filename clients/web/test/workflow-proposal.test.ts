import { describe, expect, it } from "vitest";
import type { PlaybookDto, WorkflowProposalContentDto, WorkflowProposalDto } from "@termloop/contract/current";
import { stepStory } from "../src/renderer/model/flow-words.js";
import { stepFacts } from "../src/renderer/model/workflow-facts.js";
import { attentionLabel, proposalChanges, proposedFlow, type ProposalBase } from "../src/renderer/model/workflow-proposal.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { FIXTURE_JOBS, fixtureLogsProposal, fixtureProposal } from "../src/renderer/transport/fixture/fixture-workflow.js";

const SNAPSHOT = demoSnapshot(Date.UTC(2026, 11, 22, 12, 0));
const PLAYBOOK: PlaybookDto = SNAPSHOT.projects.find((value) => value.project.id === "proj-payments")!.playbook!;
const BASE: ProposalBase = { projectId: "proj-payments", playbook: PLAYBOOK, agents: SNAPSHOT.teamAgents!.agents, jobs: FIXTURE_JOBS };
const DRAFTS = PLAYBOOK.milestones.map(({ routineId: _routine, ...step }) => step);
const [REVIEW, MERGED, DEV] = DRAFTS;

const proposal = (content: WorkflowProposalContentDto): WorkflowProposalDto => ({ id: "x", title: "x", state: "open", movedOn: false, attention: [], content });
const workflow = (steps: typeof DRAFTS, maxStepEntries: number | null = PLAYBOOK.maxStepEntries ?? null) => proposal({ workflow: { name: PLAYBOOK.activePipelineName, maxStepEntries, steps } });
const told = (value: WorkflowProposalDto, base = BASE) => proposalChanges(value, base).map((change) => `${change.mark} ${change.what} ${change.title}`);

describe("what a proposal changes", () => {
  it("is nothing when it says what is there", () => {
    expect(told(workflow(DRAFTS))).toEqual([]);
    expect([...proposedFlow(workflow(DRAFTS), BASE)!.newExits]).toEqual([]);
  });

  it("is only the new step when one is put in between", () => {
    const value = fixtureProposal(PLAYBOOK);
    expect(told(value)).toEqual(["added Step Tests cover the change?", "added Agent Test Writer"]);
    const flow = proposedFlow(value, BASE)!;
    // The line that now leads to it is new; the step it leaves did not change.
    expect([...flow.newExits].sort()).toEqual([`${REVIEW!.id}:yes`, "tests-cover:no", "tests-cover:yes"]);
    const facts = proposalChanges(value, BASE)[0]!.facts;
    expect(facts[0]).toEqual({ label: "Comes", text: "after PR review" });
    expect(facts.find((fact) => fact.label === "Told to")!.text).toBe(FIXTURE_JOBS.find((job) => job.id === "write-missing-tests")!.instructions);
  });

  it("tells every changed fact of a step with what was there", () => {
    const value = workflow([{ ...REVIEW!, title: "Review", completeWhen: "New question.", retryDelaySeconds: 3_600, onNo: { kind: "stop" }, onNoActions: [{ kind: "comment", text: "Look." }] }, ...DRAFTS.slice(1)]);
    const [change] = proposalChanges(value, BASE);
    expect(change).toMatchObject({ mark: "changed", title: "Review" });
    expect(change!.facts.map((fact) => [fact.label, fact.before === undefined ? "new" : "was"])).toEqual([["Name", "was"], ["Question", "was"], ["Comments on no", "new"], ["If no", "was"], ["Asks again after", "new"]]);
    expect(proposedFlow(value, BASE)!.newExits.has(`${REVIEW!.id}:no`)).toBe(true);
  });

  it("tells that a step keeps watching, and not that one still does not", () => {
    const facts = (keepWatching: boolean) => proposalChanges(workflow([{ ...REVIEW!, keepWatching }, ...DRAFTS.slice(1)]), BASE).flatMap((change) => change.facts.map((fact) => fact.label));
    expect(facts(true)).toEqual(["Keeps watching"]);
    expect(facts(false)).toEqual([]);
  });

  it("keeps a removed step in its place, and leads past it", () => {
    const flow = proposedFlow(workflow(DRAFTS.filter((step) => step !== DEV)), BASE)!;
    expect(flow.drawn.map((step) => step.id)).toEqual(DRAFTS.map((step) => step.id));
    expect(flow.playbook.milestones).toHaveLength(DRAFTS.length - 1);
    expect([...flow.marks]).toEqual([[DEV!.id, "removed"]]);
    expect(flow.drawn[1]!.onYes).toEqual({ kind: "goTo", milestoneId: DRAFTS[3]!.id });
  });

  it("tells a new order and limit", () => {
    const [change] = proposalChanges(workflow([MERGED!, REVIEW!, ...DRAFTS.slice(2)], 1), BASE).filter((value) => value.what === "Workflow");
    expect(change!.facts.map((fact) => fact.label)).toEqual(["A step is entered at most", "Order"]);
  });

  it("tells a new way to the next branch, and keeps the steps", () => {
    const value = proposal({ workflow: { ...workflow(DRAFTS).content.workflow!, changePath: "pullRequestPerChange" } });
    const [change] = proposalChanges(value, BASE);
    expect(change!.facts).toEqual([{ label: "How changes reach the next branch", text: "Each in a second pull request of its own", before: "Not chosen" }]);
    const proposed = proposedFlow(value, BASE)!;
    expect(proposed.playbook.changePath).toBe("pullRequestPerChange");
    // Saying nothing is saying that it is not set.
    const set: ProposalBase = { ...BASE, playbook: proposed.playbook };
    expect(proposedFlow(workflow(DRAFTS), set)!.playbook.changePath).toBeUndefined();
    expect(proposalChanges(workflow(DRAFTS), set)[0]!.facts[0]).toMatchObject({ text: "Not chosen", before: "Each in a second pull request of its own" });
  });

  it("tells changed agents and Jobs, and removed Jobs", () => {
    const reading: ProposalBase = { ...BASE, agents: BASE.agents.map((value) => value.id === "pr-reviewer" ? { ...value, permission: "read" } : value) };
    const agent = reading.agents.find((value) => value.id === "pr-reviewer")!;
    const job = FIXTURE_JOBS.find((value) => value.id === "job-release-note")!;
    const value = proposal({ teamAgents: [{ ...agent, permission: "run" }], jobs: [{ ...job, question: "Other." }], removedJobIds: ["job-release-note"] });
    expect(told(value, reading)).toEqual(["changed Agent PR Reviewer", "changed Job Release note written", "removed Job Release note written"]);
    expect(proposalChanges(value, reading)[0]!.facts).toEqual([{ label: "Permission", text: "Run commands", before: "Read only" }]);
    expect(proposedFlow(value, BASE)).toBeNull();
  });

  it("is a whole workflow where there is none", () => {
    expect(told(workflow(DRAFTS.slice(0, 1)), { ...BASE, playbook: null })).toEqual(["added Step PR review", `added Workflow ${PLAYBOOK.activePipelineName}`]);
  });

  it("carries no control characters of what an agent wrote", () => {
    const value = workflow([{ ...REVIEW!, title: "Ev\u202eil", completeWhen: "a\u202eb" }, ...DRAFTS.slice(1)]);
    expect(JSON.stringify(proposalChanges(value, BASE))).not.toContain("\u202e");
  });
});

describe("what must not be overlooked", () => {
  it("names the permission before and after, and a public comment's answer", () => {
    expect(attentionLabel({ kind: "permission", teamAgentId: "a", teamAgentName: "Mender", from: "read", to: "write" })).toBe("Mender may now write code and have it pushed to pull requests. Before: Read only.");
    expect(attentionLabel({ kind: "permission", teamAgentId: "a", teamAgentName: "Mender", to: "run" })).toBe("New agent Mender may run commands on a pull request's code.");
    expect(attentionLabel({ kind: "publicComment", milestoneId: "a", milestoneTitle: "Review", answer: "no", text: "x" })).toBe("Comments in public on the pull request when \"Review\" is answered no.");
  });
});

describe("a Team agent with outside tools", () => {
  it("is told with its tools and one sentence before it is applied", () => {
    const value = fixtureLogsProposal(PLAYBOOK);
    expect(told(value)).toEqual(["added Step Used on dev, without errors?", "added Agent Usage Checker"]);
    expect(proposalChanges(value, BASE)[1]!.facts).toContainEqual({ label: "Reads outside TermLoop with", text: "Logs: query_logs" });
    expect(value.attention.map(attentionLabel)).toEqual(["Usage Checker may read outside TermLoop when it answers a step, with Logs: query_logs. This agent also reads pull requests. Give it only tools that read."]);
    const agent = { ...BASE.agents[0]!, permission: "read" as const, outsideTools: ["mcp__claude_ai_Logs__query_logs"] };
    const { outsideTools: _tools, ...without } = agent;
    expect(proposalChanges(proposal({ teamAgents: [without] }), { ...BASE, agents: [agent] })[0]!.facts).toEqual([{ label: "Reads outside TermLoop with", text: "", before: "Logs: query_logs" }]);
  });

  it("is not described as one that only reads the repository", () => {
    const step = { ...PLAYBOOK.milestones[0]!, teamAgentId: "a" };
    const path = { kind: null, tracked: [], releases: [], unmatched: [] };
    const story = (outsideTools: string[]) => stepStory([step], 0, [{ id: "a", name: "Usage Checker", outsideTools }], null, path).who;
    expect(story(["mcp__claude_ai_Logs__query_logs"])).toContain("Usage Checker answers. It also reads outside TermLoop, with Logs: query_logs. While");
    expect(story([])).toContain("Usage Checker answers. While");
  });
});

describe("an agent action", () => {
  const SEND = "mcp__claude_ai_Chat__send_message";
  const action = { kind: "agent" as const, name: "Tell Dana", instructions: "Write Dana.\nNobody else.", tools: [SEND] };
  const value = workflow([{ ...REVIEW!, onYesActions: [action] }, ...DRAFTS.slice(1)]);

  it("is told in full: who acts, with what, and every word of its instructions", () => {
    const facts = proposalChanges(value, BASE)[0]!.facts;
    expect(facts).toContainEqual({ label: "Acts outside TermLoop on yes", text: "Claude: Tell Dana" });
    expect(facts).toContainEqual({ label: "May use on yes", text: "Chat: send_message" });
    expect(facts).toContainEqual({ label: "Told to on yes", text: "Write Dana.\nNobody else.", quoted: true });
    // Marked where it is drawn; where the answer leads did not change.
    const flow = proposedFlow(value, BASE)!;
    expect([flow.actions, [...flow.newExits], [...flow.onlyActs]]).toEqual([[{ stepId: REVIEW!.id, answer: "yes", kind: "agent", mark: "added", removed: null }], [], [REVIEW!.id]]);
    const before: ProposalBase = { ...BASE, playbook: flow.playbook };
    expect(proposedFlow(workflow(DRAFTS), before)!.actions).toMatchObject([{ mark: "removed", removed: { name: "Tell Dana" } }]);
    expect(proposedFlow(workflow([{ ...REVIEW!, title: "Other", onYesActions: [{ ...action, name: "Tell Lee" }] }, ...DRAFTS.slice(1)]), before)).toMatchObject({ actions: [{ mark: "changed" }], onlyActs: new Set() });
    const attention = { kind: "outsideAction" as const, milestoneTitle: "PR review", answer: "yes" as const, actionName: "Tell Dana", instructions: action.instructions, tools: [SEND] };
    expect(attentionLabel(attention)).toBe('Acts outside TermLoop when "PR review" is answered yes: Claude does "Tell Dana" with Chat: send_message.');
  });

  it("does not pretend to know the instructions a viewer is not sent", () => {
    const { instructions: _hidden, ...seen } = action;
    const facts = stepFacts([{ ...PLAYBOOK.milestones[0]!, onYesActions: [seen] }], 0, []);
    expect(facts.find((fact) => fact.label === "Told to on yes")!.text).toBe("Only an admin can read this");
  });
});
