import { validateMethodResult } from "@termloop/contract/current";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { DONE_COLUMN_ID, UNPLACED_COLUMN_ID, findChange, overview, projectBoard } from "../src/renderer/model/board-model.js";
import { projectChanges } from "../src/renderer/model/change-model.js";
import { projectSnapshot, type ChangeSpec, type ProjectSpec } from "../src/renderer/transport/fixture/fixture-builders.js";
import { demoSnapshot } from "../src/renderer/transport/fixture/fixture-data.js";
import { ChangeDetailView } from "../src/renderer/ui/ChangeDetail.js";

const NOW = Date.UTC(2026, 11, 21, 12, 0);
const H = 3_600_000;

function project(changes: ChangeSpec[], overrides: Partial<ProjectSpec> = {}): ProjectSpec {
  return {
    id: "p1",
    name: "Project One",
    folder: "/repo",
    pipelineName: "Pipeline",
    trackedBranches: ["development"],
    milestones: [
      { id: "review", title: "PR review" },
      { id: "merged", title: "Merged", check: { kind: "pullRequestMerged", baseBranch: "development" } },
      { id: "prod", title: "Verified in production", gate: "human", approver: "release captain" },
    ],
    changes,
    ...overrides,
  };
}

function change(taskId: string, at: string, answers: ChangeSpec["answers"] = {}, extra: Partial<ChangeSpec> = {}): ChangeSpec {
  return { taskId, title: `Change ${taskId}`, createdAtEpochMs: NOW - 10 * H, at, answers, ...extra };
}

const waiting = (decidedAgo: number, extra = {}) => ({ verdict: "waiting" as const, evidence: "waiting", decidedAtEpochMs: NOW - decidedAgo, nextAttemptAtEpochMs: null, ...extra });
const passed = (decidedAgo: number, extra = {}) => ({ verdict: "passed" as const, evidence: "ok", decidedAtEpochMs: NOW - decidedAgo, nextAttemptAtEpochMs: null, ...extra });
const blocked = (decidedAgo: number, extra = {}) => ({ verdict: "blocked" as const, evidence: "no", decidedAtEpochMs: NOW - decidedAgo, nextAttemptAtEpochMs: null, ...extra });

describe("projectBoard grouping", () => {
  it("puts each change in the column of the milestone the runtime lists it at, in Playbook order, then Done", () => {
    const board = projectBoard(projectSnapshot(project([
      change("a", "merged", { review: passed(5 * H) }),
      change("b", "review"),
      change("c", "done", { review: passed(9 * H), merged: passed(8 * H), prod: passed(7 * H) }),
    ]), NOW));
    expect(board.columns.map((column) => column.id)).toEqual(["review", "merged", "prod", DONE_COLUMN_ID]);
    expect(board.columns.map((column) => column.changes.map((value) => value.taskId))).toEqual([["b"], ["a"], [], ["c"]]);
    expect(board.columns.map((column) => column.gate)).toEqual(["automatic", "deterministic", "human", null]);
  });

  it("adds a 'not placed yet' column only when the runtime has not placed a change", () => {
    const placed = projectBoard(projectSnapshot(project([change("a", "review")]), NOW));
    expect(placed.columns.some((column) => column.id === UNPLACED_COLUMN_ID)).toBe(false);
    const unplaced = projectBoard(projectSnapshot(project([change("a", "unplaced")]), NOW));
    expect(unplaced.columns[0]?.id).toBe(UNPLACED_COLUMN_ID);
    expect(unplaced.columns[0]?.changes[0]?.taskId).toBe("a");
  });

  it("leaves closed Tasks off the board but still finds them by link", () => {
    const snapshot = projectSnapshot(project([change("a", "done", {}, { closed: true }), change("b", "review")]), NOW);
    const board = projectBoard(snapshot);
    expect(board.changeCount).toBe(1);
    const found = findChange({ observedAtEpochMs: NOW, projects: [snapshot] }, "p1", "a");
    expect(found?.closed).toBe(true);
  });

  it("sorts a column by urgency, then by how long each change has waited", () => {
    const board = projectBoard(projectSnapshot(project([
      change("young", "review", { review: waiting(1 * H, { waitingSinceEpochMs: NOW - 1 * H }) }),
      change("old", "review", { review: waiting(1 * H, { waitingSinceEpochMs: NOW - 8 * H }) }),
      change("stuck", "review", { review: blocked(1 * H, { waitingSinceEpochMs: NOW - 2 * H }) }),
    ]), NOW));
    expect(board.columns[0]?.changes.map((value) => value.taskId)).toEqual(["stuck", "old", "young"]);
  });

  it("reports no Playbook as a board without milestone columns", () => {
    const board = projectBoard(projectSnapshot(project([], { milestones: [] }), NOW));
    expect(board.pipelineName).toBeNull();
    expect(board.columns.map((column) => column.id)).toEqual([DONE_COLUMN_ID]);
  });
});

