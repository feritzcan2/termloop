use std::path::Path;

use serde_json::{Value, json};
use termloop_domain::{
    SessionKind, TaskArchiveOperation, TaskArchiveOperationState, TaskArchiveTarget,
    TaskSuspensionReason, WorktreeCleanupOutcome, WorktreeCleanupStage,
    WorktreeStaleResolutionMode,
};

use super::health::comparison_key;
use crate::{CoreError, CoreRuntime, required_string, store_error, terminal_error};

#[derive(Clone)]
pub struct TaskArchiveRetirementPlan {
    task_id: String,
    operation_id: String,
    session_ids: Vec<String>,
}

impl TaskArchiveRetirementPlan {
    pub fn task_id(&self) -> &str {
        &self.task_id
    }
    pub fn operation_id(&self) -> &str {
        &self.operation_id
    }
    pub fn session_ids(&self) -> &[String] {
        &self.session_ids
    }
}

#[derive(Clone)]
pub(crate) struct TaskArchivePreviewTicket {
    task_updated_at_epoch_ms: u64,
    operation: TaskArchiveOperation,
    blockers: Vec<String>,
    blocker_session_ids: Vec<String>,
}

impl TaskArchivePreviewTicket {
    pub(crate) fn task_id(&self) -> &str {
        &self.operation.task_id
    }
}

impl CoreRuntime {
    pub(crate) fn archived_task_cleanup_guard(
        &self,
        task_id: &str,
    ) -> Result<Option<(u64, Vec<String>)>, CoreError> {
        let task = self
            .store
            .tasks()
            .iter()
            .find(|task| task.id == task_id)
            .ok_or(CoreError::NotFound)?;
        let Some(archived_at_epoch_ms) = task.archived_at_epoch_ms else {
            return Ok(None);
        };
        if self
            .store
            .task_archive_operations()
            .iter()
            .any(|operation| operation.task_id == task_id)
        {
            return Err(CoreError::InvalidParams(
                "archivedTaskDeleteInProgress".into(),
            ));
        }
        let mut declared_cohort = self
            .store
            .task_archive_suspensions()
            .iter()
            .filter(|suspension| suspension.task_id.as_deref() == Some(task_id))
            .map(|suspension| suspension.session_id.clone())
            .collect::<Vec<_>>();
        declared_cohort.sort();
        declared_cohort.dedup();
        let target_path = task.worktree.as_ref().map(|binding| binding.path.as_str());
        let Some(target_path) = target_path else {
            return Ok(Some((archived_at_epoch_ms, declared_cohort)));
        };
        // A checkout already gone from disk holds nothing to protect, the same
        // as one whose removal is under way; any other unresolvable path
        // fails closed.
        let target_key = match comparison_key(Path::new(target_path)) {
            Ok(key) => key,
            Err(_error)
                if matches!(
                    termloop_platform::canonical_directory_if_exists(Path::new(target_path)),
                    Ok(None)
                ) || self.store.cleanup_operations().iter().any(|operation| {
                    operation.task_id == task_id
                        && matches!(
                            operation.stage,
                            termloop_domain::WorktreeCleanupStage::RemovePrepared
                                | termloop_domain::WorktreeCleanupStage::RemovalVerified
                                | termloop_domain::WorktreeCleanupStage::BindingCleared
                        )
                }) =>
            {
                return Ok(Some((archived_at_epoch_ms, declared_cohort)));
            }
            Err(error) => return Err(error),
        };
        let mut cohort = Vec::new();
        for suspension in self
            .store
            .task_archive_suspensions()
            .iter()
            .filter(|suspension| suspension.task_id.as_deref() == Some(task_id))
        {
            let Some(session) = self.store.sessions().iter().find(|session| {
                session.id == suspension.session_id && session.project_id == task.project_id
            }) else {
                continue;
            };
            let Some(session_key) = self.session_containment_key(session, &target_key)? else {
                continue;
            };
            if target_key.contains_or_equals(&session_key) {
                cohort.push(session.id.clone());
            }
        }
        cohort.sort();
        cohort.dedup();
        let cohort_ids = cohort
            .iter()
            .map(String::as_str)
            .collect::<std::collections::HashSet<_>>();
        for session in self
            .store
            .sessions()
            .iter()
            .filter(|session| session.project_id == task.project_id)
        {
            let Some(session_key) = self.session_containment_key(session, &target_key)? else {
                continue;
            };
            if target_key.contains_or_equals(&session_key)
                && !cohort_ids.contains(session.id.as_str())
            {
                return Err(CoreError::InvalidParams("archivedTaskDeleteRefused".into()));
            }
        }
        Ok(Some((archived_at_epoch_ms, cohort)))
    }

