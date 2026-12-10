//! Closing a Task always removes its checkout. Core never touches the
//! filesystem while closing; the daemon composes close from the journaled
//! archive and cleanup commands, and this decides what that cleanup may
//! discard.

use serde_json::{Value, json};
use termloop_domain::{WorktreeCleanupBlocker, WorktreeCleanupMode};

use super::policy::is_destructive_eligible;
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
    /// `task.discardStaleWorktree` params. The person reviewed the unverified
    /// folder and chose to delete it permanently.
    DiscardStaleDirectory(Value),
}

/// What the person approved when they reviewed the checkout before closing.
/// Without a review close discards only build output Git ignores.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskCloseConsent {
    /// Content blockers the person chose to discard with the checkout.
    acknowledged_content_blockers: Vec<WorktreeCleanupBlocker>,
    /// The person chose to delete an unverified stale folder.
    discard_stale_directory: bool,
    /// The checkout the person reviewed; close refuses a different one.
    reviewed: Option<(String, u64)>,
}

impl TaskCloseConsent {
    pub fn from_params(params: &Value) -> Result<Self, CoreError> {
        let acknowledged_content_blockers = match params.get("acknowledgedContentBlockers") {
            None | Some(Value::Null) => Vec::new(),
            Some(value) => serde_json::from_value(value.clone())
                .map_err(|_| CoreError::InvalidParams("acknowledgedContentBlockers".into()))?,
        };
        let discard_stale_directory = match params.get("acknowledgeUnverifiedDirectoryDeletion") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(value)) => *value,
            Some(_) => {
                return Err(CoreError::InvalidParams(
                    "acknowledgeUnverifiedDirectoryDeletion".into(),
                ));
            }
        };
        // A checkout without a managed proof is reviewed by generation alone.
        let reviewed = match (
            params.get("expectedManagedWorktreeOperationId"),
            params.get("expectedWorktreeGeneration"),
        ) {
            (None | Some(Value::Null), None | Some(Value::Null)) => None,
            (operation, Some(generation)) => {
                let operation_id = match operation {
                    None | Some(Value::Null) => String::new(),
                    Some(Value::String(value)) => value.clone(),
                    Some(_) => {
                        return Err(CoreError::InvalidParams(
                            "expectedManagedWorktreeOperationId".into(),
                        ));
                    }
                };
                let generation = generation
                    .as_u64()
                    .ok_or_else(|| CoreError::InvalidParams("expectedWorktreeGeneration".into()))?;
                Some((operation_id, generation))
            }
            (Some(_), None) => {
                return Err(CoreError::InvalidParams(
                    "expectedWorktreeGeneration".into(),
                ));
            }
        };
        Ok(Self {
            acknowledged_content_blockers,
            discard_stale_directory,
            reviewed,
        })
    }
}

impl CoreRuntime {
    pub fn task_close_checkout(&self, task_id: &str) -> Result<TaskCloseCheckout, CoreError> {
        self.ensure_no_task_provisioning(task_id)?;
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

    /// Close refuses while a checkout is being created, or a failed attempt
    /// may still leave one behind: the checkout would otherwise attach to the
    /// Task after close decided there was nothing to remove.
    pub(crate) fn ensure_no_task_provisioning(&self, task_id: &str) -> Result<(), CoreError> {
        match self
            .store
            .provisioning_operations()
            .iter()
            .find(|operation| operation.task_id == task_id)
        {
            Some(operation) => Err(CoreError::ProvisioningAlreadyInProgress {
                operation_id: operation.operation_id.clone(),
            }),
            None => Ok(()),
        }
    }

    /// Turns a fresh cleanup inspection into the removal close sends. An
    /// unverified stale folder the person chose to delete is discarded;
    /// otherwise a stale binding is forgotten. Build output Git ignores is
    /// regenerated, so close discards it, along with content the person
    /// acknowledged. Any other content is work only the person may discard, so
    /// close refuses and the caller changes nothing. A checkout other than the
    /// one the person reviewed is refused the same way. `agents_will_park`
    /// disregards attached Sessions the archive step is about to park. A
    /// failed earlier removal is resumed with its journaled intent, which the
    /// cleanup saga revalidates.
    pub fn task_close_removal(
        &self,
        task_id: &str,
        preview: &Value,
        agents_will_park: bool,
        consent: &TaskCloseConsent,
    ) -> Result<TaskCloseRemoval, CoreError> {
        let managed_operation_id = preview["managed_worktree_operation_id"]
            .as_str()
            .unwrap_or_default();
        let generation = preview["worktree_generation"].as_u64().unwrap_or_default();
        if consent
            .reviewed
            .as_ref()
            .is_some_and(|(operation_id, reviewed_generation)| {
                operation_id != managed_operation_id || *reviewed_generation != generation
            })
        {
            return Err(CoreError::ManagedWorktreeProofChanged {
                task_id: task_id.to_owned(),
                current_managed_worktree_operation_id: Some(managed_operation_id.to_owned())
                    .filter(|id| !id.is_empty()),
                current_worktree_generation: generation,
            });
        }
        let stale = &preview["stale_resolution"];
        let disposal = &stale["disposal_status"];
        let stale_request = || {
            json!({
                "operationId": termloop_platform::generate_uuid_v4(),
                "taskId": task_id,
                "expectedManagedWorktreeOperationId":
                    Some(managed_operation_id).filter(|id| !id.is_empty()),
                "expectedWorktreeGeneration": generation,
                "targetPath": preview["target_path"],
            })
        };
        if consent.discard_stale_directory {
            if disposal == "available"
                || (agents_will_park && disposal == "sessionRetirementRequired")
            {
                let mut request = stale_request();
                request["acknowledgeUnverifiedDirectoryDeletion"] = json!(true);
                return Ok(TaskCloseRemoval::DiscardStaleDirectory(request));
            }
            // The person chose to delete the folder, and an Agent still in it
            // keeps it; forgetting the binding instead would leave the folder
            // on disk behind their back.
            if disposal == "sessionRetirementRequired" {
                return Err(CoreError::WorktreeCleanupRefused {
                    task_id: task_id.to_owned(),
                    expected_managed_worktree_operation_id: managed_operation_id.to_owned(),
                    expected_worktree_generation: generation,
                    blockers: vec![WorktreeCleanupBlocker::SessionAttached],
                });
            }
        }
        if stale["forget_status"] == "available" {
            return Ok(TaskCloseRemoval::ForgetStaleBinding(stale_request()));
        }
        self.task_close_cleanup_request(
            task_id,
            preview,
            agents_will_park,
            &consent.acknowledged_content_blockers,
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
        acknowledged: &[WorktreeCleanupBlocker],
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
        // Ignored build output is always discarded; other content only when
        // the person acknowledged it and it is content the discard mode may
        // remove. The cleanup saga enforces the same rule again.
        let discarded = blockers
            .iter()
            .copied()
            .filter(|blocker| {
                *blocker == WorktreeCleanupBlocker::IgnoredContent
                    || (is_destructive_eligible(blocker) && acknowledged.contains(blocker))
            })
            .collect::<Vec<_>>();
        let refused = blockers
            .iter()
            .copied()
            .filter(|blocker| {
                let parked =
                    agents_will_park && *blocker == WorktreeCleanupBlocker::SessionAttached;
                !(discarded.contains(blocker) || parked)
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
        Ok(if discarded.is_empty() {
            request(operation_id, WorktreeCleanupMode::Safe, &[])
        } else {
            request(
                operation_id,
                WorktreeCleanupMode::DiscardCheckoutContent,
                &discarded,
            )
        })
    }
}
