use super::CodexRuntime;
use crate::{CoreError, CoreRuntime, required_string, store_error, terminal_error};
use serde_json::{Value, json};
use termloop_domain::{ResumeFailureReason, ResumeProvider, SessionKind, SessionRecord};

/// Windows grants console processes a few seconds after session end; every
/// provider exit caused by it lands well inside this window.
const SHUTDOWN_EXIT_REARM_WINDOW: std::time::Duration = std::time::Duration::from_secs(5);

pub struct ReconciledSessionExits {
    pub state_revision: Option<u64>,
    pub exited_session_ids: Vec<String>,
    pub retired_runtimes: Vec<CodexRuntime>,
    pub changed_cwds: Vec<String>,
    pub errors: Vec<CoreError>,
}

impl CoreRuntime {
    pub fn terminate_session(
        &mut self,
        params: Value,
    ) -> Result<(Value, Option<CodexRuntime>), CoreError> {
        let session_id = required_string(&params, "sessionId")?;
        if self
            .provider_history_repair_reservations
            .contains(&session_id)
        {
            return Err(CoreError::ProviderHistoryRepairUnavailable {
                session_id,
                reason: crate::ProviderHistoryRepairUnavailableReason::RuntimeConflict,
            });
        }
        self.ensure_session_not_individually_archived(&session_id)?;
        if self.session_is_archive_suspended(&session_id) {
            return Err(CoreError::SessionSuspendedByTaskArchive { session_id });
        }
        let preparing_resume = self.resume_reservations.remove(&session_id);
        let has_terminal = self
            .terminal
            .contains_session(&session_id)
            .map_err(terminal_error)?;
        if has_terminal {
            self.terminal
                .terminate(&session_id)
                .map_err(terminal_error)?;
        } else if !preparing_resume {
            return Err(CoreError::NotFound);
        }
        self.agent_terminal_holds.remove(&session_id);
        self.store
            .mark_session_exited(&self.write_authority, &session_id)
            .map_err(store_error)?;
        // An explicit stop is never re-armed by a daemon shutdown that follows.
        self.recent_agent_exits.remove(&session_id);
        self.agent_observations.remove(&session_id);
        // Termination retires only the current process. The Session descriptor
        // remains resumable, so keep its Ask-To routing and continuation until
        // an explicit close permanently removes the endpoint.
        self.suspend_ask_to_session_for_resume(&session_id);
        self.agent_conversation_activity.remove(&session_id);
        self.resume_ready.remove(&session_id);
        self.resume_failure_reaps.remove(&session_id);
        self.pending_agent_resume_refs.remove(&session_id);
        let runtime = self.codex_runtimes.remove(&session_id);
        Ok((
            json!({ "sessionId": session_id, "lifecycleState": "exited" }),
            runtime,
        ))
    }
    pub fn close_session(&mut self, params: Value) -> Result<Value, CoreError> {
        let session_id = required_string(&params, "sessionId")?;
        if self
            .provider_history_repair_reservations
            .contains(&session_id)
        {
            return Err(CoreError::ProviderHistoryRepairUnavailable {
                session_id,
                reason: crate::ProviderHistoryRepairUnavailableReason::RuntimeConflict,
            });
        }
        self.ensure_session_not_individually_archived(&session_id)?;
        if self.session_is_archive_suspended(&session_id) {
            return Err(CoreError::SessionSuspendedByTaskArchive { session_id });
        }
        self.release_agent_terminal_hold(&session_id)?;
        if self.resume_reservations.contains(&session_id)
            || self
                .terminal
                .contains_session(&session_id)
                .map_err(terminal_error)?
            || self.codex_runtimes.contains_key(&session_id)
        {
            return Err(CoreError::InvalidParams("sessionId".into()));
        }
        let session_kind = self
            .store
            .sessions()
            .iter()
            .find(|session| session.id == session_id)
            .map(|session| session.kind.clone())
            .ok_or(CoreError::NotFound)?;
        if session_kind == SessionKind::Agent {
            self.store
                .move_agent_session_to_deleted(
                    &self.write_authority,
                    &session_id,
                    termloop_platform::current_epoch_ms(),
                )
                .map_err(store_error)?;
        } else {
            self.store
                .delete_session_descriptor(&self.write_authority, &session_id)
                .map_err(store_error)?;
        }
        // Eligibility above proves there is no process-owning runtime to reap.
        let retired_runtime = self.retire_closed_session_runtime(&session_id);
        debug_assert!(retired_runtime.is_none());
        Ok(json!({ "sessionId": session_id, "closed": true }))
    }

