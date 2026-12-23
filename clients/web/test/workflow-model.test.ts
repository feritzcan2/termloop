import { describe, expect, it } from "vitest";
import { TermLoopControlError, type PlaybookCheckDto, type PlaybookDto, type PlaybookMilestoneDto } from "@termloop/contract/current";
import type { ControlConnection } from "../src/renderer/access/access-connection.js";
import { projectBoard, findChange } from "../src/renderer/model/board-model.js";
import { decisionChoices } from "../src/renderer/model/decision-plan.js";
import { addStep, applyCheck, askOwnQuestion, chooseExit, chooseStepEntries, exitChoice, moveStep, removeStep, stepCheck, workflowProblems, writeBaseBranch, writeQuestion } from "../src/renderer/model/workflow-draft.js";
import { commentProblem, COMMENT_MAX_BYTES, writeComment } from "../src/renderer/model/workflow-actions.js";
import { exitProblems, noTarget, yesTarget } from "../src/renderer/model/workflow-exits.js";
import { flowLayout, flowLinePaths, ownPoints, type FlowBox, type FlowLayout } from "../src/renderer/model/workflow-flow.js";
import { passedMilestoneCount, type ConnectionIdentity } from "../src/renderer/state/decision.js";
import { PLAYBOOK_CHANGED } from "../src/renderer/state/step-agents.js";
import { daemonWorkflow } from "../src/renderer/transport/daemon/workflow.js";
import { milestone, projectSnapshot, type ChangeSpec, type MilestoneSpec } from "../src/renderer/transport/fixture/fixture-builders.js";
import { applyFixtureDecision } from "../src/renderer/transport/fixture/fixture-decide.js";
import { FIXTURE_ADMIN } from "../src/renderer/transport/fixture/fixture-data.js";
import { ControlFailure } from "./fake-access-server.js";
import { CHECK_STEP, FULL } from "./full-playbook.js";

const NOW = Date.UTC(2026, 11, 22, 12, 0);
const ADMIN: ConnectionIdentity = { origin: "device", scope: "full", device: { deviceId: "a".repeat(32), deviceName: "Ayşe" } };
const VIEWER: ConnectionIdentity = { origin: "device", scope: "readOnly", device: { deviceId: "b".repeat(32), deviceName: "Laptop" } };

const goTo = (milestoneId: string) => ({ kind: "goTo" as const, milestoneId });
const steps = (...specs: Omit<MilestoneSpec, "title">[]): PlaybookMilestoneDto[] => specs.map((spec) => milestone({ title: spec.id.toUpperCase(), ...spec }));
const playbook = (...specs: Omit<MilestoneSpec, "title">[]): PlaybookDto => ({ projectId: "p", revision: 6, activePipelineName: "Ship", milestones: steps(...specs), savedPipelines: [], updatedAtEpochMs: NOW });

describe("what keeps steps from being walked, by the server's rules", () => {
  it("accepts any order without exits, and exits that all reach done", () => {
    expect(exitProblems(steps({ id: "a" }, { id: "b" }))).toEqual([]);
    expect(exitProblems([])).toEqual([]);
    expect(exitProblems(steps({ id: "a", onNo: { kind: "stop" } }, { id: "b", onNo: goTo("a") }, { id: "c", onYes: { kind: "done" } }))).toEqual([]);
  });

  it("names every exit to a missing step or to its own step", () => {
    expect(exitProblems(steps({ id: "a", onYes: goTo("gone"), onNo: goTo("a") }, { id: "b", onNo: goTo("gone") }))).toEqual([
      { problem: "unknownStep", milestoneId: "a", answer: "yes" },
      { problem: "sameStep", milestoneId: "a", answer: "no" },
      { problem: "unknownStep", milestoneId: "b", answer: "no" },
    ]);
  });

  it("names a step nothing leads to, and one that never reaches done", () => {
    expect(exitProblems(steps({ id: "a", onYes: goTo("c") }, { id: "b" }, { id: "c" }))).toEqual([{ problem: "unreachable", milestoneId: "b" }]);
    expect(exitProblems(steps({ id: "a", onNo: goTo("c") }, { id: "b", onYes: { kind: "done" } }, { id: "c", onYes: goTo("d") }, { id: "d", onYes: goTo("c") }))).toEqual([
      { problem: "neverDone", milestoneId: "c" }, { problem: "neverDone", milestoneId: "d" },
    ]);
    // A send-back rule is a way to an earlier step too.
    const back = steps({ id: "a", onYes: goTo("c") }, { id: "b" }, { id: "c" });
    back[2] = { ...back[2]!, rewind: { toMilestoneId: "b", when: "x", maxTimes: 1 } };
    expect(exitProblems(back)).toEqual([]);
  });
});

