import { describe, expect, it } from "vitest";
import { TermLoopControlError, type WorkflowAssistantResult } from "@termloop/contract/current";
import type { ControlConnection } from "../src/renderer/access/access-connection.js";
import { projectBoard, findChange } from "../src/renderer/model/board-model.js";
import { decisionChoices } from "../src/renderer/model/decision-plan.js";
import { passedMilestoneCount, type ConnectionIdentity } from "../src/renderer/state/decision.js";
import { daemonWorkflow, WORKFLOW_ADMIN_METHODS, WORKFLOW_READ_METHODS, workflowAllowed } from "../src/renderer/transport/daemon/workflow.js";
import { projectSnapshot, type ChangeSpec } from "../src/renderer/transport/fixture/fixture-builders.js";
import { applyFixtureDecision } from "../src/renderer/transport/fixture/fixture-decide.js";
import { FIXTURE_ADMIN } from "../src/renderer/transport/fixture/fixture-data.js";
import { ControlFailure } from "./fake-access-server.js";

const NOW = Date.UTC(2026, 11, 22, 12, 0);
const ADMIN: ConnectionIdentity = { origin: "device", scope: "full", device: { deviceId: "a".repeat(32), deviceName: "Ayşe" } };
const VIEWER: ConnectionIdentity = { origin: "device", scope: "readOnly", device: { deviceId: "b".repeat(32), deviceName: "Laptop" } };

const goTo = (milestoneId: string) => ({ kind: "goTo" as const, milestoneId });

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
      await workflow.send("p", "x", null), await workflow.findChangePath("p"), await workflow.cancel("p", "t"), await workflow.apply("p", "x"), await workflow.discard("p", "x"),
      await workflow.clear("p"), await workflow.versions("p"), await workflow.restore("p", "v", null),
    ]) expect(result).toEqual({ ok: false, message: "This device can only view." });
    expect(sent.map((entry) => entry.method)).toEqual([...WORKFLOW_READ_METHODS]);
  });

  it("sends an admin's message, decision and restore, and reloads after what changes the workflow", async () => {
    const { workflow, sent, reloads } = port(ADMIN, () => accepted);
    expect(await workflow.send("p", "Add CI", { kind: "step", id: "review" })).toEqual({ ok: true, value: assistant });
    await workflow.send("p", "And", null);
    await workflow.findChangePath("p");
    await workflow.discard("p", "x");
    expect(reloads()).toBe(0);
    await workflow.apply("p", "x");
    await workflow.restore("p", "v1", "v2");
    expect(reloads()).toBe(2);
    expect(sent).toEqual([
      { method: "workflowAssistant.send", params: { projectId: "p", text: "Add CI", subject: { kind: "step", id: "review" } } },
      { method: "workflowAssistant.send", params: { projectId: "p", text: "And" } },
      { method: "workflowAssistant.findChangePath", params: { projectId: "p" } },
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