    pub fn detach_agent_runtime_for_ownership_recovery(
        &mut self,
        session_id: &str,
    ) -> Option<crate::CodexRuntime> {
        self.agent_observations.remove(session_id);
        self.suspend_ask_to_session_for_resume(session_id);
        self.codex_runtimes.remove(session_id)
    }

    /// Reserves an explicit close intent while the server proves that a
    /// retryable ownership failure has no remaining managed process. The
    /// existing resume reservation is also the exclusion gate for Retry, so a
    /// concurrent resume cannot recreate the runtime while close is reaping it.
    pub fn reserve_retryable_session_termination(
        &mut self,
        session_id: &str,
    ) -> Result<Option<crate::CodexRuntime>, CoreError> {
        self.ensure_session_not_individually_archived(session_id)?;
        if self.session_is_archive_suspended(session_id) {
            return Err(CoreError::SessionSuspendedByTaskArchive {
                session_id: session_id.to_owned(),
            });
        }
        let eligible = self.store.sessions().iter().any(|session| {
            session.id == session_id
                && session.kind == SessionKind::Agent
                && session.lifecycle_state == "resumeFailed"
                && matches!(
                    session.resume_failure,
                    Some(
                        ResumeFailureReason::RuntimeOwnershipUncertain
                            | ResumeFailureReason::RuntimeConflict
                    )
                )
        });
        if !eligible || !self.resume_reservations.insert(session_id.to_owned()) {
            return Err(CoreError::InvalidParams("sessionId".into()));
        }
        self.resume_ready.remove(session_id);
        Ok(self.detach_agent_runtime_for_ownership_recovery(session_id))
    }

    pub fn cancel_retryable_session_termination(&mut self, session_id: &str) {
        self.resume_reservations.remove(session_id);
        self.resume_ready.remove(session_id);
    }

    pub fn session_cwd(&self, session_id: &str) -> Option<String> {
        self.store
            .sessions()
            .iter()
            .find(|session| session.id == session_id)
            .map(|session| session.process.cwd.clone())
    }

    pub fn session_resume_failure(&self, session_id: &str) -> Option<ResumeFailureReason> {
        self.store
            .sessions()
            .iter()
            .find(|session| session.id == session_id)
            .and_then(|session| session.resume_failure)
    }

    pub fn agent_fork_readiness(
        &self,
        session_id: &str,
        runtime_epoch: u64,
    ) -> Result<bool, crate::AgentForkUnavailableReason> {
        let session = self
            .store
            .sessions()
            .iter()
            .find(|session| session.id == session_id)
            .ok_or(crate::AgentForkUnavailableReason::RuntimeConflict)?;
        if session.runtime_epoch != runtime_epoch || session.kind != SessionKind::Agent {
            return Err(crate::AgentForkUnavailableReason::RuntimeConflict);
        }
        match session.lifecycle_state.as_str() {
            "running" => Ok(session
                .resume_ref
                .as_ref()
                .is_some_and(|value| value.validate())),
            "exited" => Err(crate::AgentForkUnavailableReason::StartupExited),
            _ => Err(crate::AgentForkUnavailableReason::RuntimeConflict),
        }
    }

