//! Closing a Task always removes its checkout. Core never touches the
//! filesystem while closing; the daemon composes close from the journaled
//! archive and cleanup commands, and this decides what that cleanup may
//! discard.

use serde_json::{Value, json};
use termloop_domain::{WorktreeCleanupBlocker, WorktreeCleanupMode};

use super::projection::{cleanup_blocker_name, cleanup_mode_name};
use crate::{CoreError, CoreRuntime};

/// What closing a Task must do with its checkout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskCloseCheckout {
    /// Nothing is on disk: close only parks the Task's Agents.
    Absent,
    /// The checkout is removed before the Task settles closed. An active Task
    /// is archived first, which parks its Agents so they return on reopen.
    Remove { archive_first: bool },
}

/// How close takes the checkout away.
#[derive(Debug, Clone, PartialEq)]
pub enum TaskCloseRemoval {
    /// `task.cleanupWorktree` params that remove the checkout from disk.
    Cleanup(Value),
    /// `task.forgetStaleWorktree` params. The folder no longer is the Task's
    /// checkout, so close only drops the binding and never touches the
    /// folder, which may now hold someone else's work.
    ForgetStaleBinding(Value),
}

impl CoreRuntime {
    pub fn task_close_checkout(&self, task_id: &str) -> Result<TaskCloseCheckout, CoreError> {
        let task = self
            .store
            .tasks()
            .iter()
            .find(|task| task.id == task_id)
            .ok_or(CoreError::NotFound)?;
        Ok(match task.worktree {
            None => TaskCloseCheckout::Absent,
            Some(_) => TaskCloseCheckout::Remove {
                archive_first: task.archived_at_epoch_ms.is_none(),
            },
        })
    }

    /// Turns a fresh cleanup inspection into the removal close sends. A stale
    /// binding is forgotten. Build output Git ignores is regenerated, so close
    /// discards it. Any other content is work only the person may discard, so
    /// close refuses and the caller changes nothing. `agents_will_park`
    /// disregards attached Sessions the archive step is about to park. A
    /// failed earlier removal is resumed with its journaled intent, which the
    /// cleanup saga revalidates.
    pub fn task_close_removal(
        &self,
        task_id: &str,
        preview: &Value,
        agents_will_park: bool,
    ) -> Result<TaskCloseRemoval, CoreError> {
        let managed_operation_id = preview["managed_worktree_operation_id"]
            .as_str()
            .unwrap_or_default();
        let generation = preview["worktree_generation"].as_u64().unwrap_or_default();
        if preview["stale_resolution"]["forget_status"] == "available" {
            return Ok(TaskCloseRemoval::ForgetStaleBinding(json!({
                "operationId": termloop_platform::generate_uuid_v4(),
                "taskId": task_id,
                "expectedManagedWorktreeOperationId":
                    Some(managed_operation_id).filter(|id| !id.is_empty()),
                "expectedWorktreeGeneration": generation,
                "targetPath": preview["target_path"],
            })));
        }
        self.task_close_cleanup_request(
            task_id,
            preview,
            agents_will_park,
            managed_operation_id,
            generation,
        )
        .map(TaskCloseRemoval::Cleanup)
    }

    fn task_close_cleanup_request(
        &self,
        task_id: &str,
        preview: &Value,
        agents_will_park: bool,
        managed_operation_id: &str,
        generation: u64,
    ) -> Result<Value, CoreError> {
        let request = |operation_id: String, mode, blockers: &[WorktreeCleanupBlocker]| {
            json!({
                "operationId": operation_id,
                "taskId": task_id,
                "expectedManagedWorktreeOperationId": managed_operation_id,
                "expectedWorktreeGeneration": generation,
                "cleanupMode": cleanup_mode_name(mode),
                "acknowledgedContentBlockers":
                    blockers.iter().map(cleanup_blocker_name).collect::<Vec<_>>(),
            })
        };
        if let Some(failed) = self
            .store
            .cleanup_operations()
            .iter()
            .find(|operation| operation.task_id == task_id && operation.failure.is_some())
        {
            return Ok(request(
                failed.operation_id.clone(),
                failed.cleanup_mode,
                &failed.acknowledged_content_blockers,
            ));
        }
        let blockers: Vec<WorktreeCleanupBlocker> =
            serde_json::from_value(preview["blockers"].clone())
                .map_err(|_| CoreError::InvalidParams("blockers".into()))?;
        let refused = blockers
            .iter()
            .copied()
            .filter(|blocker| {
                *blocker != WorktreeCleanupBlocker::IgnoredContent
                    && !(agents_will_park && *blocker == WorktreeCleanupBlocker::SessionAttached)
            })
            .collect::<Vec<_>>();
        if !refused.is_empty() || managed_operation_id.is_empty() {
            return Err(CoreError::WorktreeCleanupRefused {
                task_id: task_id.to_owned(),
                expected_managed_worktree_operation_id: managed_operation_id.to_owned(),
                expected_worktree_generation: generation,
                blockers: refused,
            });
        }
        let operation_id = termloop_platform::generate_uuid_v4();
        Ok(
            if blockers.contains(&WorktreeCleanupBlocker::IgnoredContent) {
                request(
                    operation_id,
                    WorktreeCleanupMode::DiscardCheckoutContent,
                    &[WorktreeCleanupBlocker::IgnoredContent],
                )
            } else {
                request(operation_id, WorktreeCleanupMode::Safe, &[])
            },
        )
    }
}