    pub(crate) fn ensure_task_cleanup_allowed(
        &self,
        task_id: &str,
    ) -> Result<Option<u64>, CoreError> {
        self.archived_task_cleanup_guard(task_id)
            .map(|guard| guard.map(|(archived_at_epoch_ms, _)| archived_at_epoch_ms))
    }

    pub(crate) fn ensure_task_active(&self, task_id: &str) -> Result<(), CoreError> {
        let task = self
            .store
            .tasks()
            .iter()
            .find(|task| task.id == task_id)
            .ok_or(CoreError::NotFound)?;
        if task.archived_at_epoch_ms.is_some() {
            Err(CoreError::TaskArchived {
                task_id: task_id.to_owned(),
            })
        } else {
            Ok(())
        }
    }

    pub(crate) fn reconcile_task_archive_operations(&mut self) {
        for operation in self.store.task_archive_operations().to_vec() {
            if operation.state == TaskArchiveOperationState::RecoveryAttention {
                self.release_uncommitted_task_archive(&operation);
                continue;
            }
            let exact_task = self.store.tasks().iter().any(|task| {
                task.id == operation.task_id
                    && task.project_id == operation.project_id
                    && task.archived_at_epoch_ms.is_none()
                    && task.worktree.as_ref().map(|binding| binding.path.as_str())
                        == operation.worktree_path.as_deref()
                    && task.worktree_generation == operation.worktree_generation
            });
            let exact_sessions = operation.targets.iter().all(|target| {
                self.store.sessions().iter().any(|session| {
                    session.id == target.session_id
                        && session.project_id == operation.project_id
                        && session.runtime_epoch == target.runtime_epoch
                }) && self
                    .terminal
                    .contains_session(&target.session_id)
                    .is_ok_and(|live| !live)
            });
            if exact_task
                && exact_sessions
                && self
                    .store
                    .commit_task_archive(
                        &self.write_authority,
                        &operation.task_id,
                        &operation.operation_id,
                        termloop_platform::current_epoch_ms(),
                    )
                    .is_ok()
            {
                continue;
            }
            let _ = self.store.mark_task_archive_recovery_attention(
                &self.write_authority,
                &operation.task_id,
                &operation.operation_id,
            );
        }
    }

    /// An archive that failed before commit parked nothing: its Task stays
    /// unarchived and the commit is what creates suspensions. Left in place it
    /// reserves the checkout against every resume and holds its Agents against
    /// close, and when the Task is no longer open nothing else ever clears it.
    /// Release it once none of its Agents is still running here.
    fn release_uncommitted_task_archive(&mut self, operation: &TaskArchiveOperation) {
        let task_unarchived = self
            .store
            .tasks()
            .iter()
            .any(|task| task.id == operation.task_id && task.archived_at_epoch_ms.is_none());
        let targets_stopped = operation.targets.iter().all(|target| {
            self.terminal
                .contains_session(&target.session_id)
                .is_ok_and(|live| !live)
        });
        if task_unarchived && targets_stopped {
            let _ = self.store.abandon_task_archive(
                &self.write_authority,
                &operation.task_id,
                &operation.operation_id,
            );
        }
    }