describe("the flow", () => {
  type Rect = Readonly<{ left: number; right: number; top: number; bottom: number }>;
  const rect = (box: FlowBox): Rect => ({ left: box.x, right: box.x + box.width, top: box.y, bottom: box.y + box.height });
  const apart = (a: Rect, b: Rect) => a.right <= b.left || b.right <= a.left || a.bottom <= b.top || b.bottom <= a.top;
  const labelRect = ({ x, y, width, height }: FlowBox) => rect({ x: x - width / 2, y: y - height / 2, width, height });
  /** Each stretch of a line, a hair short of its ends, which touch boxes. */
  const stretches = (points: readonly { x: number; y: number }[]) => points.slice(1).map((to, index): Rect => {
    const from = points[index]!;
    const [dx, dy] = [Math.sign(to.x - from.x) * .5, Math.sign(to.y - from.y) * .5];
    return { left: Math.min(from.x + dx, to.x - dx), right: Math.max(from.x + dx, to.x - dx), top: Math.min(from.y + dy, to.y - dy), bottom: Math.max(from.y + dy, to.y - dy) };
  });
  const boxes = (flow: FlowLayout) => [flow.start, flow.done, ...flow.stopped ? [flow.stopped] : [], ...flow.steps, ...flow.steps.flatMap((step) => [step.action ?? [], step.yesAction ?? []].flat())];

  function expectClean(flow: FlowLayout) {
    const solid = boxes(flow).map(rect);
    solid.forEach((box, index) => {
      expect(box.left >= 0 && box.top >= 0 && box.right <= flow.width && box.bottom <= flow.height).toBe(true);
      for (const other of solid.slice(index + 1)) expect(apart(box, other)).toBe(true);
    });
    const labels = flow.lines.flatMap((line) => line.label ? [{ line, box: labelRect(line.label) }] : []);
    labels.forEach(({ box }, index) => {
      for (const other of [...solid, ...labels.slice(index + 1).map((label) => label.box)]) expect(apart(box, other)).toBe(true);
    });
    for (const line of flow.lines) {
      for (const piece of stretches(line.points)) {
        for (const box of solid) expect(apart(piece, box)).toBe(true);
      }
      for (const piece of stretches(ownPoints(line))) {
        for (const label of labels) {
          // Lines that merge share their lane, so the labels on it too.
          if (label.line === line || (label.line.kind === line.kind && label.line.points.at(-1)!.x === line.points.at(-1)!.x)) continue;
          expect(apart(piece, label.box)).toBe(true);
        }
      }
    }
  }

  const WIDTHS = [null, 500, 1116, 1400, 2400];
  const drawn = (flow: FlowLayout) => flow.lines.filter((line) => line.kind !== "next").map((line) => [line.step, line.kind, line.label?.text]);

  it("puts Start, the steps and Done on one rail, joined by plain lines, and a wait by none", () => {
    for (const count of [0, 1, 3, 5, 24]) for (const width of WIDTHS) {
      const flow = flowLayout(steps(...Array.from({ length: count }, (_, index) => ({ id: `s${index}` }))), width);
      expectClean(flow);
      expect(drawn(flow)).toEqual([]);
      expect(flow.lines).toHaveLength(count + 1);
      expect(flow.gaps).toHaveLength(count + 1);
      expect(flow.stopped).toBeNull();
      const middles = [flow.start, ...flow.steps, flow.done].map((box) => box.y + box.height / 2);
      expect(new Set(middles).size).toBe(1);
      expect(new Set(flow.steps.map((step) => step.width)).size).toBeLessThanOrEqual(1);
    }
  });

  it("fits five steps into a laptop's page, and scrolls at a readable size when there is no room", () => {
    const five = steps({ id: "a" }, { id: "b" }, { id: "c" }, { id: "d" }, { id: "e" });
    expect(flowLayout(five, 1116).width).toBeLessThanOrEqual(1116.5);
    expect(flowLayout(five, 1400).width).toBeLessThanOrEqual(1400.5);
    expect(flowLayout(five, 5000).steps[0]!.width).toBe(208);
    expect(flowLayout(five, 500).steps[0]!.width).toBeGreaterThan(170);
  });

  const CHECK = { kind: "pullRequestMerged", baseBranch: "main" } as const;
  const CI = { kind: "pullRequestChecksPassing", baseBranch: null } as const;
  const COMMENT = [{ kind: "comment" as const, text: "Hi." }];

  it("draws a step TermLoop reads itself smaller, on the same rail, and fits the usual five", () => {
    const flow = flowLayout(steps({ id: "a", fixerTeamAgentId: "fixer", onNoActions: COMMENT }, { id: "b", check: CHECK, onYesActions: COMMENT }, { id: "c" }, { id: "d", check: CHECK }, { id: "e", gate: "human" }), 1110);
    expectClean(flow);
    expect(flow.width).toBeLessThanOrEqual(1110.5);
    const [agent, , , automatic, person] = flow.steps;
    expect(automatic!.height).toBeLessThan(agent!.height);
    expect(automatic!.width).toBeLessThan(flow.steps[2]!.width);
    expect(person!.height).toBe(agent!.height);
    expect(new Set([flow.start, ...flow.steps, flow.done].map((box) => box.y + box.height / 2)).size).toBe(1);
  });

  it("gives a step about a branch a line for its name, still smaller than an agent's, whatever the name", () => {
    const five = (branch: string) => flowLayout(steps({ id: "a", fixerTeamAgentId: "fixer" }, { id: "b", check: { kind: "pullRequestMerged", baseBranch: branch } }, { id: "c" }, { id: "d", check: { kind: "changeReachedBranch", baseBranch: "master" } }, { id: "e" }), 1110);
    const flow = five("development");
    expectClean(flow);
    expect(flow.width).toBeLessThanOrEqual(1110.5);
    expect(five("release/2026-12-very-long-name")).toEqual(flow);
    const mixed = flowLayout(steps({ id: "a" }, { id: "b", check: CI }, { id: "c", check: CHECK }), 1110);
    expectClean(mixed);
    const [agent, ci, branch] = mixed.steps;
    expect(ci!.height).toBeLessThan(branch!.height);
    expect(branch!.height).toBeLessThan(agent!.height);
    expect(branch!.width).toBe(ci!.width);
  });

  it("puts a comment on a yes above its step, and one on a no between the step and its exit", () => {
    const flow = flowLayout(steps({ id: "a", onYesActions: COMMENT, onNoActions: COMMENT, onNo: { kind: "stop" } }, { id: "b", onNoActions: COMMENT }), 1000);
    expectClean(flow);
    expect(flow.steps[0]!.yesAction!.y).toBeLessThan(flow.steps[0]!.y);
    expect(drawn(flow)).toEqual([[0, "act", "yes"], [0, "no", "no"], [1, "no", "no"], [1, "again", "asks again"], [0, "no", "then"]]);
    // The way on after a yes stays the rail.
    expect(flow.lines.filter((line) => line.kind === "next")).toHaveLength(3);
  });

  it("draws jumps ahead above the rail, jumps back below it, and a stop to its own end", () => {
    const flow = flowLayout(steps({ id: "a", onYes: goTo("c") }, { id: "b", onNo: goTo("a") }, { id: "c", onYes: { kind: "done" }, onNo: goTo("b") }, { id: "d", onNo: { kind: "stop" } }), 1400);
    expectClean(flow);
    expect(drawn(flow).sort()).toEqual([[0, "yes", "yes"], [1, "no", "no"], [2, "no", "no"], [2, "yes", "yes"], [3, "no", "no"]]);
    expect(flow.lines.filter((line) => line.kind === "next").map((line) => line.step)).toEqual([null, 1, 3]);
    const { y, height } = flow.steps[0]!;
    for (const line of flow.lines) {
      const lane = line.points[1]!.y;
      if (line.kind === "yes") expect(lane).toBeLessThan(y);
      if (line.kind === "no") expect(lane).toBeGreaterThan(y + height);
    }
    expect(flow.lines.find((line) => line.step === 3 && line.kind === "no")!.points.at(-1)).toEqual({ x: flow.stopped!.x, y: flow.stopped!.y + flow.stopped!.height / 2 });
  });

  it("joins lines to the same end, and draws none to a missing step or to itself", () => {
    const stopping = flowLayout(steps({ id: "a", onNo: { kind: "stop" } }, { id: "b", onNo: { kind: "stop" } }), null);
    const lines = stopping.lines.filter((line) => line.kind === "no");
    expect(lines.map((line) => line.joins)).toEqual([false, true]);
    expect(new Set(lines.map((line) => line.points[1]!.y)).size).toBe(1);
    const missing = steps({ id: "a", onYes: goTo("gone"), onNo: goTo("gone") });
    expect([yesTarget(missing, 0), noTarget(missing, 0)]).toEqual([{ kind: "missing" }, { kind: "missing" }]);
    expect(flowLayout(steps({ id: "a", onYes: goTo("gone"), onNo: goTo("a") }), null).lines.map((line) => line.kind)).toEqual(["next"]);
    // A change stopped before the exit was taken away still stands there.
    expect(flowLayout(steps({ id: "a" }), null, 1).stopped).not.toBeNull();
  });

  it("puts an Action below its step, joined both ways, and leaves from it when it could not fix", () => {
    const flow = flowLayout(steps({ id: "a" }, { id: "b", fixerTeamAgentId: "fixer", onNo: goTo("a") }), 1000);
    expectClean(flow);
    const step = flow.steps[1]!;
    expect(step.action!.x + step.action!.width / 2).toBe(step.x + step.width / 2);
    expect(drawn(flow)).toEqual([[1, "no", "no"], [1, "again", "asks again"], [1, "no", "not fixed"]]);
    expect(flow.lines.at(-1)!.points[0]!.y).toBe(step.action!.y + step.action!.height);
  });

  it("keeps lines off every box and label however the exits cross", () => {
    // A fixed sequence, so a failure can be repeated.
    let seed = 7;
    const pick = (below: number) => { seed = (seed * 1_103_515_245 + 12_345) % 2_147_483_648; return Math.floor(seed / 65_536) % below; };
    for (let round = 0; round < 120; round += 1) {
      const count = round % 10 === 0 ? 24 : 2 + pick(6);
      const exits = Array.from({ length: count }, (_, index) => {
        const other = () => goTo(`s${pick(count)}`);
        const [yes, no] = [pick(4), pick(4)];
        return {
          id: `s${index}`, ...(pick(3) === 0 ? { check: pick(2) ? CHECK : CI } : pick(3) === 0 ? { fixerTeamAgentId: "fixer" } : {}),
          ...(pick(3) === 0 ? { onYesActions: COMMENT } : {}), ...(pick(3) === 0 ? { onNoActions: COMMENT } : {}),
          ...(yes === 0 ? { onYes: { kind: "done" as const } } : yes === 1 ? { onYes: other() } : {}),
          ...(no === 0 ? { onNo: { kind: "stop" as const } } : no === 1 ? { onNo: other() } : {}),
        };
      });
      expectClean(flowLayout(steps(...exits), WIDTHS[round % WIDTHS.length]!));
    }
  });

  it("ends a line in an arrowhead whose tip is its last point", () => {
    expect(flowLinePaths([{ x: 0, y: 0 }, { x: 0, y: 20 }, { x: 50, y: 20 }])).toEqual({ line: "M0 0L0 12Q0 20 8 20L43 20", arrow: "M50 20L43 24L43 16Z" });
  });
});