    pub fn confirm_agent_fork_conversation(
        &mut self,
        session_id: &str,
        runtime_epoch: u64,
    ) -> Result<(), CoreError> {
        let valid = self.store.sessions().iter().any(|session| {
            session.id == session_id
                && session.runtime_epoch == runtime_epoch
                && session.kind == SessionKind::Agent
                && session.lifecycle_state == "running"
                && session
                    .resume_ref
                    .as_ref()
                    .is_some_and(|value| value.validate())
        });
        if !valid {
            return Err(CoreError::AgentForkUnavailable {
                reason: crate::AgentForkUnavailableReason::ConversationUnconfirmed,
            });
        }
        self.store
            .mark_agent_conversation_resumable(&self.write_authority, session_id)
            .map_err(store_error)?;
        self.agent_conversation_activity
            .insert(session_id.to_owned());
        self.pending_agent_forks.remove(session_id);
        Ok(())
    }

    pub fn retire_failed_agent_fork(
        &mut self,
        session_id: &str,
        runtime_epoch: u64,
    ) -> Result<Option<CodexRuntime>, CoreError> {
        let session = self
            .store
            .sessions()
            .iter()
            .find(|session| session.id == session_id && session.runtime_epoch == runtime_epoch)
            .ok_or(CoreError::NotFound)?;
        if session.kind != SessionKind::Agent
            || !matches!(session.lifecycle_state.as_str(), "running" | "exited")
        {
            return Err(CoreError::AgentForkUnavailable {
                reason: crate::AgentForkUnavailableReason::RuntimeConflict,
            });
        }
        if session.lifecycle_state == "running" {
            self.store
                .mark_session_exited(&self.write_authority, session_id)
                .map_err(store_error)?;
        }
        self.agent_observations.remove(session_id);
        self.suspend_ask_to_session_for_resume(session_id);
        self.agent_conversation_activity.remove(session_id);
        self.resume_ready.remove(session_id);
        self.pending_agent_forks.remove(session_id);
        self.agent_terminal_holds.remove(session_id);
        Ok(self.codex_runtimes.remove(session_id))
    }

    pub fn retain_failed_agent_fork(
        &mut self,
        session_id: &str,
        runtime_epoch: u64,
    ) -> Result<Option<CodexRuntime>, CoreError> {
        let runtime = self.retire_failed_agent_fork(session_id, runtime_epoch)?;
        self.spawn_agent_terminal_hold(session_id)?;
        Ok(runtime)
    }

    pub fn delete_failed_agent_fork_descriptor(
        &mut self,
        session_id: &str,
        runtime_epoch: u64,
    ) -> Result<(), CoreError> {
        let session = self
            .store
            .sessions()
            .iter()
            .find(|session| session.id == session_id && session.runtime_epoch == runtime_epoch)
            .ok_or(CoreError::NotFound)?;
        if session.kind != SessionKind::Agent
            || session.lifecycle_state != "exited"
            || self
                .terminal
                .contains_session(session_id)
                .map_err(terminal_error)?
            || self.codex_runtimes.contains_key(session_id)
        {
            return Err(CoreError::AgentForkUnavailable {
                reason: crate::AgentForkUnavailableReason::RuntimeConflict,
            });
        }
        self.store
            .delete_session_descriptor(&self.write_authority, session_id)
            .map_err(store_error)?;
        let retired_runtime = self.retire_closed_session_runtime(session_id);
        debug_assert!(retired_runtime.is_none());
        Ok(())
    }

    pub(crate) fn rename_session(&mut self, params: Value) -> Result<Value, CoreError> {
        let session_id = required_string(&params, "sessionId")?;
        self.ensure_session_not_individually_archived(&session_id)?;
        let name = match params.get("name") {
            Some(Value::Null) => None,
            Some(Value::String(value)) => {
                let value = crate::display_name("name", value)?;
                let trimmed = value.trim();
                if trimmed.chars().count() > 80 {
                    return Err(CoreError::InvalidParams("name".into()));
                }
                (!trimmed.is_empty()).then(|| trimmed.to_owned())
            }
            _ => return Err(CoreError::InvalidParams("name".into())),
        };
        let session = self
            .store
            .rename_session(&self.write_authority, &session_id, name)
            .map_err(store_error)?;
        Ok(self.project_session(&session))
    }