    pub(crate) fn inspect_task_archive(&mut self, params: Value) -> Result<Value, CoreError> {
        let task_id = required_string(&params, "taskId")?;
        let task = self
            .store
            .tasks()
            .iter()
            .find(|task| task.id == task_id)
            .cloned()
            .ok_or(CoreError::NotFound)?;
        if task.archived_at_epoch_ms.is_some() {
            return Err(CoreError::TaskArchived { task_id });
        }
        if let Some(operation) = self
            .store
            .task_archive_operations()
            .iter()
            .find(|operation| operation.task_id == task.id)
            .cloned()
        {
            // A failed archive of a Task that is still active never parked
            // anything durable, and nothing else ever clears it: release it so
            // this fresh preview revalidates the cohort instead of refusing
            // every later close or archive of the Task.
            if operation.state != TaskArchiveOperationState::RecoveryAttention {
                return Err(CoreError::ArchiveInProgress {
                    task_id: task.id,
                    operation_id: operation.operation_id,
                });
            }
            self.store
                .abandon_task_archive(&self.write_authority, &task.id, &operation.operation_id)
                .map_err(store_error)?;
        }
        if let Some(operation) = self
            .store
            .task_archive_operations()
            .iter()
            .find(|operation| operation.task_id == task.id)
        {
            return Err(CoreError::ArchiveInProgress {
                task_id: task.id,
                operation_id: operation.operation_id.clone(),
            });
        }

        let mut blockers = Vec::new();
        let mut blocker_session_ids = Vec::new();
        let mut targets = Vec::new();
        let mut projected_sessions = Vec::new();
        let worktree_key = task
            .worktree
            .as_ref()
            .map(|binding| comparison_key(Path::new(&binding.path)))
            .transpose()?;

        for session in self.store.sessions().iter().filter(|session| {
            session.project_id == task.project_id && session.archived_at_epoch_ms.is_none()
        }) {
            let Some(worktree_key) = worktree_key.as_ref() else {
                continue;
            };
            let session_key = match self.session_containment_key(session, worktree_key) {
                Ok(Some(key)) => key,
                Ok(None) => continue,
                Err(_) => {
                    blockers.push("cwdIdentityUnavailable".to_owned());
                    blocker_session_ids.push(session.id.clone());
                    continue;
                }
            };
            if !worktree_key.contains_or_equals(&session_key)
                || self.session_is_parked_by_task_close(&task.id, &session.id)
            {
                continue;
            }
            if self
                .store
                .task_archive_suspensions()
                .iter()
                .any(|suspension| suspension.session_id == session.id)
            {
                blockers.push("alreadySuspended".to_owned());
                blocker_session_ids.push(session.id.clone());
                continue;
            }
            // A Steward executor is Project-scoped and outlives any one Task.
            // An Ask-To helper only answers its asker, so it stops with the
            // Task it works in and is never resumed.
            let protected_role = self
                .store
                .steward_configurations()
                .iter()
                .any(|configuration| {
                    configuration.executor_session_id.as_deref() == Some(&session.id)
                });
            let ask_to_helper = is_ask_to_helper(session);
            let live = self
                .terminal
                .contains_session(&session.id)
                .map_err(terminal_error)?;
            let mut disposition = "willPreservePlaceholder";
            let mut blocker = None;
            if protected_role {
                blocker = Some("protectedAssistantRole");
            } else if self.resume_reservations.contains(&session.id)
                || self
                    .provider_history_repair_reservations
                    .contains(&session.id)
            {
                blocker = Some("lifecycleInProgress");
            } else if ask_to_helper && live {
                disposition = "willPreservePlaceholder";
            } else if live && session.kind == SessionKind::Terminal {
                blocker = Some("runningGenericTerminal");
            } else if live
                && (session
                    .resume_ref
                    .as_ref()
                    .is_none_or(|resume_ref| !resume_ref.validate())
                    || session.process.agent_id.as_ref().is_none_or(|agent_id| {
                        self.observation_transport
                            .as_ref()
                            .is_none_or(|transport| !transport.resume_supported(agent_id))
                    }))
            {
                blocker = Some("agentNotResumable");
            } else if live && session.kind == SessionKind::Agent {
                disposition = "willParkAndResume";
            } else if session.lifecycle_state == "running" {
                blocker = Some("runtimeOwnershipUncertain");
            }
            if let Some(blocker) = blocker {
                blockers.push(blocker.to_owned());
                blocker_session_ids.push(session.id.clone());
                disposition = "blocksArchive";
            }
            projected_sessions.push(json!({
                "session_id": session.id,
                "name": session.name,
                "kind": session.kind,
                "agent_id": session.process.agent_id,
                "lifecycle_state": session.lifecycle_state,
                "disposition": disposition,
                "blocker": blocker,
            }));
            targets.push(TaskArchiveTarget {
                session_id: session.id.clone(),
                runtime_epoch: session.runtime_epoch,
                prior_lifecycle_state: session.lifecycle_state.clone(),
                prior_resume_failure: session.resume_failure,
                was_live_agent: live && session.kind == SessionKind::Agent && blocker.is_none(),
            });
        }
        blockers.sort();
        blockers.dedup();
        blocker_session_ids.sort();
        blocker_session_ids.dedup();

        for relocation in self
            .store
            .session_relocation_operations()
            .iter()
            .filter(|operation| operation.target_task_id == task.id)
        {
            blockers.push("lifecycleInProgress".into());
            blocker_session_ids.push(relocation.session_id.clone());
        }

        for operation in self
            .store
            .provisioning_operations()
            .iter()
            .filter(|operation| operation.task_id == task.id)
        {
            blockers.push("provisioningInProgress".into());
            let _ = operation;
        }
        // A failed cleanup journal no longer reserves the path (launch and
        // restore ignore it too); only a running cleanup blocks archive.
        if self
            .store
            .cleanup_operations()
            .iter()
            .any(|operation| operation.task_id == task.id && operation.failure.is_none())
        {
            blockers.push("cleanupInProgress".into());
        }
        if self
            .store
            .repair_operations()
            .iter()
            .any(|operation| operation.task_id == task.id)
        {
            blockers.push("repairInProgress".into());
        }
        if self
            .store
            .stale_resolution_operations()
            .iter()
            .any(|operation| operation.task_id == task.id)
        {
            blockers.push("staleResolutionInProgress".into());
        }
        blockers.sort();
        blockers.dedup();

        let operation = TaskArchiveOperation {
            operation_id: String::new(),
            task_id: task.id.clone(),
            project_id: task.project_id.clone(),
            worktree_path: task.worktree.as_ref().map(|binding| binding.path.clone()),
            worktree_generation: task.worktree_generation,
            targets,
            state: TaskArchiveOperationState::Prepared,
        };
        let archive_ticket = self
            .preview_tickets
            .task_archive
            .issue(TaskArchivePreviewTicket {
                task_updated_at_epoch_ms: task.updated_at_epoch_ms,
                operation,
                blockers: blockers.clone(),
                blocker_session_ids: blocker_session_ids.clone(),
            })?;
        Ok(json!({
            "task_id": task.id,
            "archive_ticket": archive_ticket,
            "expires_in_ms": crate::runtime::preview_tickets::PREVIEW_TTL_MS,
            "sessions": projected_sessions,
            "blockers": blockers,
            "can_archive": blockers.is_empty(),
        }))
    }