describe("editing a draft", () => {
  const base = playbook({ id: "a" }, { id: "b", onNo: goTo("a") }, { id: "c" });

  it("keeps an exit to a removed step, and reports it on the step it belongs to", () => {
    const draft = removeStep(base, "a");
    expect(exitChoice(draft.milestones[0]!, "no")).toBe("step:a");
    expect(workflowProblems(draft, [])).toEqual([{ stepId: "b", text: expect.stringContaining("not in this workflow") }]);
    expect(workflowProblems(chooseExit(draft, "b", "no", "stay"), [])).toEqual([]);
  });

  it("stores a default exit as none, and the default limit unless another was saved", () => {
    const stopped = chooseExit(base, "a", "no", "stop");
    expect(stopped.milestones[0]).toMatchObject({ onNo: { kind: "stop" } });
    expect(chooseExit(stopped, "a", "no", "stay")).toStrictEqual(base);
    expect(chooseExit(chooseExit(base, "a", "yes", "step:c"), "a", "yes", "next")).toStrictEqual(base);
    expect(chooseStepEntries(chooseStepEntries(base, base, 5), base, 3)).toStrictEqual(base);
    expect(chooseStepEntries(FULL, FULL, 3).maxStepEntries).toBe(3);
  });

  it("accepts a comment as the server does", () => {
    for (const text of [null, "Hi @octocat", "{{step}} {{answer}} }}", "a".repeat(COMMENT_MAX_BYTES)]) expect(commentProblem(text)).toBeNull();
    for (const text of [" ", "{{branch}}", "{{ step }}", "{{step", "é".repeat(1_025)]) expect(commentProblem(text)).not.toBeNull();
    expect(writeComment(writeComment(base, "a", "yes", "x"), "a", "yes", null)).toStrictEqual(base);
  });

  it("moves steps, and names an empty step and a send-back rule left behind", () => {
    expect(moveStep(base, "b", -1).milestones.map((step) => step.id)).toEqual(["b", "a", "c"]);
    expect(moveStep(base, "a", -1)).toBe(base);
    expect(workflowProblems(addStep(base, "new"), [])).toEqual([{ stepId: "new", text: "Write the question." }]);
    expect(addStep(base, "new", 1).milestones.map((step) => step.id)).toEqual(["a", "new", "b", "c"]);
    const texts = workflowProblems(removeStep(FULL, "pr-review"), []).map((problem) => problem.text);
    expect(texts.some((text) => text.includes("send-back rule"))).toBe(true);
    const many = Array.from({ length: 25 }, (_, index) => ({ id: `s${index}` }));
    expect(workflowProblems(playbook(...many), [])[0]).toMatchObject({ stepId: null });
  });

  const question: PlaybookCheckDto = { id: "check-1", name: "Docs", kind: "agent", question: "The docs say so.", builtIn: false };
  const merged: PlaybookCheckDto = { id: "pr-merged", name: "PR is merged", kind: "deterministic", deterministicCheck: { kind: "pullRequestMerged", baseBranch: null }, builtIn: true };

  it("copies a Check into the step, and says when the two differ since", () => {
    const draft = applyCheck(addStep(base, "new"), "new", question);
    const step = draft.milestones[3]!;
    expect(step).toMatchObject({ title: "Docs", checkId: "check-1", completeWhen: "The docs say so.", deterministicCheck: null });
    expect(stepCheck(step, [question])).toEqual({ kind: "check", check: question, edited: false });
    expect(stepCheck(step, [{ ...question, question: "Other." }])).toMatchObject({ kind: "check", edited: true });
    expect(stepCheck(step, [])).toEqual({ kind: "removed" });
    expect(stepCheck(step, null)).toEqual({ kind: "own" });
    // Other words are the step's own question.
    expect(writeQuestion(draft, "new", "Mine.").milestones[3]).not.toHaveProperty("checkId");
  });

  it("needs no agent for a fact, and makes a fact about another branch the step's own", () => {
    const agents = { ...base, milestones: base.milestones.map((step) => ({ ...step, teamAgentId: "x", fixerTeamAgentId: "y" })) };
    const draft = applyCheck(agents, "a", merged);
    expect(draft.milestones[0]).toMatchObject({ title: "A", checkId: "pr-merged", completeWhen: "Pull request merged.", deterministicCheck: { kind: "pullRequestMerged", baseBranch: null } });
    expect(draft.milestones[0]).not.toHaveProperty("teamAgentId");
    expect(draft.milestones[0]).not.toHaveProperty("fixerTeamAgentId");
    const branch = writeBaseBranch(draft, "a", "main").milestones[0]!;
    expect(branch).toMatchObject({ completeWhen: "Pull request merged into main.", deterministicCheck: { baseBranch: "main" } });
    expect(branch).not.toHaveProperty("checkId");
    expect(workflowProblems(writeBaseBranch(draft, "a", "not a branch"), [])).toEqual([{ stepId: "a", text: "The branch is not a branch name." }]);
    expect(askOwnQuestion(draft, "a").milestones[0]).toMatchObject({ deterministicCheck: null, completeWhen: "Pull request merged." });
  });
});