describe("needs a person", () => {
  const snapshot = projectSnapshot(project([
    change("blocked", "review", { review: blocked(1 * H) }),
    change("human", "prod", { review: passed(5 * H), merged: passed(4 * H), prod: waiting(2 * H) }),
    change("noEval", "review", {}, { evaluationReason: "noEvaluatorAgent" }),
    change("connector", "review", { review: waiting(1 * H, { waitingOn: { kind: "connector", reference: "Jira" } }) }),
    change("unauth", "merged", { review: passed(5 * H), merged: waiting(1 * H, { deterministicFallback: "unauthorized" }) }),
    change("transient", "merged", { review: passed(5 * H), merged: waiting(1 * H, { deterministicFallback: "timeout" }) }),
    change("moving", "review", { review: waiting(1 * H) }),
    change("checking", "review", {}, { evaluating: true }),
    change("finished", "done", { review: passed(5 * H), merged: passed(4 * H), prod: passed(3 * H) }),
  ]), NOW);
  const byId = new Map(projectChanges(snapshot).map((value) => [value.taskId, value]));

  it("selects blocked verdicts, human gates, missing evaluators and stuck checks", () => {
    expect(byId.get("blocked")?.attention?.kind).toBe("blocked");
    expect(byId.get("human")?.attention).toEqual({ kind: "humanGate", label: "Waiting for release captain to approve Verified in production" });
    expect(byId.get("noEval")?.attention?.kind).toBe("noEvaluator");
    expect(byId.get("connector")?.attention?.kind).toBe("cannotEvaluate");
    expect(byId.get("unauth")?.attention?.kind).toBe("cannotEvaluate");
  });

  it("does not select changes that are moving on their own", () => {
    for (const id of ["transient", "moving", "checking", "finished"]) expect(byId.get(id)?.attention).toBeNull();
  });

  it("lists every such change in the overview, blocked first", () => {
    const model = overview({ observedAtEpochMs: NOW, projects: [snapshot] });
    expect(model.needsPerson.map((value) => value.taskId)).toEqual(["blocked", "noEval", "connector", "unauth", "human"]);
    expect(model.projects[0]?.attentionCount).toBe(5);
  });

  it("reports the verdict at the current step", () => {
    expect(byId.get("checking")?.verdict).toBe("evaluating");
    expect(byId.get("noEval")?.verdict).toBe("pending");
    expect(byId.get("blocked")?.verdict).toBe("blocked");
    expect(byId.get("finished")?.verdict).toBe("done");
  });
});

describe("change path", () => {
  it("states every milestone and marks the current one", () => {
    const [view] = projectChanges(projectSnapshot(project([
      change("a", "merged", { merged: waiting(1 * H, { waitingOn: { kind: "pullRequest", reference: "#12" } }) }),
    ]), NOW));
    expect(view?.steps.map((step) => [step.milestoneId, step.state, step.isCurrent])).toEqual([
      ["review", "notRecorded", false],
      ["merged", "waiting", true],
      ["prod", "notReached", false],
    ]);
    expect(view?.steps[1]?.waitingOn).toBe("Pull request #12");
    expect(view?.steps[1]?.checkLabel).toBe("Pull request merged into development");
  });

  it("flags a verdict given for a commit older than the pull request head", () => {
    const [view] = projectChanges(projectSnapshot(project([
      change("a", "merged", {
        review: passed(5 * H, { reviewedHeadOid: "1111111111111111111111111111111111111111" }),
        merged: waiting(1 * H, { reviewedHeadOid: "2222222222222222222222222222222222222222" }),
      }, { headOid: "2222222222222222222222222222222222222222" }),
    ]), NOW));
    expect(view?.steps[0]?.reviewedOlderCommit).toBe(true);
    expect(view?.steps[1]?.reviewedOlderCommit).toBe(false);
    expect(view?.verdictOnOlderCommit).toBe(false);
    expect(view?.headCommit).toBe("2222222");
  });

  it("does not flag anything when the head commit is unknown", () => {
    const [view] = projectChanges(projectSnapshot(project([
      change("a", "review", { review: waiting(1 * H, { reviewedHeadOid: "1111111111111111111111111111111111111111" }) }),
    ]), NOW));
    expect(view?.verdictOnOlderCommit).toBe(false);
    expect(view?.headCommit).toBe("1111111");
  });

  it("measures time at a step from when the change started waiting there", () => {
    const [view] = projectChanges(projectSnapshot(project([
      change("a", "review", { review: waiting(1 * H, { waitingSinceEpochMs: NOW - 6 * H }) }),
    ]), NOW));
    expect(view?.sinceEpochMs).toBe(NOW - 6 * H);
    const [fresh] = projectChanges(projectSnapshot(project([change("b", "review")]), NOW));
    expect(fresh?.sinceEpochMs).toBe(NOW - 10 * H);
  });

});