    pub(crate) fn list_sessions(&self) -> Result<Value, CoreError> {
        Ok(Value::Array(
            self.store
                .sessions()
                .iter()
                .filter(|session| {
                    session.archived_at_epoch_ms.is_none()
                        && !self.session_is_archive_suspended(&session.id)
                        && !self.pending_agent_forks.contains(&session.id)
                })
                .map(|session| self.project_session(session))
                .collect(),
        ))
    }

    /// Applies exits whose process trees were reaped outside the Core lock.
    /// A storage failure retains the exact Session/epoch for a later pass and
    /// cannot discard successful peers' invalidations or runtime retirements.
    pub fn reconcile_exited_sessions(
        &mut self,
        reaped: Vec<termloop_terminal::ReapedTerminal>,
    ) -> ReconciledSessionExits {
        let previous_revision = self.store.revision();
        if self
            .resume_shutdown
            .load(std::sync::atomic::Ordering::Acquire)
        {
            // OS session end and daemon teardown kill provider processes too.
            // Those exits are not user intent, so they must leave the durable
            // Session running for the next daemon's automatic resume.
            return ReconciledSessionExits {
                state_revision: None,
                exited_session_ids: Vec::new(),
                retired_runtimes: Vec::new(),
                changed_cwds: Vec::new(),
                errors: Vec::new(),
            };
        }
        for event in reaped {
            if self.terminal_exit_is_current(&event) {
                self.pending_session_exits
                    .insert(event.session_id.clone(), event);
            }
        }
        let mut result = ReconciledSessionExits {
            state_revision: None,
            exited_session_ids: Vec::new(),
            retired_runtimes: Vec::new(),
            changed_cwds: Vec::new(),
            errors: Vec::new(),
        };
        let mut pending = self
            .pending_session_exits
            .values()
            .cloned()
            .collect::<Vec<_>>();
        pending.sort_by(|left, right| left.session_id.cmp(&right.session_id));
        for event in pending {
            match self.apply_terminal_exit(&event, &mut result) {
                Ok(()) => {
                    self.pending_session_exits.remove(&event.session_id);
                }
                Err(error) => result.errors.push(error),
            }
        }
        let revision = self.store.revision();
        result.state_revision = (revision != previous_revision).then_some(revision);
        result
    }

    fn terminal_exit_is_current(&self, event: &termloop_terminal::ReapedTerminal) -> bool {
        self.store.sessions().iter().any(|session| {
            if session.id != event.session_id {
                return false;
            }
            // A reserved resume has a provisional PTY epoch until readiness
            // commits it. Its predecessor must not fail the new attempt, and
            // the new attempt's own exit must not be discarded as stale.
            let epoch = if self.resume_reservations.contains(&session.id) {
                self.agent_observations
                    .get(&session.id)
                    .map_or(session.runtime_epoch, |capability| capability.runtime_epoch)
            } else {
                session.runtime_epoch
            };
            epoch == event.runtime_epoch
        })
    }

