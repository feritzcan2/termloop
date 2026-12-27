//! Persistent lightweight Project Steward Session composition.
//!
//! These assistants use the ordinary provider executable and PTY path. Core
//! binds the exact current configuration to one Session and is the only caller
//! allowed to deliver a provenance-bearing automated wake.

use std::path::Path;

use serde_json::{Value, json, to_value};
use termloop_agent_runtime::PreparedAgentTerminal;
use termloop_domain::{
    ProcessDescriptor, ResumeProvider, ResumeRef, SessionKind, SessionRecord, StewardAgentId,
};

use crate::{CoreError, CoreRuntime, store_error};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PersistentAssistantIdentity {
    Steward { project_id: String, generation: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PersistentAssistantFreshStart {
    Steward { project_id: String },
}

#[derive(Debug, Clone)]
pub struct PersistentAssistantTarget {
    pub identity: PersistentAssistantIdentity,
    pub agent_id: String,
    pub model: String,
    pub permission: String,
    pub reasoning: String,
    pub cwd: String,
    pub system_prompt: Option<String>,
    pub auto_compaction: termloop_domain::AutoCompactionSettings,
}

pub struct PersistentAssistantLaunchPlan {
    target: PersistentAssistantTarget,
    account: Option<termloop_agents::AgentAccountContext>,
    session_id: String,
    resume_ref: Option<ResumeRef>,
    observation_token: Option<String>,
    mcp_token: String,
    mcp_role: crate::session_launch::AgentMcpRole,
    mcp_authorizer: crate::McpAuthorizer,
    runtime_epoch: u64,
    observation_transport: crate::AgentObservationTransport,
    runtime_signal_sender: Option<std::sync::mpsc::Sender<crate::AgentRuntimeSignal>>,
    provider_runtime: crate::runtime::provider_runtime::PreparedProviderRuntime,
    launch: termloop_invocation::LaunchPayload,
}

impl std::fmt::Debug for PersistentAssistantLaunchPlan {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PersistentAssistantLaunchPlan")
            .field("identity", &self.target.identity)
            .field("agent_id", &self.target.agent_id)
            .field("session_id", &self.session_id)
            .finish_non_exhaustive()
    }
}

impl PersistentAssistantLaunchPlan {
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn prepare_runtime(&mut self) -> Result<(), CoreError> {
        use crate::runtime::provider_runtime::{
            ProviderRuntimeMode, ProviderRuntimePreparation, ProviderRuntimePreparationError,
        };
        self.provider_runtime
            .prepare(ProviderRuntimePreparation {
                fork_source_session_id: None,
                agent_id: &self.target.agent_id,
                session_id: &self.session_id,
                runtime_epoch: self.runtime_epoch,
                cwd: &self.target.cwd,
                managed_worktree: false,
                account: self.account.as_ref(),
                transport: Some(&self.observation_transport),
                mode: ProviderRuntimeMode::OptionalObservation,
                authorizer: &self.mcp_authorizer,
                mcp: Some((&self.mcp_token, &self.mcp_role)),
                signals: &mut self.runtime_signal_sender,
                launch: Some(&mut self.launch),
                history: None,
            })
            .map_err(|error| match error {
                ProviderRuntimePreparationError::AccountUnavailable => {
                    CoreError::InvalidParams("Selected account directory is unavailable".into())
                }
                ProviderRuntimePreparationError::Runtime(error) => {
                    CoreError::Terminal(error.to_string())
                }
                ProviderRuntimePreparationError::EndpointBindingFailed => {
                    CoreError::AgentCapabilityUnproven
                }
            })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StewardWakeKind {
    UserMessage,
    PipelineMoved,
    PipelineMovedAndRoutineFinding,
    RoutineFinding,
    ConfigurationChanged,
    StartupRefresh,
}

#[derive(Debug, Clone)]
pub(crate) enum PendingAssistantWakeDelivery {
    Steward {
        project_id: String,
        generation: u64,
        wake_id: u64,
        session_id: String,
        runtime_epoch: u64,
        submission: termloop_invocation::GeneratedTerminalSubmission,
        confirmation_queued: bool,
    },
    StewardAssignment {
        project_id: String,
        generation: u64,
        check_id: String,
        session_id: String,
        runtime_epoch: u64,
        submission: termloop_invocation::GeneratedTerminalSubmission,
    },
}

impl PendingAssistantWakeDelivery {
    pub(crate) fn session_id(&self) -> &str {
        match self {
            Self::Steward { session_id, .. } | Self::StewardAssignment { session_id, .. } => {
                session_id
            }
        }
    }

    pub(crate) fn runtime_epoch(&self) -> u64 {
        match self {
            Self::Steward { runtime_epoch, .. } | Self::StewardAssignment { runtime_epoch, .. } => {
                *runtime_epoch
            }
        }
    }

    pub(crate) fn submission(&self) -> &termloop_invocation::GeneratedTerminalSubmission {
        match self {
            Self::Steward { submission, .. } | Self::StewardAssignment { submission, .. } => {
                submission
            }
        }
    }

    fn is_same_steward_wake(
        &self,
        project_id: &str,
        generation: u64,
        wake_id: u64,
        session_id: &str,
        runtime_epoch: u64,
    ) -> bool {
        matches!(
            self,
            Self::Steward {
                project_id: pending_project_id,
                generation: pending_generation,
                wake_id: pending_wake_id,
                session_id: pending_session_id,
                runtime_epoch: pending_runtime_epoch,
                ..
            } if pending_project_id == project_id
                && *pending_generation == generation
                && *pending_wake_id == wake_id
                && pending_session_id == session_id
                && *pending_runtime_epoch == runtime_epoch
        )
    }

    fn is_same_steward_assignment(
        &self,
        project_id: &str,
        generation: u64,
        check_id: &str,
        session_id: &str,
        runtime_epoch: u64,
    ) -> bool {
        matches!(
            self,
            Self::StewardAssignment {
                project_id: pending_project_id,
                generation: pending_generation,
                check_id: pending_check_id,
                session_id: pending_session_id,
                runtime_epoch: pending_runtime_epoch,
                ..
            } if pending_project_id == project_id
                && *pending_generation == generation
                && pending_check_id == check_id
                && pending_session_id == session_id
                && *pending_runtime_epoch == runtime_epoch
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmedStewardWake {
    pub project_id: String,
    pub generation: u64,
    pub wake_id: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StewardWakeAdmission {
    Admitted,
    Coalesced,
}

pub fn compose_steward_wake(
    kind: StewardWakeKind,
) -> Result<termloop_invocation::AssistantWakeMessage, CoreError> {
    let reason = match kind {
        StewardWakeKind::UserMessage => {
            termloop_invocation::AssistantWakeReason::StewardUserMessage
        }
        StewardWakeKind::PipelineMoved => {
            termloop_invocation::AssistantWakeReason::StewardPipelineMoved
        }
        StewardWakeKind::PipelineMovedAndRoutineFinding => {
            termloop_invocation::AssistantWakeReason::StewardPipelineMovedAndRoutineFinding
        }
        StewardWakeKind::RoutineFinding => {
            termloop_invocation::AssistantWakeReason::StewardRoutineFinding
        }
        StewardWakeKind::ConfigurationChanged => {
            termloop_invocation::AssistantWakeReason::StewardConfigurationChanged
        }
        StewardWakeKind::StartupRefresh => {
            termloop_invocation::AssistantWakeReason::StewardStartupRefresh
        }
    };
    termloop_invocation::assistant_wake_message(
        termloop_invocation::ExecutorRole::Steward,
        reason,
        None,
        None,
    )
    .map_err(|error| CoreError::Terminal(error.to_string()))
}

pub fn compose_steward_assignment_wake(
    check_id: &str,
    assignment: &serde_json::Value,
) -> Result<termloop_invocation::AssistantWakeMessage, CoreError> {
    let assignment = serde_json::to_string(assignment)
        .map_err(|error| CoreError::Terminal(error.to_string()))?;
    termloop_invocation::assistant_wake_message(
        termloop_invocation::ExecutorRole::Steward,
        termloop_invocation::AssistantWakeReason::ScheduledCheck,
        Some(check_id),
        Some(&assignment),
    )
    .map_err(|error| CoreError::Terminal(error.to_string()))
}

pub struct AdmittedPersistentAssistantLaunch {
    session_id: String,
    terminal: termloop_terminal::TerminalService,
    spawn: PreparedAgentTerminal,
    result: Value,
    mcp_authorizer: crate::McpAuthorizer,
}

impl AdmittedPersistentAssistantLaunch {
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn execute(self) -> Result<Value, CoreError> {
        if let Err(error) = self.spawn.spawn(&self.terminal) {
            self.mcp_authorizer.remove(&self.session_id);
            return Err(crate::terminal_error(error));
        }
        Ok(self.result)
    }
}

impl CoreRuntime {
    /// True only while invocation-owned initial input is waiting for the
    /// synchronous provider SessionStart hook response to leave the daemon.
    /// This applies uniformly to ordinary Agents, Improvers, helpers, Stewards,
    /// and Stewards; feature identity never selects terminal sequencing policy.
    pub fn pending_generated_input_after_hook_response(&self, session_id: &str) -> bool {
        self.agent_observations
            .get(session_id)
            .is_some_and(|capability| {
                capability.defer_generated_input_until_hook_response
                    && capability.pending_generated_input.is_some()
            })
    }

    /// Releases one exact initial submission after its synchronous provider
    /// hook response has been written. Later generated submissions never enter
    /// this path and continue through the ordinary idle coordinator.
    pub fn deliver_pending_generated_input_after_hook_response(
        &mut self,
        session_id: &str,
    ) -> Result<bool, CoreError> {
        if !self.pending_generated_input_after_hook_response(session_id) {
            return Ok(false);
        }
        self.agent_observations
            .get_mut(session_id)
            .expect("validated deferred generated input remains present")
            .defer_generated_input_until_hook_response = false;
        self.deliver_pending_agent_generated_input(session_id)?;
        Ok(true)
    }

    pub fn prepare_persistent_assistant_launch(
        &self,
        target: PersistentAssistantTarget,
        session_id: String,
    ) -> Result<PersistentAssistantLaunchPlan, CoreError> {
        if uuid::Uuid::parse_str(&session_id).is_err() || !Path::new(&target.cwd).is_absolute() {
            return Err(CoreError::InvalidParams("assistantLaunch".into()));
        }
        let transport = self
            .observation_transport
            .as_ref()
            .ok_or(CoreError::AgentUnsupported)?;
        if !transport.mcp_http_supported(&target.agent_id) {
            return Err(CoreError::AgentUnsupported);
        }
        let role = termloop_invocation::ExecutorRole::Steward;
        let mcp_role = match &target.identity {
            PersistentAssistantIdentity::Steward { project_id, .. } => {
                crate::session_launch::AgentMcpRole::Steward {
                    project_id: project_id.clone(),
                }
            }
        };
        let mcp_token = termloop_platform::generate_capability_token();
        let observation_token = transport
            .launch_scoped_observation_supported(&target.agent_id)
            .then(termloop_platform::generate_capability_token);
        let resume_ref = match target.agent_id.as_str() {
            "claude" => ResumeRef::for_provider(
                ResumeProvider::Claude,
                termloop_platform::generate_uuid_v4(),
            ),
            "codex" => None,
            _ => return Err(CoreError::AgentUnsupported),
        };
        let conversation = match resume_ref.as_ref() {
            Some(resume_ref) => termloop_invocation::AgentConversationLaunch::Fresh {
                resume_ref: Some(resume_ref),
            },
            None => termloop_invocation::AgentConversationLaunch::Fresh { resume_ref: None },
        };
        let codex_observation = (target.agent_id == "codex"
            && transport.daemon_owned_bridge_supported("codex"))
        .then_some(termloop_invocation::CODEX_APP_SERVER_RUNTIME_PLACEHOLDER);
        let observation = transport.invocation_observation(
            &target.agent_id,
            &session_id,
            observation_token.as_deref(),
            codex_observation,
        );
        let account = self.resolve_agent_account(&target.agent_id, None)?;
        let conversation = conversation.in_account(account.as_ref());
        let launch = termloop_invocation::persistent_assistant_agent(
            termloop_invocation::PersistentAssistantLaunch {
                agent_id: &target.agent_id,
                model: &target.model,
                permission: &target.permission,
                reasoning: &target.reasoning,
                role,
                system_prompt: target.system_prompt.as_deref(),
                auto_compaction: target.auto_compaction,
                cwd: &target.cwd,
                conversation,
                observation,
                mcp: termloop_invocation::AgentMcpLaunch {
                    endpoint: &transport.mcp_endpoint,
                    token: &mcp_token,
                    claude_config_path: &transport.claude_mcp_config_path,
                    profile: termloop_invocation::AgentMcpProfile::Steward,
                },
            },
        )
        .map_err(|error| CoreError::Terminal(error.to_string()))?;
        Ok(PersistentAssistantLaunchPlan {
            account,
            target,
            session_id,
            resume_ref,
            observation_token,
            mcp_token,
            mcp_role,
            mcp_authorizer: self.mcp_authorizer.clone(),
            runtime_epoch: self.runtime_epoch,
            observation_transport: transport.clone(),
            runtime_signal_sender: Some(self.agent_runtime_sender.clone()),
            provider_runtime: Default::default(),
            launch,
        })
    }

    pub fn request_persistent_steward_launch(
        &self,
        project_id: &str,
    ) -> Option<PersistentAssistantTarget> {
        let configuration = self
            .store
            .steward_configurations()
            .iter()
            .find(|configuration| configuration.project_id == project_id)?;
        if !configuration.enabled || configuration.executor_session_id.is_some() {
            return None;
        }
        let project = self
            .store
            .projects()
            .iter()
            .find(|project| project.id == project_id)?;
        Some(PersistentAssistantTarget {
            identity: PersistentAssistantIdentity::Steward {
                project_id: project_id.to_owned(),
                generation: configuration.generation,
            },
            agent_id: agent_name(configuration.agent_id).into(),
            model: configuration.model.clone(),
            permission: configuration.permission.clone(),
            reasoning: configuration.reasoning.clone(),
            cwd: project.folder_path.clone(),
            system_prompt: Some(configuration.system_prompt.clone()),
            auto_compaction: configuration.auto_compaction,
        })
    }

    /// Retires a failed persistent-assistant conversation so its current
    /// configuration can launch a fresh provider conversation. This is allowed
    /// only after resume cleanup proved that no provider or PTY ownership is
    /// left; ambiguous ownership must remain visible for explicit recovery.
    pub fn retire_failed_persistent_assistant_for_fresh_start(
        &mut self,
        session_id: &str,
    ) -> Result<Option<PersistentAssistantFreshStart>, CoreError> {
        let session = self
            .store
            .sessions()
            .iter()
            .find(|session| session.id == session_id)
            .cloned()
            .ok_or(CoreError::NotFound)?;
        if session.lifecycle_state != "resumeFailed"
            || matches!(
                session.resume_failure,
                Some(
                    termloop_domain::ResumeFailureReason::RuntimeOwnershipUncertain
                        | termloop_domain::ResumeFailureReason::RuntimeConflict
                )
            )
            || self.resume_reservations.contains(session_id)
            || self
                .terminal
                .contains_session(session_id)
                .map_err(crate::terminal_error)?
            || self.codex_runtimes.contains_key(session_id)
        {
            return Ok(None);
        }

        let steward = self
            .store
            .steward_configurations()
            .iter()
            .find(|configuration| {
                configuration.enabled
                    && configuration.executor_session_id.as_deref() == Some(session_id)
                    && configuration.project_id == session.project_id
            })
            .map(|configuration| PersistentAssistantFreshStart::Steward {
                project_id: configuration.project_id.clone(),
            });
        let Some(target) = steward else {
            return Ok(None);
        };

        self.release_agent_terminal_hold(session_id)?;
        self.store
            .delete_session_descriptor(&self.write_authority, session_id)
            .map_err(crate::store_error)?;
        let retired_runtime = self.retire_closed_session_runtime(session_id);
        debug_assert!(retired_runtime.is_none());
        Ok(Some(target))
    }

    pub fn admit_persistent_assistant_launch(
        &mut self,
        plan: &mut PersistentAssistantLaunchPlan,
        updated_at_epoch_ms: u64,
    ) -> Result<AdmittedPersistentAssistantLaunch, CoreError> {
        let target = &plan.target;
        let session_id = plan.session_id.clone();
        let account = plan.account.as_ref();
        let resume_ref = plan.resume_ref.clone();
        let observation_token = plan.observation_token.clone();
        let launch = &plan.launch;
        let initial_input_submission = launch.initial_input_submission();
        let generated_input_observable =
            observation_token.is_some() || plan.provider_runtime.codex().is_some();
        if initial_input_submission.is_some() && !generated_input_observable {
            plan.provider_runtime.revoke_provisional();
            return Err(CoreError::AgentCapabilityUnproven);
        }
        let pending_generated_input = initial_input_submission;
        let template = launch.provenance().clone();
        let session_name = "Project Steward".to_owned();
        let mut selection = termloop_domain::AgentLaunchSelection::new(
            &target.model,
            &target.permission,
            &target.reasoning,
        );
        selection.account_id = account.map(|account| account.account_id.clone());
        let session = SessionRecord {
            launch_selection: selection,
            id: session_id.clone(),
            project_id: project_id(&target.identity).to_owned(),
            name: Some(session_name),
            kind: SessionKind::Agent,
            process: ProcessDescriptor {
                program: target.agent_id.clone(),
                args: vec![],
                cwd: target.cwd.clone(),
                agent_id: Some(target.agent_id.clone()),
                template_ref: Some(template.template_ref),
                template_version: Some(template.template_version),
            },
            lifecycle_state: "running".into(),
            runtime_epoch: self.runtime_epoch,
            archived_at_epoch_ms: None,
            ask_to_source_session_id: None,
            fork_source_session_id: None,
            run_configuration_id: None,
            improver_target: None,
            ask_to_continuation: None,
            resume_ref: resume_ref.clone(),
            resume_launch_guard: None,
            resume_failure: None,
            naming: Default::default(),
            hidden_in_archive: false,
        };
        let configuration = match match &target.identity {
            PersistentAssistantIdentity::Steward {
                project_id,
                generation,
            } => self
                .store
                .attach_steward_executor_session(
                    &self.write_authority,
                    session,
                    project_id,
                    *generation,
                    updated_at_epoch_ms,
                )
                .map(to_value),
        } {
            Ok(Ok(configuration)) => configuration,
            Ok(Err(error)) => {
                plan.provider_runtime.revoke_provisional();
                return Err(CoreError::Store(error.to_string()));
            }
            Err(error) => {
                plan.provider_runtime.revoke_provisional();
                return Err(store_error(error));
            }
        };
        let spawn = PreparedAgentTerminal::new(
            session_id.clone(),
            self.runtime_epoch,
            target.cwd.clone(),
            launch.clone(),
        );
        if generated_input_observable {
            self.agent_observations.insert(
                session_id.clone(),
                crate::AgentObservationCapability {
                    token: observation_token,
                    runtime_epoch: self.runtime_epoch,
                    observation: None,
                    last_signal: None,
                    pending_generated_input,
                    defer_generated_input_until_hook_response: false,
                    last_notification_type: None,
                    pending_wakes: Default::default(),
                    subagents: Default::default(),
                },
            );
        }
        self.mcp_authorizer.register(
            session_id.clone(),
            self.runtime_epoch,
            plan.mcp_role.clone(),
            plan.mcp_token.clone(),
        );
        if let Some(runtime) = plan.provider_runtime.take_committed() {
            self.codex_runtimes.insert(session_id.clone(), runtime);
        }
        Ok(AdmittedPersistentAssistantLaunch {
            session_id,
            terminal: self.terminal.clone(),
            spawn,
            result: json!({
                "configuration": configuration,
                "stateRevision": self.store.revision(),
            }),
            mcp_authorizer: self.mcp_authorizer.clone(),
        })
    }

    pub fn deliver_steward_wake(
        &mut self,
        project_id: &str,
        generation: u64,
        wake_id: u64,
        message: &termloop_invocation::AssistantWakeMessage,
    ) -> Result<StewardWakeAdmission, CoreError> {
        let configuration = self
            .store
            .steward_configurations()
            .iter()
            .find(|configuration| configuration.project_id == project_id)
            .ok_or(CoreError::NotFound)?;
        if !configuration.enabled || configuration.generation != generation {
            return Err(CoreError::RevisionConflict);
        }
        let session_id = configuration
            .executor_session_id
            .clone()
            .ok_or(CoreError::NotFound)?;
        let runtime_epoch = self
            .store
            .sessions()
            .iter()
            .find(|session| session.id == session_id)
            .map(|session| session.runtime_epoch)
            .ok_or(CoreError::NotFound)?;
        self.retire_stalled_assistant_wake(&session_id, runtime_epoch)?;
        self.prune_stale_pending_assistant_wake_deliveries();
        if let Some(pending) = self.pending_assistant_wake_deliveries.get(&session_id) {
            return pending
                .is_same_steward_wake(project_id, generation, wake_id, &session_id, runtime_epoch)
                .then_some(StewardWakeAdmission::Coalesced)
                .ok_or(CoreError::ConversationBusy);
        }
        let submission = message.terminal_submission();
        self.deliver_assistant_wake(&session_id, submission.clone())?;
        self.prune_stale_pending_assistant_wake_deliveries();
        self.pending_assistant_wake_deliveries.insert(
            session_id.clone(),
            PendingAssistantWakeDelivery::Steward {
                project_id: project_id.to_owned(),
                generation,
                wake_id,
                session_id: session_id.clone(),
                runtime_epoch,
                submission,
                confirmation_queued: false,
            },
        );
        Ok(StewardWakeAdmission::Admitted)
    }

    pub fn deliver_steward_assignment_wake(
        &mut self,
        wake: &super::tracker_runtime::DueStewardWake,
        check_id: &str,
        message: &termloop_invocation::AssistantWakeMessage,
    ) -> Result<String, CoreError> {
        if !self.steward_assignment_is_current(wake) {
            return Err(CoreError::TrackerReportStale);
        }
        let steward = self
            .store
            .steward_configurations()
            .iter()
            .find(|steward| steward.project_id == wake.project_id)
            .ok_or(CoreError::NotFound)?;
        if steward.generation != wake.steward_generation
            || steward.executor_session_id.as_deref() != Some(wake.steward_session_id.as_str())
        {
            return Err(CoreError::TrackerReportStale);
        }
        let session_id = steward
            .executor_session_id
            .clone()
            .ok_or(CoreError::NotFound)?;
        let runtime_epoch = self
            .store
            .sessions()
            .iter()
            .find(|session| session.id == session_id)
            .map(|session| session.runtime_epoch)
            .ok_or(CoreError::NotFound)?;
        self.retire_stalled_assistant_wake(&session_id, runtime_epoch)?;
        self.prune_stale_pending_assistant_wake_deliveries();
        if let Some(pending) = self.pending_assistant_wake_deliveries.get(&session_id) {
            return pending
                .is_same_steward_assignment(
                    &wake.project_id,
                    wake.steward_generation,
                    check_id,
                    &session_id,
                    runtime_epoch,
                )
                .then_some(session_id)
                .ok_or(CoreError::ConversationBusy);
        }
        let submission = message.terminal_submission();
        self.deliver_assistant_wake(&session_id, submission.clone())?;
        self.prune_stale_pending_assistant_wake_deliveries();
        self.pending_assistant_wake_deliveries.insert(
            session_id.clone(),
            PendingAssistantWakeDelivery::StewardAssignment {
                project_id: wake.project_id.clone(),
                generation: wake.steward_generation,
                check_id: check_id.to_owned(),
                session_id: session_id.clone(),
                runtime_epoch,
                submission,
            },
        );
        self.acknowledge_steward_assignment_delivery(wake);
        Ok(session_id)
    }

    /// A wake the provider never confirmed must not refuse every later wake
    /// until the user intervenes. Once its grace period has passed, drop it
    /// so this wake, or the same one retried, is pasted again.
    fn retire_stalled_assistant_wake(
        &mut self,
        session_id: &str,
        runtime_epoch: u64,
    ) -> Result<(), CoreError> {
        let Some(retired) = self
            .generated_input_deliveries
            .retire_stalled_persistent_wake(session_id, runtime_epoch)
        else {
            return Ok(());
        };
        self.pending_assistant_wake_deliveries.remove(session_id);
        if let Some(capability) = self.agent_observations.get_mut(session_id)
            && capability.runtime_epoch == runtime_epoch
            && capability
                .pending_generated_input
                .as_ref()
                .is_some_and(|candidate| {
                    crate::same_generated_terminal_submission(candidate, &retired)
                })
        {
            capability.pending_generated_input = None;
            capability.defer_generated_input_until_hook_response = false;
        }
        if self.promote_queued_generated_terminal_input(session_id, runtime_epoch) {
            self.deliver_pending_agent_generated_input(session_id)?;
        }
        Ok(())
    }

    fn deliver_assistant_wake(
        &mut self,
        session_id: &str,
        submission: termloop_invocation::GeneratedTerminalSubmission,
    ) -> Result<(), CoreError> {
        let session = self
            .store
            .sessions()
            .iter()
            .find(|session| session.id == session_id)
            .ok_or(CoreError::NotFound)?;
        if !self.agent_session_runtime_is_current(session) {
            return Err(CoreError::RevisionConflict);
        }
        self.submit_generated_terminal_input(session_id, submission)
    }
}

fn project_id(identity: &PersistentAssistantIdentity) -> &str {
    match identity {
        PersistentAssistantIdentity::Steward { project_id, .. } => project_id,
    }
}

fn agent_name(agent_id: StewardAgentId) -> &'static str {
    match agent_id {
        StewardAgentId::Claude => "claude",
        StewardAgentId::Codex => "codex",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::companion_integrations::steward::{
        AssistantAvailability, StewardConfigurationUpdate,
    };
    use termloop_store::{Store, issue_core_write_authority_for_composition};
    use termloop_terminal::TerminalService;

    fn assistant_session(id: &str, project_id: &str, cwd: &std::path::Path) -> SessionRecord {
        SessionRecord {
            id: id.into(),
            project_id: project_id.into(),
            name: Some(id.into()),
            kind: SessionKind::Agent,
            process: ProcessDescriptor {
                program: "codex".into(),
                args: vec![],
                cwd: cwd.to_string_lossy().into_owned(),
                agent_id: Some("codex".into()),
                template_ref: Some("builtin.assistant.activation".into()),
                template_version: Some(3),
            },
            lifecycle_state: "running".into(),
            runtime_epoch: 7,
            archived_at_epoch_ms: None,
            ask_to_source_session_id: None,
            fork_source_session_id: None,
            run_configuration_id: None,
            improver_target: None,
            ask_to_continuation: None,
            resume_ref: None,
            resume_launch_guard: None,
            resume_failure: None,
            launch_selection: Default::default(),
            naming: Default::default(),
            hidden_in_archive: false,
        }
    }

    #[test]
    fn failed_steward_resume_retires_only_after_ownership_is_safe() {
        let path = std::env::temp_dir().join(format!(
            "termloop-core-assistant-fresh-fallback-{}-{}.json",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let folder = path.with_extension("project");
        std::fs::create_dir_all(&folder).unwrap();
        let mut runtime = CoreRuntime::new(
            Store::open(&path).unwrap(),
            issue_core_write_authority_for_composition(),
            TerminalService::default(),
            7,
        )
        .unwrap();
        let project_id = runtime
            .handle("project.create", json!({"name":"Demo","folderPath":folder}))
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        runtime
            .set_steward_configuration(StewardConfigurationUpdate {
                playbook_evaluator: None,
                auto_compaction: None,
                project_id: &project_id,
                agent_id: "codex",
                model: "default".into(),
                permission: "bypassPermissions".into(),
                reasoning: "default".into(),
                enabled: true,
                system_prompt: String::new(),
                expected_revision: runtime.state_revision(),
                capability: AssistantAvailability::Proven,
                updated_at_epoch_ms: 1,
            })
            .unwrap();
        runtime
            .store
            .attach_steward_executor_session(
                &runtime.write_authority,
                assistant_session("steward-failed", &project_id, &folder),
                &project_id,
                1,
                3,
            )
            .unwrap();
        runtime
            .store
            .mark_session_resume_failed(
                &runtime.write_authority,
                "steward-failed",
                termloop_domain::ResumeFailureReason::ProviderHistoryDamaged,
            )
            .unwrap();
        assert_eq!(
            runtime
                .retire_failed_persistent_assistant_for_fresh_start("steward-failed")
                .unwrap(),
            Some(PersistentAssistantFreshStart::Steward {
                project_id: project_id.clone(),
            })
        );
        assert!(
            runtime
                .request_persistent_steward_launch(&project_id)
                .is_some()
        );
        assert!(
            runtime
                .store
                .sessions()
                .iter()
                .all(|session| session.id != "steward-failed")
        );

        runtime
            .store
            .attach_steward_executor_session(
                &runtime.write_authority,
                assistant_session("steward-uncertain", &project_id, &folder),
                &project_id,
                1,
                4,
            )
            .unwrap();
        runtime
            .store
            .mark_session_resume_failed(
                &runtime.write_authority,
                "steward-uncertain",
                termloop_domain::ResumeFailureReason::RuntimeOwnershipUncertain,
            )
            .unwrap();
        assert_eq!(
            runtime
                .retire_failed_persistent_assistant_for_fresh_start("steward-uncertain")
                .unwrap(),
            None
        );
        assert_eq!(
            runtime.steward_executor_session_id(&project_id).as_deref(),
            Some("steward-uncertain")
        );

        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn repeated_steward_wake_coalesces_while_first_submission_waits_for_idle() {
        let path = std::env::temp_dir().join(format!(
            "termloop-core-steward-wake-coalescing-{}-{}.json",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let folder = path.with_extension("project");
        std::fs::create_dir_all(&folder).unwrap();
        let mut runtime = CoreRuntime::new(
            Store::open(&path).unwrap(),
            issue_core_write_authority_for_composition(),
            TerminalService::default(),
            7,
        )
        .unwrap();
        let project_id = runtime
            .handle("project.create", json!({"name":"Demo","folderPath":folder}))
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        runtime
            .set_steward_configuration(
                crate::companion_integrations::steward::StewardConfigurationUpdate {
                    playbook_evaluator: None,
                    auto_compaction: None,
                    project_id: &project_id,
                    agent_id: "codex",
                    model: "default".into(),
                    permission: "bypassPermissions".into(),
                    reasoning: "default".into(),
                    enabled: true,
                    system_prompt: String::new(),
                    expected_revision: runtime.state_revision(),
                    capability:
                        crate::companion_integrations::steward::AssistantAvailability::Proven,
                    updated_at_epoch_ms: 1,
                },
            )
            .unwrap();
        let session_id = "steward-session";
        runtime
            .store
            .attach_steward_executor_session(
                &runtime.write_authority,
                SessionRecord {
                    id: session_id.into(),
                    project_id: project_id.clone(),
                    name: Some("Project Steward".into()),
                    kind: SessionKind::Agent,
                    process: ProcessDescriptor {
                        program: "codex".into(),
                        args: vec![],
                        cwd: folder.to_string_lossy().into_owned(),
                        agent_id: Some("codex".into()),
                        template_ref: Some("builtin.assistant.activation".into()),
                        template_version: Some(3),
                    },
                    lifecycle_state: "running".into(),
                    runtime_epoch: 7,
                    archived_at_epoch_ms: None,
                    ask_to_source_session_id: None,
                    fork_source_session_id: None,
                    run_configuration_id: None,
                    improver_target: None,
                    ask_to_continuation: None,
                    resume_ref: None,
                    resume_launch_guard: None,
                    resume_failure: None,
                    launch_selection: Default::default(),
                    naming: Default::default(),
                    hidden_in_archive: false,
                },
                &project_id,
                1,
                2,
            )
            .unwrap();

        let message = compose_steward_wake(StewardWakeKind::ConfigurationChanged).unwrap();
        let submission = message.terminal_submission();
        runtime.agent_observations.insert(
            session_id.into(),
            crate::AgentObservationCapability {
                token: None,
                runtime_epoch: 7,
                observation: Some(termloop_agents::AgentObservation {
                    state: termloop_agents::AgentState::Working,
                    source: termloop_agents::AgentSignalSource::DaemonBridge,
                    sequence: 1,
                    observed_at_epoch_ms: 2,
                }),
                last_signal: Some(termloop_agents::AgentSignal::ToolStarted),
                pending_generated_input: Some(submission.clone()),
                defer_generated_input_until_hook_response: false,
                last_notification_type: None,
                pending_wakes: Default::default(),
                subagents: Default::default(),
            },
        );
        // This is the exact state after the first wake was accepted while the
        // activation turn still owned the provider composer. No transport
        // delivery exists yet, but the immutable wake submission is pending.
        runtime.pending_assistant_wake_deliveries.insert(
            session_id.into(),
            PendingAssistantWakeDelivery::Steward {
                project_id: project_id.clone(),
                generation: 1,
                wake_id: 11,
                session_id: session_id.into(),
                runtime_epoch: 7,
                submission,
                confirmation_queued: false,
            },
        );

        for _ in 0..20 {
            assert_eq!(
                runtime
                    .deliver_steward_wake(&project_id, 1, 11, &message)
                    .unwrap(),
                StewardWakeAdmission::Coalesced
            );
        }
        assert_eq!(runtime.pending_assistant_wake_deliveries.len(), 1);
        assert!(runtime.pending_generated_input_queues.is_empty());

        let unrelated_submission =
            crate::test_generated_terminal_submission("An unrelated generated input");
        runtime
            .agent_observations
            .get_mut(session_id)
            .unwrap()
            .pending_generated_input = Some(unrelated_submission);
        runtime.prune_stale_pending_assistant_wake_deliveries();
        assert!(runtime.pending_assistant_wake_deliveries.is_empty());

        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn pending_wake_identity_coalesces_only_the_exact_delivery() {
        let steward_submission = compose_steward_wake(StewardWakeKind::ConfigurationChanged)
            .unwrap()
            .terminal_submission();
        let steward = PendingAssistantWakeDelivery::Steward {
            project_id: "project".into(),
            generation: 3,
            wake_id: 13,
            session_id: "steward".into(),
            runtime_epoch: 7,
            submission: steward_submission,
            confirmation_queued: false,
        };
        assert!(steward.is_same_steward_wake("project", 3, 13, "steward", 7));
        assert!(!steward.is_same_steward_wake("project", 3, 14, "steward", 7));
    }

    #[test]
    fn persistent_steward_wake_delivers_the_claimed_assignment_directly() {
        let assignment = json!({
            "status": "assigned",
            "routine": {"id":"routine-1", "instructions":"Inspect the live provider."},
            "step": {"milestoneId":"review", "tasks":[{"taskId":"task-1"}]}
        });
        let wake = compose_steward_assignment_wake("0123456789abcdef0123456789abcdef", &assignment)
            .unwrap();
        let delivered = wake.delivered_preview();

        assert!(delivered.contains("Exact assigned Routine"));
        assert!(delivered.contains("steward_complete_assignment"));
        assert!(delivered.contains("\"milestoneId\":\"review\""));
        assert!(delivered.contains("\"taskId\":\"task-1\""));
        assert_eq!(wake.terminal_submission().submit_input(), b"\r");
    }
}