describe("where a change is", () => {
  const OWN = "1111111111111111111111111111111111111111";
  const PROMOTED = "2222222222222222222222222222222222222222";
  const pr = { number: 7, owner: "acme", repository: "api", headBranch: "feat/x", baseBranch: "development", author: "me" };

  it("reads landings from the Task DTO in order of arrival, telling its own pull request from a promotion", () => {
    const [view] = projectChanges(projectSnapshot(project([change("a", "done", {}, {
      pullRequest: pr,
      landings: [
        { branch: "development", commit_oid: OWN, pull_request_number: 7, landed_at_epoch_ms: NOW - 5 * H },
        { branch: "master", commit_oid: PROMOTED, pull_request_number: 12, landed_at_epoch_ms: NOW - 1 * H },
      ],
    })]), NOW));
    expect(view?.landings).toEqual([
      { branch: "development", commit: "1111111", pullRequestNumber: 7, carrier: "own", landedAtEpochMs: NOW - 5 * H },
      { branch: "master", commit: "2222222", pullRequestNumber: 12, carrier: "promotion", landedAtEpochMs: NOW - 1 * H },
    ]);
    expect(view?.furthestBranch).toBe("master");
  });

  it("treats the first landing as the change's own when no pull request candidate is known", () => {
    const [view] = projectChanges(projectSnapshot(project([change("a", "done", {}, {
      landings: [
        { branch: "development", commit_oid: OWN, pull_request_number: 7, landed_at_epoch_ms: NOW - 5 * H },
        { branch: "master", commit_oid: PROMOTED, pull_request_number: 12, landed_at_epoch_ms: NOW - 1 * H },
      ],
    })]), NOW));
    expect(view?.landings.map((landing) => landing.carrier)).toEqual(["own", "promotion"]);
  });

  it("shows a branch the change reached by a direct merge without a pull request", () => {
    const snapshot = projectSnapshot(project([change("a", "done", {}, {
      pullRequest: pr,
      landings: [{ branch: "development", commit_oid: OWN, pull_request_number: 7, landed_at_epoch_ms: NOW - 5 * H }],
    })]), NOW);
    const direct = { branch: "master", commit_oid: PROMOTED, short_oid: "2222222", landed_at_epoch_ms: NOW - 1 * H };
    const [view] = projectChanges({ ...snapshot, tasks: snapshot.tasks.map((task) => ({ ...task, direct_merge_landings: [direct] })) });
    expect(view?.landings.map((landing) => landing.carrier)).toEqual(["own", "direct"]);
    expect(view?.landings[1]?.pullRequestNumber).toBeNull();
    expect(view?.furthestBranch).toBe("master");
    const markup = renderToStaticMarkup(createElement(ChangeDetailView, { change: view!, now: NOW }));
    expect(markup).toContain("<dt>Carried by</dt><dd>Reached master by a direct merge</dd>");
  });

  it("reports no landing and no furthest branch when the DTO carries none", () => {
    const [view] = projectChanges(projectSnapshot(project([change("a", "review")]), NOW));
    expect(view?.landings).toEqual([]);
    expect(view?.furthestBranch).toBeNull();
  });

  it("cleans branch names that came from outside TermLoop", () => {
    const [view] = projectChanges(projectSnapshot(project([change("a", "done", {}, {
      landings: [{ branch: "rel\u202Eease\nx", commit_oid: OWN, pull_request_number: 7, landed_at_epoch_ms: NOW }],
    })]), NOW));
    expect(view?.landings[0]?.branch).toBe("release x");
  });
});