    fn apply_terminal_exit(
        &mut self,
        event: &termloop_terminal::ReapedTerminal,
        result: &mut ReconciledSessionExits,
    ) -> Result<(), CoreError> {
        let session_id = &event.session_id;
        if !self.terminal_exit_is_current(event) {
            // Deleted or replaced while the exit waited for persistence.
            return Ok(());
        }
        let already_resume_failed =
            self.store.sessions().iter().any(|session| {
                session.id == *session_id && session.lifecycle_state == "resumeFailed"
            });
        if self.resume_failure_reaps.contains(session_id) {
            // The server is deliberately reaping this uncommitted resume
            // outside the Core lock. Its exact failure finalizer still owns
            // the reservation and durable lifecycle transition.
            return Ok(());
        }
        if self.agent_terminal_holds.remove(session_id) {
            // A continuation shell should be as durable as the opened
            // terminal surface. If the shell itself exits, replace it;
            // only an explicit terminate/close removes the hold first.
            if let Err(error) = self.spawn_agent_terminal_hold(session_id) {
                self.agent_terminal_holds.insert(session_id.clone());
                return Err(error);
            }
            return Ok(());
        }
        let was_resuming = self.resume_reservations.contains(session_id);
        let was_running_agent = self.store.sessions().iter().any(|session| {
            session.id == *session_id
                && session.kind == SessionKind::Agent
                && session.lifecycle_state == "running"
        });
        if was_resuming {
            self.store
                .mark_session_resume_failed(
                    &self.write_authority,
                    session_id,
                    ResumeFailureReason::ResumeRejected,
                )
                .map_err(store_error)?;
        } else if !already_resume_failed {
            // A failed resume can reap its PTY before a queued lifecycle
            // notification is reconciled. Keep the actionable failure and
            // its reason instead of letting that late exit flatten the
            // Session to a generic `exited` state.
            self.store
                .mark_session_exited(&self.write_authority, session_id)
                .map_err(store_error)?;
            // Nobody asked this provider to stop: an OS shutdown, crash, or
            // kill ended it. The next daemon start resumes it unless the user
            // stops or closes it first.
            if was_running_agent && self.exited_agent_resumes_automatically(session_id) {
                self.store
                    .mark_agent_exit_resumes_after_restart(&self.write_authority, session_id)
                    .map_err(store_error)?;
            }
        }
        // Only consume runtime state after the durable transition commits.
        if was_running_agent && !was_resuming {
            self.recent_agent_exits
                .insert(session_id.clone(), std::time::Instant::now());
        }
        self.record_run_exit(session_id, event.exit_code);
        self.note_playbook_evaluator_exit(session_id, event.runtime_epoch, event.exit_code);
        self.note_workflow_assistant_exit(session_id, event.runtime_epoch, event.exit_code);
        self.note_environment_setup_exit(session_id, event.runtime_epoch);
        self.note_request_exit(session_id, event.runtime_epoch, event.exit_code);
        result.exited_session_ids.push(session_id.clone());
        if let Some(cwd) = self.session_cwd(session_id) {
            result.changed_cwds.push(cwd);
        }
        self.resume_reservations.remove(session_id);
        if was_resuming {
            self.resume_ready.remove(session_id);
        }
        self.agent_observations.remove(session_id);
        self.pending_agent_resume_refs.remove(session_id);
        // A provider process can exit and later resume as the same logical
        // Session. Revoke its live bearer without destroying Ask-To state;
        // explicit descriptor close remains the permanent retirement gate.
        self.suspend_ask_to_session_for_resume(session_id);
        if !was_resuming {
            self.agent_conversation_activity.remove(session_id);
        }
        if let Some(runtime) = self.codex_runtimes.remove(session_id) {
            result.retired_runtimes.push(runtime);
        }
        self.spawn_agent_terminal_hold(session_id)
    }

    pub(crate) fn spawn_agent_terminal_hold(&mut self, session_id: &str) -> Result<(), CoreError> {
        if self.agent_terminal_holds.contains(session_id) {
            return Ok(());
        }
        // Archive retirement deliberately creates a short window where the
        // durable Session is not archived yet but its Agent/PTY is exiting.
        // The exit reconciler must not mistake that transition for an ordinary
        // stopped Agent and recreate the continuation shell underneath the
        // archive finalizer.
        if self
            .store
            .session_archive_operations()
            .iter()
            .any(|operation| operation.session_id == session_id)
            || self
                .store
                .task_archive_operations()
                .iter()
                .any(|operation| {
                    operation
                        .targets
                        .iter()
                        .any(|target| target.session_id == session_id)
                })
            || self.session_is_retiring_for_task_close(session_id)
        {
            return Ok(());
        }
        // A failed persistent-assistant resume must remain a stopped provider
        // conversation, not turn into an ordinary shell under the same
        // Session id. The exact configuration binding is retained so Retry can
        // re-derive the Steward MCP role and resume that conversation.
        if self.session_is_persistent_assistant_executor(session_id) {
            return Ok(());
        }
        if self
            .terminal
            .contains_session(session_id)
            .map_err(terminal_error)?
        {
            self.agent_terminal_holds.insert(session_id.to_owned());
            return Ok(());
        }
        let session = self
            .store
            .sessions()
            .iter()
            .find(|session| session.id == session_id)
            .cloned()
            .ok_or(CoreError::NotFound)?;
        if session.kind != SessionKind::Agent
            || session.archived_at_epoch_ms.is_some()
            || self.session_is_archive_suspended(session_id)
            || !matches!(session.lifecycle_state.as_str(), "exited" | "resumeFailed")
            || matches!(
                session.resume_failure,
                Some(
                    ResumeFailureReason::RuntimeOwnershipUncertain
                        | ResumeFailureReason::RuntimeConflict
                )
            )
        {
            return Ok(());
        }
        if termloop_platform::existing_directory_comparison_input(std::path::Path::new(
            &session.process.cwd,
        ))
        .is_err()
        {
            return Ok(());
        }
        let (program, args) = termloop_platform::default_shell();
        self.terminal
            .spawn(termloop_terminal::PtySpawnSpec {
                session_id: session.id.clone(),
                runtime_epoch: session.runtime_epoch,
                program,
                args,
                cwd: session.process.cwd,
                environment: termloop_platform::LaunchEnvironment::os_baseline(),
                recent_output_replay: true,
            })
            .map_err(terminal_error)?;
        self.agent_terminal_holds.insert(session.id);
        Ok(())
    }