    pub(crate) fn archive_task(&mut self, params: Value) -> Result<Value, CoreError> {
        let plan = self.prepare_task_archive(params)?;
        for session_id in plan.session_ids() {
            let result = self
                .terminal
                .contains_session(session_id)
                .map_err(terminal_error)
                .and_then(|live| {
                    if live {
                        self.terminal.terminate(session_id).map_err(terminal_error)
                    } else {
                        Ok(())
                    }
                });
            if result.is_err() {
                self.mark_task_archive_recovery_attention(&plan)?;
                return Err(CoreError::ArchiveRecoveryAttention {
                    task_id: plan.task_id.clone(),
                    operation_id: plan.operation_id.clone(),
                });
            }
        }
        self.complete_task_archive(plan)
    }

    pub fn prepare_task_archive(
        &mut self,
        params: Value,
    ) -> Result<TaskArchiveRetirementPlan, CoreError> {
        let task_id = required_string(&params, "taskId")?;
        let operation_id = required_string(&params, "operationId")?;
        let archive_ticket = required_string(&params, "archiveTicket")?;
        let mut preview = self
            .preview_tickets
            .task_archive
            .consume_once(&archive_ticket)
            .ok_or_else(|| CoreError::ArchivePreviewStale {
                task_id: task_id.clone(),
            })?;
        if preview.operation.task_id != task_id {
            return Err(CoreError::ArchivePreviewStale { task_id });
        }
        if !preview.blockers.is_empty() {
            return Err(CoreError::ArchiveRefused {
                task_id,
                blockers: preview.blockers,
                session_ids: preview.blocker_session_ids,
            });
        }
        let task = self
            .store
            .tasks()
            .iter()
            .find(|task| task.id == task_id)
            .ok_or(CoreError::NotFound)?;
        let current_sessions_match = preview.operation.targets.iter().all(|target| {
            let descriptor_matches = self.store.sessions().iter().any(|session| {
                session.id == target.session_id
                    && session.runtime_epoch == target.runtime_epoch
                    && session.lifecycle_state == target.prior_lifecycle_state
                    && session.resume_failure == target.prior_resume_failure
            });
            let live_matches = self
                .terminal
                .contains_session(&target.session_id)
                .is_ok_and(|live| live == target.was_live_agent);
            descriptor_matches
                && live_matches
                && !self.resume_reservations.contains(&target.session_id)
                && !self
                    .provider_history_repair_reservations
                    .contains(&target.session_id)
        });
        let current_cohort_matches = match preview.operation.worktree_path.as_deref() {
            None => preview.operation.targets.is_empty(),
            Some(path) => {
                let expected_key = comparison_key(Path::new(path));
                match expected_key {
                    Err(_) => false,
                    Ok(expected_key) => {
                        let mut current_ids = self
                            .store
                            .sessions()
                            .iter()
                            .filter(|session| {
                                session.project_id == preview.operation.project_id
                                    && session.archived_at_epoch_ms.is_none()
                                    && !self.session_is_parked_by_task_close(&task_id, &session.id)
                            })
                            .filter_map(|session| {
                                comparison_key(Path::new(&session.process.cwd))
                                    .ok()
                                    .filter(|cwd| expected_key.contains_or_equals(cwd))
                                    .map(|_| session.id.clone())
                            })
                            .collect::<Vec<_>>();
                        let mut preview_ids = preview
                            .operation
                            .targets
                            .iter()
                            .map(|target| target.session_id.clone())
                            .collect::<Vec<_>>();
                        current_ids.sort();
                        preview_ids.sort();
                        current_ids == preview_ids
                    }
                }
            }
        };
        let conflicting_operation = self
            .store
            .provisioning_operations()
            .iter()
            .any(|value| value.task_id == task_id)
            || self
                .store
                .cleanup_operations()
                .iter()
                .any(|value| value.task_id == task_id && value.failure.is_none())
            || self
                .store
                .repair_operations()
                .iter()
                .any(|value| value.task_id == task_id)
            || self
                .store
                .stale_resolution_operations()
                .iter()
                .any(|value| value.task_id == task_id)
            || self
                .store
                .session_relocation_operations()
                .iter()
                .any(|value| value.target_task_id == task_id);
        if task.updated_at_epoch_ms != preview.task_updated_at_epoch_ms
            || task.archived_at_epoch_ms.is_some()
            || task.worktree_generation != preview.operation.worktree_generation
            || !current_sessions_match
            || !current_cohort_matches
            || conflicting_operation
        {
            return Err(CoreError::ArchivePreviewStale { task_id });
        }
        preview.operation.operation_id = operation_id.clone();
        self.store
            .begin_task_archive(&self.write_authority, preview.operation.clone())
            .map_err(store_error)?;
        Ok(TaskArchiveRetirementPlan {
            task_id,
            operation_id,
            session_ids: preview
                .operation
                .targets
                .iter()
                .filter(|target| target.was_live_agent)
                .map(|target| target.session_id.clone())
                .collect(),
        })
    }

