import type { TaskCloseParams } from "@termloop/contract/current";
import type { TaskDeleteWorktreeReview } from "../model.js";

/// Close always removes the Task's worktree through `task.close`. The review
/// names the worktree the person inspected, so the daemon refuses a different
/// one, and carries what they chose to discard: content of a verified
/// checkout, or an unverified stale folder. Without a review the daemon
/// discards only build output Git ignores.
export function taskCloseParams(taskId: string, review?: TaskDeleteWorktreeReview): TaskCloseParams {
  if (!review) return { taskId };
  const reviewed: TaskCloseParams = {
    taskId,
    expectedManagedWorktreeOperationId: review.preview.managed_worktree_operation_id,
    expectedWorktreeGeneration: review.preview.worktree_generation,
  };
  if (review.kind === "discardStaleDirectory") {
    return { ...reviewed, acknowledgeUnverifiedDirectoryDeletion: true };
  }
  if (review.kind === "cleanup" && review.preview.destructive_cleanup.status === "available") {
    return { ...reviewed, acknowledgedContentBlockers: [...review.preview.destructive_cleanup.eligible_blockers] };
  }
  return reviewed;
}