    /// Recreates runtime-only continuation shells after daemon restart for
    /// every visible stopped Agent the user has not explicitly closed.
    /// Individual PTY failures stay isolated so one stale descriptor cannot
    /// prevent the daemon from starting.
    pub fn restore_agent_terminal_holds(&mut self) -> usize {
        let candidates = self
            .store
            .sessions()
            .iter()
            .filter(|session| {
                session.kind == SessionKind::Agent
                    && session.archived_at_epoch_ms.is_none()
                    && matches!(session.lifecycle_state.as_str(), "exited" | "resumeFailed")
            })
            .map(|session| session.id.clone())
            .collect::<Vec<_>>();
        let mut restored = 0;
        for session_id in candidates {
            if self.spawn_agent_terminal_hold(&session_id).is_ok()
                && self.agent_terminal_holds.contains(&session_id)
            {
                restored += 1;
            }
        }
        restored
    }

    /// Re-arms automatic resume for Agents whose provider process exited just
    /// before daemon shutdown began. On Windows, OS session end signals every
    /// console concurrently, so a provider can die and be reconciled as an
    /// ordinary exit before the daemon's own shutdown signal stops the exit
    /// reconciler. Only an exit within the bounded window that left an exact,
    /// confirmed provider conversation is returned to `resuming`.
    pub fn rearm_agent_exits_interrupted_by_shutdown(&mut self) -> usize {
        let now = std::time::Instant::now();
        let recent = std::mem::take(&mut self.recent_agent_exits)
            .into_iter()
            .filter(|(_, exited_at)| {
                now.saturating_duration_since(*exited_at) <= SHUTDOWN_EXIT_REARM_WINDOW
            })
            .map(|(session_id, _)| session_id)
            .collect::<Vec<_>>();
        let mut rearmed = 0;
        for session_id in recent {
            if self.exited_agent_resumes_automatically(&session_id)
                && self
                    .store
                    .mark_session_resuming(&self.write_authority, &session_id)
                    .is_ok()
            {
                rearmed += 1;
            }
        }
        rearmed
    }

    /// Whether an exited Agent the user did not stop may return to automatic
    /// resume: an exact confirmed provider conversation that no archive, Task
    /// close, Playbook evaluation, or persistent assistant owns.
    fn exited_agent_resumes_automatically(&self, session_id: &str) -> bool {
        self.store.sessions().iter().any(|session| {
            session.id == session_id
                && session.lifecycle_state == "exited"
                && session.archived_at_epoch_ms.is_none()
                && session.process.template_ref.as_deref()
                    != Some(crate::runtime::playbook_evaluation::EVALUATOR_TEMPLATE)
                && manual_agent_resume_available(session)
        }) && self.store.agent_conversation_readiness(session_id)
            == Some(termloop_domain::AgentConversationReadiness::Resumable)
            && !self.session_is_archive_suspended(session_id)
            && !self
                .store
                .session_archive_operations()
                .iter()
                .any(|operation| operation.session_id == session_id)
            && !self
                .store
                .task_archive_operations()
                .iter()
                .any(|operation| {
                    operation
                        .targets
                        .iter()
                        .any(|target| target.session_id == session_id)
                })
            && !self.session_is_retiring_for_task_close(session_id)
            && !self.session_is_persistent_assistant_executor(session_id)
    }