    pub fn mark_task_archive_recovery_attention(
        &mut self,
        plan: &TaskArchiveRetirementPlan,
    ) -> Result<(), CoreError> {
        self.store
            .mark_task_archive_recovery_attention(
                &self.write_authority,
                plan.task_id(),
                plan.operation_id(),
            )
            .map_err(store_error)?;
        Ok(())
    }

    pub fn detach_task_archive_runtimes(
        &mut self,
        plan: &TaskArchiveRetirementPlan,
    ) -> Vec<crate::CodexRuntime> {
        plan.session_ids
            .iter()
            .filter_map(|session_id| {
                self.agent_observations.remove(session_id);
                self.agent_conversation_activity.remove(session_id);
                self.resume_ready.remove(session_id);
                self.mcp_authorizer.remove(session_id);
                self.codex_runtimes.remove(session_id)
            })
            .collect()
    }

    pub fn complete_task_archive(
        &mut self,
        plan: TaskArchiveRetirementPlan,
    ) -> Result<Value, CoreError> {
        if plan.session_ids.iter().any(|session_id| {
            self.terminal
                .contains_session(session_id)
                .map_or(true, |live| live)
        }) {
            self.mark_task_archive_recovery_attention(&plan)?;
            return Err(CoreError::ArchiveRecoveryAttention {
                task_id: plan.task_id,
                operation_id: plan.operation_id,
            });
        }
        let task_id = plan.task_id;
        let operation_id = plan.operation_id;
        let targets = self
            .store
            .task_archive_operations()
            .iter()
            .find(|operation| {
                operation.task_id == task_id && operation.operation_id == operation_id
            })
            .map(|operation| operation.targets.clone())
            .ok_or(CoreError::NotFound)?;
        let archived_at_epoch_ms = termloop_platform::current_epoch_ms();
        self.store
            .commit_task_archive(
                &self.write_authority,
                &task_id,
                &operation_id,
                archived_at_epoch_ms,
            )
            .map_err(store_error)?;
        for target in &targets {
            self.agent_observations.remove(&target.session_id);
            self.agent_conversation_activity.remove(&target.session_id);
            self.resume_ready.remove(&target.session_id);
            self.codex_runtimes.remove(&target.session_id);
            self.mcp_authorizer.remove(&target.session_id);
        }
        let task = self
            .store
            .tasks()
            .iter()
            .find(|task| task.id == task_id)
            .ok_or(CoreError::NotFound)?;
        Ok(json!({
            "task": self.task_projection(task)?,
            "archived_session_count": targets.len(),
        }))
    }

