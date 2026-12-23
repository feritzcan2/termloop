import { describe, expect, it } from "vitest";
import { TermLoopControlError, type PlaybookMilestoneDto, type WorkflowAssistantResult } from "@termloop/contract/current";
import type { ControlConnection } from "../src/renderer/access/access-connection.js";
import { projectBoard, findChange } from "../src/renderer/model/board-model.js";
import { decisionChoices } from "../src/renderer/model/decision-plan.js";
import { noTarget, yesTarget } from "../src/renderer/model/workflow-exits.js";
import { flowLayout, flowLinePaths, ownPoints, type FlowBox, type FlowLayout } from "../src/renderer/model/workflow-flow.js";
import { passedMilestoneCount, type ConnectionIdentity } from "../src/renderer/state/decision.js";
import { daemonWorkflow, WORKFLOW_ADMIN_METHODS, WORKFLOW_READ_METHODS, workflowAllowed } from "../src/renderer/transport/daemon/workflow.js";
import { milestone, projectSnapshot, type ChangeSpec, type MilestoneSpec } from "../src/renderer/transport/fixture/fixture-builders.js";
import { applyFixtureDecision } from "../src/renderer/transport/fixture/fixture-decide.js";
import { FIXTURE_ADMIN } from "../src/renderer/transport/fixture/fixture-data.js";
import { ControlFailure } from "./fake-access-server.js";

const NOW = Date.UTC(2026, 11, 22, 12, 0);
const ADMIN: ConnectionIdentity = { origin: "device", scope: "full", device: { deviceId: "a".repeat(32), deviceName: "Ayşe" } };
const VIEWER: ConnectionIdentity = { origin: "device", scope: "readOnly", device: { deviceId: "b".repeat(32), deviceName: "Laptop" } };

const goTo = (milestoneId: string) => ({ kind: "goTo" as const, milestoneId });
const steps = (...specs: Omit<MilestoneSpec, "title">[]): PlaybookMilestoneDto[] => specs.map((spec) => milestone({ title: spec.id.toUpperCase(), ...spec }));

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

  it("leads a proposal's exits past a step it removes, which stays on the rail", () => {
    const flow = flowLayout(steps({ id: "a", onYes: goTo("c") }, { id: "b" }, { id: "c" }), 1000, 0, new Set(["b"]));
    expectClean(flow);
    expect(flow.steps).toHaveLength(3);
    expect(drawn(flow)).toEqual([[0, "yes", "yes"]]);
    expect(flow.lines.filter((line) => line.kind === "next").map((line) => line.step)).toEqual([null, 0, 1, 2]);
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

/** The Workflow port over a connection that answers from `answer`. */
function port(identity: ConnectionIdentity, answer: (method: string, params: unknown) => unknown) {
  const sent: { method: string; params: unknown }[] = [];
  let reloads = 0;
  const connection = {
    scope: identity.scope,
    call: async (method: string, params: unknown) => {
      sent.push({ method, params });
      const value = answer(method, params);
      if (value instanceof ControlFailure) throw new TermLoopControlError(value.message, value.code, undefined);
      return value;
    },
  } as unknown as ControlConnection;
  return { workflow: daemonWorkflow(() => ({ connection, identity }), () => { reloads += 1; }), sent, reloads: () => reloads };
}

describe("what the Workflow page sends", () => {
  const assistant = { projectId: "p", messages: [] };
  const accepted: WorkflowAssistantResult = { accepted: true, assistant };

  it("names no way to write a workflow, a Job or an agent, whoever is signed in", () => {
    for (const method of WORKFLOW_ADMIN_METHODS) {
      expect(workflowAllowed(method, "full", ADMIN)).toBe(true);
      expect(workflowAllowed(method, "readOnly", ADMIN)).toBe(false);
      expect(workflowAllowed(method, "full", VIEWER)).toBe(false);
      expect(workflowAllowed(method, "full", null)).toBe(false);
    }
    for (const method of WORKFLOW_READ_METHODS) expect(workflowAllowed(method, "readOnly", VIEWER)).toBe(true);
    for (const method of ["playbook.update", "playbookCheck.save", "playbookCheck.delete", "teamAgent.create", "teamAgent.update", "teamAgent.delete", "access.pairCreate"]) {
      expect(workflowAllowed(method, "full", ADMIN)).toBe(false);
    }
  });

  it("refuses everything but reading for a viewer, before sending it", async () => {
    const { workflow, sent } = port(VIEWER, (method) => method === "playbookJob.list" ? { revision: 1, jobs: [] } : { assistant });
    expect(await workflow.jobs("p")).toEqual({ ok: true, value: [] });
    expect(await workflow.assistant("p")).toEqual({ ok: true, value: assistant });
    for (const result of [
      await workflow.send("p", "x", null), await workflow.cancel("p", "t"), await workflow.apply("p", "x"), await workflow.discard("p", "x"),
      await workflow.clear("p"), await workflow.versions("p"), await workflow.restore("p", "v", null),
    ]) expect(result).toEqual({ ok: false, message: "This device can only view." });
    expect(sent.map((entry) => entry.method)).toEqual([...WORKFLOW_READ_METHODS]);
  });

  it("sends an admin's message, decision and restore, and reloads after what changes the workflow", async () => {
    const { workflow, sent, reloads } = port(ADMIN, () => accepted);
    expect(await workflow.send("p", "Add CI", { kind: "step", id: "review" })).toEqual({ ok: true, value: assistant });
    await workflow.send("p", "And", null);
    await workflow.discard("p", "x");
    expect(reloads()).toBe(0);
    await workflow.apply("p", "x");
    await workflow.restore("p", "v1", "v2");
    expect(reloads()).toBe(2);
    expect(sent).toEqual([
      { method: "workflowAssistant.send", params: { projectId: "p", text: "Add CI", subject: { kind: "step", id: "review" } } },
      { method: "workflowAssistant.send", params: { projectId: "p", text: "And" } },
      { method: "workflowAssistant.discard", params: { projectId: "p", proposalId: "x" } },
      { method: "workflowAssistant.apply", params: { projectId: "p", proposalId: "x" } },
      { method: "configuration.versionRestore", params: { projectId: "p", versionId: "v1", expectedActiveVersionId: "v2" } },
    ]);
  });

  it("says why the server refused, with how things stand", async () => {
    const refused = (refusal: WorkflowAssistantResult["refusal"], detail?: string) => port(ADMIN, () => ({ accepted: false, refusal, ...(detail ? { detail } : {}), assistant })).workflow.apply("p", "x");
    expect(await refused("movedOn")).toEqual({ ok: false, message: "The workflow changed since this was proposed. Nothing was applied.", standing: assistant });
    expect(await refused("invalid", "step\u202e gone")).toMatchObject({ message: "It can no longer be applied: step gone" });
    const older = port(ADMIN, () => new ControlFailure("methodNotFound", "no")).workflow;
    expect(await older.assistant("p")).toEqual({ ok: false, message: "This server runs an older version without the assistant." });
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