    pub(crate) fn release_agent_terminal_hold_for_resume(
        &mut self,
        session_id: &str,
    ) -> Result<(), CoreError> {
        self.release_agent_terminal_hold(session_id)
    }

    /// The hold set is a runtime-only hint and can briefly outlive its PTY when
    /// an exited-shell reap races a replacement or shutdown. Explicit close or
    /// resume intent treats an already-absent PTY as a completed release and
    /// heals the stale hint; every other terminal failure remains fail-closed.
    pub(crate) fn release_agent_terminal_hold(
        &mut self,
        session_id: &str,
    ) -> Result<(), CoreError> {
        if !self.agent_terminal_holds.contains(session_id) {
            return Ok(());
        }
        match self.terminal.terminate(session_id) {
            Ok(()) | Err(termloop_terminal::TerminalError::SessionNotFound) => {}
            Err(error) => return Err(terminal_error(error)),
        }
        self.agent_terminal_holds.remove(session_id);
        Ok(())
    }
}

impl CoreRuntime {
    pub(crate) fn project_session(&self, session: &SessionRecord) -> Value {
        // Fork is an Agent action, not a precomputed provider-capability gate.
        // The command attempts the provider operation and reports any concrete
        // runtime failure instead of disabling the user's intent in advance.
        let forkable = session.kind == SessionKind::Agent;
        let ask_to_source_session_id =
            session
                .ask_to_source_session_id
                .as_deref()
                .filter(|source_id| {
                    let source_id = *source_id;
                    source_id != session.id
                        && session.kind == SessionKind::Agent
                        && session.process.template_ref.as_deref()
                            == Some("builtin.agent.ask-to-helper")
                        && self.store.sessions().iter().any(|source| {
                            source.id == source_id
                                && source.project_id == session.project_id
                                && source.kind == SessionKind::Agent
                        })
                });
        let fork_source_session_id =
            session
                .fork_source_session_id
                .as_deref()
                .filter(|source_id| {
                    *source_id != session.id
                        && session.kind == SessionKind::Agent
                        && self.store.sessions().iter().any(|source| {
                            source.id == *source_id
                                && source.project_id == session.project_id
                                && source.kind == SessionKind::Agent
                        })
                });
        let mut projection = session_projection(
            session,
            forkable,
            ask_to_source_session_id,
            fork_source_session_id,
        );
        projection["jira_task_proposal"] = self.jira_task_proposal_projection(&session.id);
        // Durable relocation state keeps the source cwd until the replacement
        // process is proven ready, so a failed move can roll back without
        // reconstructing ownership. During that bounded attempt, project the
        // active operation's target cwd so clients place the resuming Agent in
        // its destination. Removing the operation on failure automatically
        // projects the unchanged source cwd again.
        if session.lifecycle_state == "resuming"
            && let Some(relocation) = self
                .store
                .session_relocation_operations()
                .iter()
                .find(|operation| operation.session_id == session.id)
        {
            projection["process"]["cwd"] = json!(relocation.target_cwd);
        }
        // A resume PTY is created with a fresh runtime generation before the
        // durable Session can commit that epoch. Project the reservation's
        // exact provisional epoch while it is resuming so clients can attach
        // to the real provider terminal and answer any startup prompt instead
        // of waiting behind an invisible TUI.
        if session.lifecycle_state == "resuming"
            && self.resume_reservations.contains(&session.id)
            && let Some(capability) = self.agent_observations.get(&session.id)
        {
            projection["runtime_epoch"] = json!(capability.runtime_epoch);
        }
        projection
    }
}