    pub(crate) fn abandon_task_archive(&mut self, params: Value) -> Result<Value, CoreError> {
        let task_id = required_string(&params, "taskId")?;
        let operation_id = required_string(&params, "operationId")?;
        self.store
            .abandon_task_archive(&self.write_authority, &task_id, &operation_id)
            .map_err(store_error)?;
        Ok(json!({ "task_id": task_id, "kept_active": true }))
    }

    pub(crate) fn restore_task(&mut self, params: Value) -> Result<Value, CoreError> {
        let task_id = required_string(&params, "taskId")?;
        let task = self
            .store
            .tasks()
            .iter()
            .find(|task| task.id == task_id)
            .cloned()
            .ok_or(CoreError::NotFound)?;
        let Some(archived_at) = task.archived_at_epoch_ms else {
            return Ok(json!({
                "task": self.task_projection(&task)?,
                "resume_session_ids": Vec::<String>::new(),
                "restored_session_count": 0,
            }));
        };
        self.ensure_task_worktree_not_being_removed(&task_id)?;
        let session_ids = self
            .store
            .task_archive_suspensions()
            .iter()
            // Close parks Agents in the same table; one in the same
            // millisecond as the archive must stay parked for reopen.
            .filter(|suspension| {
                suspension.reason == TaskSuspensionReason::Archived
                    && suspension.archived_at_epoch_ms == archived_at
            })
            .filter(|suspension| {
                suspension
                    .task_id
                    .as_ref()
                    .is_none_or(|suspension_task_id| suspension_task_id == &task_id)
            })
            .filter_map(|suspension| {
                self.store
                    .sessions()
                    .iter()
                    .find(|session| {
                        session.id == suspension.session_id
                            && session.project_id == task.project_id
                            && task.worktree.as_ref().is_some_and(|worktree| {
                                comparison_key(Path::new(&worktree.path))
                                    .ok()
                                    .zip(comparison_key(Path::new(&session.process.cwd)).ok())
                                    .is_some_and(|(root, cwd)| root.contains_or_equals(&cwd))
                            })
                    })
                    .map(|session| session.id.clone())
            })
            .collect::<Vec<_>>();
        let resume_session_ids = self
            .store
            .restore_task_archive(
                &self.write_authority,
                &task_id,
                &session_ids,
                termloop_platform::current_epoch_ms(),
            )
            .map_err(store_error)?;
        let resume_session_ids = self.without_ask_to_helpers(resume_session_ids);
        let task = self
            .store
            .tasks()
            .iter()
            .find(|task| task.id == task_id)
            .ok_or(CoreError::NotFound)?;
        Ok(json!({
            "task": self.task_projection(task)?,
            "resume_session_ids": resume_session_ids,
            "restored_session_count": session_ids.len(),
        }))
    }