/** The Workflow port over a connection that answers from `answer`. */
function port(identity: ConnectionIdentity, answer: (method: string, params: unknown) => unknown) {
  const sent: { method: string; params: unknown }[] = [];
  const connection = {
    scope: identity.scope,
    call: async (method: string, params: unknown) => {
      sent.push({ method, params });
      const value = answer(method, params);
      if (value instanceof ControlFailure) throw new TermLoopControlError(value.message, value.code, undefined, value.playbookExit);
      return value;
    },
  } as unknown as ControlConnection;
  return { workflow: daemonWorkflow(() => ({ connection, identity }), () => undefined), sent };
}

describe("saving a workflow", () => {
  it("sends every field this page does not edit back as it was received", async () => {
    const { workflow, sent } = port(ADMIN, (method) => method === "playbook.get" ? { playbook: FULL, stateRevision: 40 } : { playbook: { ...FULL, revision: 7 }, stateRevision: 41 });
    const draft = chooseStepEntries(chooseExit(FULL, "merged", "no", "stop"), FULL, 2);
    expect(await workflow.save(addStep(draft, "new"))).toMatchObject({ ok: true, playbook: { revision: 7 } });
    const kept = ({ routineId: _routine, ...rest }: PlaybookMilestoneDto) => rest;
    expect(sent[1]!.params).toStrictEqual({
      projectId: "p", activePipelineName: "Ship", activeHours: FULL.activeHours, watches: FULL.watches, maxStepEntries: 2,
      milestones: [
        kept(FULL.milestones[0]!), { ...kept(CHECK_STEP), onNo: { kind: "stop" } }, kept(FULL.milestones[2]!),
        { id: "new", title: "New step", gate: "automatic", retryDelaySeconds: 600, completeWhen: "", whileWaiting: { mode: "off", instructions: "" }, approver: null, deterministicCheck: null, agentReport: "off" },
      ],
      savedPipelines: [{ name: "Old", milestones: [kept(FULL.milestones[2]!)] }],
      expectedPlaybookRevision: 6, expectedRevision: 40,
    });
  });

  it("says which actions were taken away, for an update that leaves them out keeps them", async () => {
    const { workflow, sent } = port(ADMIN, (method) => method === "playbook.get" ? { playbook: FULL, stateRevision: 40 } : { playbook: FULL, stateRevision: 41 });
    await workflow.save(writeComment(writeComment(FULL, "verify", "no", null), "verify", "yes", "Done."));
    const [review, , verify] = (sent[1]!.params as PlaybookDto).milestones;
    expect(verify).toMatchObject({ onNoActions: [], onYesActions: [{ kind: "comment", text: "Done." }] });
    expect(review!.onNoActions).toEqual(FULL.milestones[0]!.onNoActions);
  });

  it("never overwrites a newer workflow, and passes on which step the server refused", async () => {
    const newer = port(ADMIN, () => ({ playbook: { ...FULL, revision: 7 }, stateRevision: 40 }));
    expect(await newer.workflow.save(FULL)).toEqual(PLAYBOOK_CHANGED);
    expect(newer.sent.map((entry) => entry.method)).toEqual(["playbook.get"]);
    const refusal = { problem: "neverDone", milestoneId: "verify" } as const;
    const refused = port(ADMIN, (method) => method === "playbook.get" ? { playbook: FULL, stateRevision: 40 } : new ControlFailure("invalidMessage", "playbook", refusal));
    expect(await refused.workflow.save(FULL)).toMatchObject({ ok: false, refusal });
  });

  it("lets a viewer read the Checks and nothing else", async () => {
    const list = { revision: 3, checks: [] };
    const { workflow, sent } = port(VIEWER, () => list);
    expect(await workflow.checks("p")).toEqual({ ok: true, value: list });
    for (const result of [await workflow.save(FULL), await workflow.saveCheck("p", 3, { name: "x", kind: "agent", question: "y" }), await workflow.deleteCheck("p", 3, "x")]) {
      expect(result).toMatchObject({ ok: false, message: expect.stringContaining("only view") });
    }
    expect(sent.map((entry) => entry.method)).toEqual(["playbookCheck.list"]);
  });

  it("answers a changed Check with the list after it, and a lost race as a conflict", async () => {
    const list = { revision: 4, checks: [] };
    const { workflow, sent } = port(ADMIN, () => list);
    expect(await workflow.saveCheck("p", 3, { name: "x", kind: "agent", question: "y" })).toEqual({ ok: true, value: list });
    expect(sent[0]).toEqual({ method: "playbookCheck.save", params: { projectId: "p", expectedRevision: 3, name: "x", kind: "agent", question: "y" } });
    const lost = port(ADMIN, () => new ControlFailure("conflict", "moved"));
    expect(await lost.workflow.deleteCheck("p", 3, "x")).toMatchObject({ ok: false, conflict: true });
  });
});