describe("pull request closed without merging", () => {
  const snapshot = projectSnapshot(project([
    change("closed", "merged", { review: passed(5 * H), merged: waiting(1 * H) }, { closedUnmerged: true }),
    change("blocked", "review", { review: blocked(1 * H) }),
    change("moving", "review", { review: waiting(1 * H) }),
    change("gone", "merged", {}, { closedUnmerged: true, closed: true }),
  ]), NOW);
  const byId = new Map(projectChanges(snapshot).map((value) => [value.taskId, value]));

  it("is its own verdict and needs a person, ahead of a blocked change", () => {
    const view = byId.get("closed");
    expect(view?.closedUnmerged).toBe(true);
    expect(view?.verdict).toBe("closedUnmerged");
    expect(view?.attention?.kind).toBe("closedUnmerged");
    const model = overview({ observedAtEpochMs: NOW, projects: [snapshot] });
    expect(model.needsPerson.map((value) => value.taskId)).toEqual(["closed", "blocked"]);
    expect(model.projects[0]?.attentionCount).toBe(2);
    expect(projectBoard(snapshot).columns.find((column) => column.id === "merged")?.attentionCount).toBe(1);
  });

  it("stays on the board at its step, and asks nothing of a person once the Task is closed", () => {
    expect(byId.get("closed")?.position).toEqual({ kind: "step", milestoneId: "merged", index: 1 });
    const gone = findChange({ observedAtEpochMs: NOW, projects: [snapshot] }, "p1", "gone");
    expect(gone?.closed).toBe(true);
    expect(gone?.closedUnmerged).toBe(true);
    expect(gone?.attention).toBeNull();
    expect(gone?.verdict).not.toBe("closedUnmerged");
  });
});

describe("pull request facts", () => {
  it("withholds a non-https link and cleans the untrusted title", () => {
    const [view] = projectChanges(projectSnapshot(project([change("a", "review", {}, {
      pullRequest: { number: 7, owner: "acme", repository: "api", title: "x\u202Eevil", url: "javascript:alert(1)", headBranch: "h", baseBranch: "development", author: "me" },
    })]), NOW));
    expect(view?.pullRequest?.url).toBeNull();
    expect(view?.pullRequest?.title).toBe("xevil");
    expect(view?.pullRequest?.ref).toBe("acme/api#7");
  });
});

describe("demo fixture", () => {
  const snapshot = demoSnapshot(NOW);
  const model = overview(snapshot);

  it("covers every situation the dashboard must show", () => {
    const all = snapshot.projects.flatMap((value) => projectChanges(value));
    expect(all.length).toBeGreaterThanOrEqual(12);
    const verdicts = new Set(all.map((value) => value.verdict));
    // A pass moves a change on, so passes show on the path rather than as a card verdict.
    for (const verdict of ["waiting", "blocked", "evaluating", "pending", "done"] as const) expect(verdicts).toContain(verdict);
    expect(all.some((value) => value.steps.some((step) => step.state === "passed"))).toBe(true);
    expect(all.some((value) => value.pullRequest?.draft)).toBe(true);
    expect(all.some((value) => value.steps.some((step) => step.reviewedOlderCommit))).toBe(true);
    expect(all.some((value) => value.steps.some((step) => step.evidence.includes("the pull request head is now")))).toBe(true);
    expect(all.some((value) => value.landings.some((landing) => landing.branch === "master" && landing.carrier === "promotion"))).toBe(true);
    expect(all.some((value) => value.landings.length === 0)).toBe(true);
    expect(model.needsPerson.some((value) => value.verdict === "closedUnmerged")).toBe(true);
    expect(all.some((value) => value.pullRequest && value.pullRequest.url === null)).toBe(true);
    expect(model.needsPerson.some((value) => value.attention?.kind === "blocked" && value.steps.some((step) => step.evidence.includes("A person should look")))).toBe(true);
  });

  it("sends Tasks that the generated contract's task.list validator accepts, strictly", () => {
    for (const project of snapshot.projects) {
      expect(validateMethodResult("task.list", { items: project.tasks, next_cursor: null }, true)).toBe(true);
    }
    const tasks = snapshot.projects.flatMap((value) => value.tasks);
    expect(tasks.some((task) => task.pull_request_landings?.length)).toBe(true);
    expect(tasks.some((task) => task.pull_request_closed_unmerged === true)).toBe(true);
  });

  it("has an empty Project and a Project whose source needs attention", () => {
    expect(model.projects.some((value) => value.changeCount === 0)).toBe(true);
    const boards = snapshot.projects.map(projectBoard);
    expect(boards.some((value) => value.sources.some((source) => source.runtimeState === "attention"))).toBe(true);
  });
});
