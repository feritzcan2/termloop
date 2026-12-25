import type { PlaybookMilestoneDto } from "@termloop/contract/current";
import { describe, expect, it } from "vitest";
import { lineTree, type TreeBranch } from "../src/renderer/model/line-tree.js";
import { lineRows } from "../src/renderer/model/line-view.js";

const step = (id: string, more: Partial<PlaybookMilestoneDto> = {}): PlaybookMilestoneDto => ({ id, title: id, routineId: id, completeWhen: "x", gate: "automatic", whileWaiting: { mode: "off", instructions: "" }, retryDelaySeconds: 600, approver: null, deterministicCheck: null, agentReport: "off", ...more }) as PlaybookMilestoneDto;
const repair = (waits: boolean) => ({ kind: "pullRequest" as const, name: "Repair", instructions: "x", waits });
const tell = { kind: "comment" as const, text: "x" };

type Told = [string, ...unknown[]];
const told = (branches: readonly TreeBranch[]): Told[] => branches.map(({ word, gap, leads }) => [gap ? "gap" : word, ...leads.map((node) => [node.kind === "step" ? node.card.title : node.kind === "action" ? node.action.title : node.kind === "exit" ? node.exit.text : node.kind, ...told(node.branches)])]);
const tree = (...milestones: PlaybookMilestoneDto[]) => told(lineTree(lineRows({
  playbook: { projectId: "p", revision: 1, activePipelineName: "x", milestones, savedPipelines: [], updatedAtEpochMs: 1, independentLines: true },
  proposed: null, agents: [{ id: "fixer", name: "Fixer", provider: "codex" }], path: { kind: null, tracked: [] } as never, place: { enabled: true, ownDocker: false },
})[0]!));
const comment = "Comment on the pull request";

describe("a line as a tree", () => {
  it("puts the next step behind a pull request that holds it, and beside one that does not", () => {
    expect(tree(step("a", { onYesActions: [tell, repair(true)] }), step("b"))).toEqual([["", ["a", ["yes", ["Repair", ["", ["b"]]], [comment]]]]]);
    expect(tree(step("a", { onYesActions: [tell, repair(false)] }), step("b"))).toEqual([["", ["a", ["yes", ["b"], [comment], ["Repair"]]]]]);
    // After a no it only holds the question that is asked again.
    expect(tree(step("a", { onNoActions: [tell, repair(true)] }), step("b"))).toEqual([["", ["a", ["yes", ["b"]], ["no", [comment], ["Repair"]]]]]);
  });

  it("takes a no only once its fixer did not help", () => {
    expect(tree(step("a", { fixerTeamAgentId: "fixer", onNo: { kind: "stop" }, onNoActions: [tell] }))).toEqual([["", ["a", ["no", ["fixer", ["no", [comment]]]]]]]);
  });

  it("draws the next step where an answer leads to it, and apart where none does", () => {
    expect(tree(step("a", { onYes: { kind: "goTo", milestoneId: "c" }, onNo: { kind: "goTo", milestoneId: "b" } }), step("b"), step("c"))).toEqual([["", ["a", ["yes", ["goes to"]], ["no", ["b", ["yes", ["c"]]]]]]]);
    expect(tree(step("a", { onYes: { kind: "done" } }), step("b"))).toEqual([["", ["a", ["yes", ["ends this line"]], ["gap", ["b"]]]]]);
  });
});