pub(super) fn session_projection(
    session: &SessionRecord,
    forkable: bool,
    ask_to_source_session_id: Option<&str>,
    fork_source_session_id: Option<&str>,
) -> Value {
    // `retryable` is the public user-action capability, not merely a report that
    // an automatic resume failed. A normal process exit preserves the exact
    // provider conversation reference, so explicit user intent can reopen it
    // through the same inspected resume path.
    let retryable = manual_agent_resume_available(session);
    let closable = matches!(
        session.lifecycle_state.as_str(),
        "exited" | "stale" | "resumeFailed"
    ) && !matches!(
        session.resume_failure,
        Some(ResumeFailureReason::RuntimeOwnershipUncertain | ResumeFailureReason::RuntimeConflict)
    );
    json!({
        "id": session.id,
        "project_id": session.project_id,
        "name": session.name,
        "kind": session.kind,
        "process": {
            "program": session.process.program,
            "args": if session.kind == SessionKind::Agent {
                Vec::<String>::new()
            } else {
                session.process.args.clone()
            },
            "cwd": session.process.cwd,
            "agent_id": session.process.agent_id,
            "template_ref": session.process.template_ref,
            "template_version": session.process.template_version,
        },
        "lifecycle_state": session.lifecycle_state,
        "runtime_epoch": session.runtime_epoch,
        "archived_at_epoch_ms": session.archived_at_epoch_ms,
        "resume_failure_reason": session.resume_failure,
        "retryable": retryable,
        "closable": closable,
        "forkable": forkable,
        "ask_to_source_session_id": ask_to_source_session_id,
        "fork_source_session_id": fork_source_session_id,
        "agent_account_id": (session.kind == SessionKind::Agent
            && matches!(session.process.agent_id.as_deref(), Some("claude" | "codex")))
        .then(|| {
            session
                .launch_selection
                .account_id
                .as_deref()
                .unwrap_or(termloop_domain::SYSTEM_AGENT_ACCOUNT_ID)
        }),
        "improver_target": session.improver_target.as_ref().map(|target| json!({
            "targetKind": match target.target_kind {
                termloop_domain::ImproverSessionTargetKind::StewardInstructions => "stewardInstructions",
                termloop_domain::ImproverSessionTargetKind::RoutineInstructions => "routineInstructions",
                termloop_domain::ImproverSessionTargetKind::RoutineBuilder => "routineBuilder",
                termloop_domain::ImproverSessionTargetKind::Playbook => "playbook",
                termloop_domain::ImproverSessionTargetKind::RunConfiguration => "runConfiguration",
                termloop_domain::ImproverSessionTargetKind::NewRunConfiguration => "newRunConfiguration",
                termloop_domain::ImproverSessionTargetKind::SettingsSkill => "settingsSkill",
                termloop_domain::ImproverSessionTargetKind::SettingsPrompt => "settingsPrompt",
                termloop_domain::ImproverSessionTargetKind::SettingsMcpTool => "settingsMcpTool",
                termloop_domain::ImproverSessionTargetKind::AgentCreator => "agentCreator",
                termloop_domain::ImproverSessionTargetKind::WorkflowDraft => "workflowDraft",
            },
            "targetId": target.target_id,
        })),
        "run_configuration_id": session.run_configuration_id,
        "hidden_in_archive": session.hidden_in_archive,
        "jira_task_proposal": null,
    })
}

pub(super) fn manual_agent_resume_available(session: &SessionRecord) -> bool {
    if session.kind != SessionKind::Agent
        || !matches!(session.lifecycle_state.as_str(), "exited" | "resumeFailed")
        || session.resume_failure == Some(ResumeFailureReason::ProviderHistoryDamaged)
    {
        return false;
    }
    let Some(resume_ref) = session.resume_ref.as_ref().filter(|value| value.validate()) else {
        return false;
    };
    matches!(
        (resume_ref.provider, session.process.agent_id.as_deref()),
        (ResumeProvider::Claude, Some("claude"))
            | (ResumeProvider::Codex, Some("codex"))
            | (ResumeProvider::Gemini, Some("gemini"))
            | (ResumeProvider::Opencode, Some("opencode"))
    )
}

pub(super) fn resume_failure_retryable(failure: ResumeFailureReason) -> bool {
    failure.is_retryable()
}