    /// A close that stopped after removing its checkout leaves an archived
    /// Task without a worktree, where restore finds no Agent to bring back.
    /// Settles that Task into the closed, worktree-removed state reopen
    /// handles, so the caller can recreate the checkout and resume the parked
    /// Agents inside it. Returns whether the Task was settled.
    pub fn settle_archived_task_without_worktree(
        &mut self,
        params: &Value,
    ) -> Result<bool, CoreError> {
        let task_id = required_string(params, "taskId")?;
        let task = self
            .store
            .tasks()
            .iter()
            .find(|task| task.id == task_id)
            .ok_or(CoreError::NotFound)?;
        if task.archived_at_epoch_ms.is_none() || task.worktree.is_some() {
            return Ok(false);
        }
        self.ensure_task_worktree_not_being_removed(&task_id)?;
        let generation = task.worktree_generation;
        let removal_proven = self.store.cleanup_receipts().iter().any(|receipt| {
            receipt.task_id == task_id
                && receipt.worktree_generation == generation
                && receipt.outcome == WorktreeCleanupOutcome::Removed
        }) || self
            .store
            .stale_resolution_receipts()
            .iter()
            .any(|receipt| {
                receipt.task_id == task_id
                    && receipt.worktree_generation == generation
                    && receipt.mode == WorktreeStaleResolutionMode::DiscardDirectory
            });
        let operation_pending = self
            .store
            .task_archive_operations()
            .iter()
            .any(|operation| operation.task_id == task_id)
            || self
                .store
                .cleanup_operations()
                .iter()
                .any(|operation| operation.task_id == task_id)
            || self
                .store
                .stale_resolution_operations()
                .iter()
                .any(|operation| operation.task_id == task_id);
        if !removal_proven || operation_pending {
            return Ok(false);
        }
        self.finalize_closed_worktree_removal(json!({ "taskId": task_id }))?;
        Ok(true)
    }

    /// An archive cleanup that failed after Git started removing the checkout
    /// leaves a half-deleted folder: no `.git` link, no sources, only ignored
    /// build output. Restoring the binding as-is brings the Task back into
    /// that broken folder. Returns the cleanup request that resumes the exact
    /// journaled removal with its original intent, so restore can finish it
    /// and then recreate the checkout like any other removed one.
    pub fn plan_restore_interrupted_cleanup(&self, params: &Value) -> Option<Value> {
        let task_id = params.get("taskId").and_then(Value::as_str)?;
        let task = self.store.tasks().iter().find(|task| task.id == task_id)?;
        task.archived_at_epoch_ms?;
        task.worktree.as_ref()?;
        let operation = self.store.cleanup_operations().iter().find(|operation| {
            operation.task_id == task_id
                && operation.failure.is_some()
                && operation.stage == WorktreeCleanupStage::RemovePrepared
                && operation.worktree_generation == task.worktree_generation
        })?;
        Some(json!({
            "operationId": operation.operation_id,
            "taskId": task_id,
            "expectedManagedWorktreeOperationId": operation.managed_worktree_operation_id,
            "expectedWorktreeGeneration": operation.worktree_generation,
            "cleanupMode": operation.cleanup_mode,
            "acknowledgedContentBlockers": operation.acknowledged_content_blockers,
        }))
    }

