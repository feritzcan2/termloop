import { describe, expect, it } from "vitest";
import type { TaskWorktreeCleanupBlocker, TaskWorktreeCleanupPreviewDto } from "@termloop/contract/current";
import { taskCloseParams } from "../src/renderer/composition/task-close.js";

function preview(blockers: TaskWorktreeCleanupBlocker[], overrides: Partial<TaskWorktreeCleanupPreviewDto> = {}): TaskWorktreeCleanupPreviewDto {
  return {
    task_id: "task-1",
    managed_worktree_operation_id: "managed-1",
    worktree_generation: 2,
    target_path: "/repo-worktree",
    decision: blockers.length ? "refused" : "allowed",
    blockers,
    warnings: [],
    health: null,
    presence: null,
    destructive_cleanup: blockers.length
      ? { status: "available", eligible_blockers: blockers }
      : { status: "unavailable", eligible_blockers: [] },
    stale_resolution: { forget_status: "unavailable", disposal_status: "unavailable", blockers: [] },
    ...overrides,
  };
}

describe("task close params", () => {
  it("closes without a review, so the daemon discards only ignored build output", () => {
    expect(taskCloseParams("task-1")).toEqual({ taskId: "task-1" });
  });

  it("names the reviewed worktree and the content the person chose to discard", () => {
    expect(taskCloseParams("task-1", { kind: "cleanup", preview: preview(["untrackedContent", "ignoredContent"]) })).toEqual({
      taskId: "task-1",
      expectedManagedWorktreeOperationId: "managed-1",
      expectedWorktreeGeneration: 2,
      acknowledgedContentBlockers: ["untrackedContent", "ignoredContent"],
    });
  });

  it("acknowledges nothing when the reviewed worktree was clean", () => {
    expect(taskCloseParams("task-1", { kind: "cleanup", preview: preview([]) })).toEqual({
      taskId: "task-1",
      expectedManagedWorktreeOperationId: "managed-1",
      expectedWorktreeGeneration: 2,
    });
  });

  it("asks to delete an unverified stale folder only when the person chose it", () => {
    const stale = preview(["orphanedManagedDirectory"], {
      managed_worktree_operation_id: null,
      destructive_cleanup: { status: "unavailable", eligible_blockers: [] },
      stale_resolution: { forget_status: "available", disposal_status: "available", blockers: [] },
    });
    expect(taskCloseParams("task-1", { kind: "discardStaleDirectory", preview: stale })).toEqual({
      taskId: "task-1",
      expectedManagedWorktreeOperationId: null,
      expectedWorktreeGeneration: 2,
      acknowledgeUnverifiedDirectoryDeletion: true,
    });
  });
});