describe("a change that walks through exits", () => {
  const answer = (verdict: "passed" | "blocked") => ({ verdict, evidence: "seen", decidedAtEpochMs: NOW - 1_000, nextAttemptAtEpochMs: null });
  const change = (taskId: string, at: string, extra: Partial<ChangeSpec>): ChangeSpec => ({ taskId, title: taskId, createdAtEpochMs: NOW - 9_000, at, answers: {}, ...extra });
  const stoppedAt = (reason: "stepAnsweredNo" | "stepEntryLimitReached") => ({ milestoneId: "b", milestoneTitle: "Second", reason, evidence: "It <b>failed</b>.\u202E", stoppedAtEpochMs: NOW - 500, ...(reason === "stepEntryLimitReached" ? { limitedMilestoneId: "a", limitedMilestoneTitle: "First" } : {}) });
  const project = projectSnapshot({
    id: "p", name: "P", folder: "/p", pipelineName: "Ship", trackedBranches: ["main"],
    milestones: [{ id: "a", title: "First", onYes: goTo("c") }, { id: "b", title: "Second", onNo: { kind: "stop" } }, { id: "c", title: "Third", onNo: goTo("b") }],
    changes: [
      change("skips", "c", { answers: { a: answer("passed") }, route: { path: ["a", "c"], stepEntries: [{ milestoneId: "c", count: 2 }], lastExit: { milestoneId: "a", milestoneTitle: "First", answer: "yes", to: "step", toMilestoneId: "c", toMilestoneTitle: "Third", takenAtEpochMs: NOW } } }),
      change("stopped", "stopped", { answers: { b: answer("blocked") }, stopped: stoppedAt("stepAnsweredNo"), route: { path: ["a", "c", "b"], stepEntries: [] } }),
      change("limit", "stopped", { stopped: stoppedAt("stepEntryLimitReached") }),
      change("gone", "stopped", { stopped: { ...stoppedAt("stepAnsweredNo"), milestoneId: "removed" } }),
    ],
  }, NOW);
  const snapshot = { observedAtEpochMs: NOW, projects: [project] };
  const view = (taskId: string) => findChange(snapshot, "p", taskId)!;

  it("marks the steps it walked, not the ones before it in order", () => {
    const skips = view("skips");
    expect(skips.steps.map((step) => [step.state, step.walked, step.isCurrent])).toEqual([["passed", true, false], ["notReached", false, false], ["waiting", true, true]]);
    expect(skips.route).toEqual({ walked: [{ milestoneId: "a", title: "First", arrivals: 0 }, { milestoneId: "c", title: "Third", arrivals: 2 }], lastExit: "First was answered yes → Third" });
    const lastExit = (exit: object) => {
      const moved = { ...project, runtime: { ...project.runtime!, taskRoutes: [{ taskId: "skips", path: ["a", "c"], stepEntries: [], lastExit: { milestoneId: "c", milestoneTitle: "Third", answer: "no" as const, to: "step" as const, toMilestoneId: "a", toMilestoneTitle: "First", takenAtEpochMs: NOW, ...exit } }] } };
      return findChange({ ...snapshot, projects: [moved] }, "p", "skips")!.route!.lastExit;
    };
    // A watched step took it back: no step was answered.
    expect(lastExit({ watchReasons: [{ kind: "ciFailed", detail: "CI / build\u202E" }, { kind: "mergeConflict" }] })).toBe("Back to First: CI check CI / build failed and the pull request got a merge conflict");
    expect(lastExit({ watchReasons: [{ kind: "changesRequested", detail: "ada" }] })).toBe("Back to First: ada requested changes");
    expect(lastExit({ to: "stopped", stopReason: "stepEntryLimitReached", watchReasons: [{ kind: "reviewComment", detail: "src/a.ts" }] })).toBe("Stopped: a new review comment on src/a.ts");
    // An answer taken back returned it to a step the path kept more after.
    const back = { ...project, runtime: { ...project.runtime!, taskRoutes: [{ taskId: "skips", path: ["a", "c", "b"], stepEntries: [] }] } };
    expect(findChange({ ...snapshot, projects: [back] }, "p", "skips")!.route!.walked.map((step) => step.title)).toEqual(["First", "Third"]);
  });

  it("says a stopped change needs a person, and why", () => {
    const stopped = view("stopped");
    expect(stopped).toMatchObject({ verdict: "stopped", attention: { kind: "stopped", label: "Stopped at Second" }, positionTitle: "Stopped at Second", sinceEpochMs: NOW - 500 });
    expect(stopped.stop).toMatchObject({ reason: "Second was answered no, and the workflow ends there.", evidence: "It <b>failed</b>." });
    expect(view("limit").stop!.reason).toContain("It would go to First again");
    const board = projectBoard(project);
    expect(board.columns.at(-1)).toMatchObject({ id: "stopped", title: "Stopped", attentionCount: 3 });
  });

  it("lets a person move it from the step it stopped at, unless that step is gone", () => {
    expect(view("stopped").decisionBasis).toMatchObject({ passedMilestoneCount: 1 });
    expect(passedMilestoneCount("stopped", ["a", "b", "c"], project.runtime!)).toBe(1);
    expect(decisionChoices(view("stopped"))).toMatchObject({ pass: true, recheck: true });
    expect(view("gone").decisionBasis).toBeNull();
    const moved = applyFixtureDecision(project, { projectId: "p", taskId: "stopped", kind: "sendBack", fromPassedMilestoneCount: 1, toPassedMilestoneCount: 0, expectedPlaybookRevision: project.playbook!.revision, reason: "again" }, FIXTURE_ADMIN, NOW);
    expect(moved.outcome).toEqual({ kind: "recorded" });
    expect(findChange({ ...snapshot, projects: [moved.project] }, "p", "stopped")).toMatchObject({ stop: null, position: { kind: "step", milestoneId: "a" } });
  });
});