    /// Refuses while the Task's checkout is being removed, so restore never
    /// brings Agents back into a folder that is about to disappear.
    fn ensure_task_worktree_not_being_removed(&self, task_id: &str) -> Result<(), CoreError> {
        if let Some(operation) = self
            .store
            .cleanup_operations()
            .iter()
            .find(|operation| operation.task_id == task_id && operation.failure.is_none())
        {
            return Err(CoreError::CleanupInProgress {
                task_id: task_id.to_owned(),
                operation_id: operation.operation_id.clone(),
            });
        }
        if let Some(operation) = self
            .store
            .stale_resolution_operations()
            .iter()
            .find(|operation| operation.task_id == task_id && operation.failure.is_none())
        {
            return Err(CoreError::StaleDisposalInProgress {
                task_id: task_id.to_owned(),
                operation_id: operation.operation_id.clone(),
            });
        }
        Ok(())
    }

    pub(crate) fn archived_task_context(&self, params: Value) -> Result<Value, CoreError> {
        let task_id = required_string(&params, "taskId")?;
        let task = self
            .store
            .tasks()
            .iter()
            .find(|task| task.id == task_id)
            .ok_or(CoreError::NotFound)?;
        let archived_at = task
            .archived_at_epoch_ms
            .ok_or_else(|| CoreError::TaskNotArchived {
                task_id: task_id.clone(),
            })?;
        let sessions = self
            .store
            .task_archive_suspensions()
            .iter()
            // Close parks Agents in the same table; one in the same
            // millisecond as the archive must stay parked for reopen.
            .filter(|suspension| {
                suspension.reason == TaskSuspensionReason::Archived
                    && suspension.archived_at_epoch_ms == archived_at
            })
            .filter(|suspension| {
                suspension
                    .task_id
                    .as_ref()
                    .is_none_or(|suspension_task_id| suspension_task_id == &task_id)
            })
            .filter_map(|suspension| {
                self.store
                    .sessions()
                    .iter()
                    .find(|session| {
                        session.id == suspension.session_id
                            && session.project_id == task.project_id
                            && task.worktree.as_ref().is_some_and(|worktree| {
                                comparison_key(Path::new(&worktree.path))
                                    .ok()
                                    .zip(comparison_key(Path::new(&session.process.cwd)).ok())
                                    .is_some_and(|(root, cwd)| root.contains_or_equals(&cwd))
                            })
                    })
                    .map(|session| {
                        json!({
                            "session": self.project_session(session),
                            "prior_lifecycle_state": suspension.prior_lifecycle_state,
                            "will_resume": suspension.prior_lifecycle_state == "running",
                        })
                    })
            })
            .collect::<Vec<_>>();
        Ok(json!({ "task_id": task_id, "sessions": sessions }))
    }

    pub(crate) fn delete_archived_task(&mut self, params: Value) -> Result<Value, CoreError> {
        let task_id = required_string(&params, "taskId")?;
        let Some((archived_at_epoch_ms, session_ids)) =
            self.archived_task_cleanup_guard(&task_id)?
        else {
            return Err(CoreError::TaskNotArchived { task_id });
        };
        let task = self
            .store
            .tasks()
            .iter()
            .find(|task| task.id == task_id)
            .ok_or(CoreError::NotFound)?;
        if task.worktree.is_some() {
            return Err(CoreError::TaskWorktreeCleanupRequired { task_id });
        }
        self.store
            .delete_archived_task_with_sessions(
                &self.write_authority,
                &task_id,
                archived_at_epoch_ms,
                &session_ids,
            )
            .map_err(store_error)?;
        self.clear_task_worktree_projections(&task_id);
        Ok(json!({ "taskId": task_id, "deleted": true }))
    }

    /// A parked Ask-To helper lost its conversation when it stopped, so
    /// restoring or reopening its Task never brings it back.
    pub(super) fn without_ask_to_helpers(&self, session_ids: Vec<String>) -> Vec<String> {
        session_ids
            .into_iter()
            .filter(|session_id| {
                !self
                    .store
                    .sessions()
                    .iter()
                    .any(|session| session.id == *session_id && is_ask_to_helper(session))
            })
            .collect()
    }

    pub(crate) fn session_is_archive_suspended(&self, session_id: &str) -> bool {
        self.store
            .task_archive_suspensions()
            .iter()
            .any(|suspension| suspension.session_id == session_id)
    }
}

fn is_ask_to_helper(session: &termloop_domain::SessionRecord) -> bool {
    session.kind == SessionKind::Agent
        && session.process.template_ref.as_deref() == Some("builtin.agent.ask-to-helper")
}
