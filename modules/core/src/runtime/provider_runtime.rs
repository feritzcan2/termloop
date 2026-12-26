use std::sync::mpsc::Sender;

use crate::session_launch::{AgentMcpRole, AgentResumePreparationError, AgentResumeReapError};
use crate::{AgentObservationTransport, AgentRuntimeSignal, McpAuthorizer};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
pub(crate) enum ProviderRuntimeMode {
    OptionalObservation,
    Resume,
}

pub(crate) struct ProviderRuntimePreparation<'a> {
    pub agent_id: &'a str,
    pub session_id: &'a str,
    pub runtime_epoch: u64,
    pub cwd: &'a str,
    pub managed_worktree: bool,
    pub account: Option<&'a termloop_agents::AgentAccountContext>,
    pub transport: Option<&'a AgentObservationTransport>,
    pub mode: ProviderRuntimeMode,
    pub authorizer: &'a McpAuthorizer,
    pub fork_source_session_id: Option<&'a str>,
    pub mcp: Option<(&'a str, &'a AgentMcpRole)>,
    pub signals: &'a mut Option<Sender<AgentRuntimeSignal>>,
    pub launch: Option<&'a mut termloop_invocation::LaunchPayload>,
    pub history: Option<&'a str>,
}

#[derive(Debug)]
pub(crate) enum ProviderRuntimePreparationError {
    AccountUnavailable,
    Runtime(AgentResumePreparationError),
    EndpointBindingFailed,
}

struct ProvisionalMcpAdmission {
    authorizer: McpAuthorizer,
    session_id: String,
    runtime_epoch: u64,
    token: String,
}

impl Drop for ProvisionalMcpAdmission {
    fn drop(&mut self) {
        self.authorizer
            .remove_provisional(&self.session_id, self.runtime_epoch, &self.token);
    }
}

/// Owns the provider process and its transport-only credential until the
/// feature commits or explicitly aborts. All preparation/abort work is blocking
/// and must run outside the serialized Core lock.
#[derive(Default)]
pub(crate) struct PreparedProviderRuntime {
    runtime: Option<CodexRuntime>,
    provisional: Option<ProvisionalMcpAdmission>,
}

impl PreparedProviderRuntime {
    pub(crate) fn codex(&self) -> Option<&CodexRuntime> {
        self.runtime.as_ref()
    }

    pub(crate) fn stage_mcp(
        &mut self,
        authorizer: &McpAuthorizer,
        session_id: &str,
        runtime_epoch: u64,
        token: &str,
        role: &AgentMcpRole,
        fork_source_session_id: Option<&str>,
    ) {
        self.provisional.take();
        authorizer.register_provisional(
            session_id.to_owned(),
            runtime_epoch,
            role.clone(),
            token.to_owned(),
            fork_source_session_id,
        );
        self.provisional = Some(ProvisionalMcpAdmission {
            authorizer: authorizer.clone(),
            session_id: session_id.to_owned(),
            runtime_epoch,
            token: token.to_owned(),
        });
    }

    pub(crate) fn prepare(
        &mut self,
        request: ProviderRuntimePreparation<'_>,
    ) -> Result<(), ProviderRuntimePreparationError> {
        use ProviderRuntimePreparationError::{AccountUnavailable, EndpointBindingFailed, Runtime};
        if let Some(account) = request.account {
            account.prepare().map_err(|_| AccountUnavailable)?;
            account.share_user_setup();
        }
        let resume = matches!(request.mode, ProviderRuntimeMode::Resume);
        let codex_supported = request.agent_id == "codex"
            && request
                .transport
                .is_some_and(|transport| transport.daemon_owned_bridge_supported("codex"));
        if let Some((token, role)) = request.mcp {
            self.stage_mcp(
                request.authorizer,
                request.session_id,
                request.runtime_epoch,
                token,
                role,
                request.fork_source_session_id,
            );
        }
        if request.agent_id != "codex" {
            return Ok(());
        }
        if !codex_supported {
            return if resume {
                self.revoke_provisional();
                Err(Runtime(AgentResumePreparationError::ProviderRejected))
            } else {
                Ok(())
            };
        }
        let transport = request.transport.expect("supported bridge transport");
        let signals = request.signals.take().ok_or_else(|| {
            if resume {
                self.revoke_provisional();
            }
            Runtime(AgentResumePreparationError::ProviderRejected)
        })?;
        let runtime = termloop_agent_runtime::start_codex_runtime(
            request.session_id,
            request.runtime_epoch,
            request.cwd,
            request.managed_worktree,
            request.account,
            &transport.provider_process_directory,
            request.mcp.map(|(token, role)| {
                termloop_invocation::AgentMcpLaunch {
                    endpoint: &transport.mcp_endpoint,
                    token,
                    claude_config_path: &transport.claude_mcp_config_path,
                    profile: role.invocation_profile(),
                }
                .connection()
            }),
            request
                .launch
                .as_ref()
                .and_then(|launch| launch.codex_app_server_developer_instructions()),
            request.launch.as_ref().and_then(|launch| {
                launch
                    .codex_runtime_policy()
                    .post_turn_compact_threshold_percent
            }),
            signals,
        )
        .map_err(|error| {
            // An optional bridge failure may still launch a direct TUI. Keep
            // its transport admission until that launch commits or is dropped.
            if resume {
                self.revoke_provisional();
            }
            Runtime(error)
        })?;
        self.runtime = Some(runtime);
        if let Some(history) = request.history
            && let Err(error) = self
                .runtime
                .as_ref()
                .expect("prepared runtime")
                .warm_thread_history(history)
        {
            let reason = match error {
                termloop_agents::CodexThreadHistoryProbeError::Damaged => {
                    AgentResumePreparationError::ProviderHistoryDamaged
                }
                termloop_agents::CodexThreadHistoryProbeError::Unavailable => {
                    AgentResumePreparationError::ProviderRejected
                }
            };
            return Err(Runtime(if self.abort().is_ok() {
                reason
            } else {
                AgentResumePreparationError::RuntimeOwnershipUncertain
            }));
        }
        if let Some(launch) = request.launch {
            if let Err(error) = self
                .runtime
                .as_mut()
                .expect("prepared runtime")
                .prepare_resume_permissions(launch)
            {
                return Err(Runtime(if self.abort().is_ok() {
                    error
                } else {
                    AgentResumePreparationError::RuntimeOwnershipUncertain
                }));
            }
            launch
                .bind_codex_app_server_endpoint(
                    self.runtime.as_ref().expect("prepared runtime").endpoint(),
                )
                .map_err(|_| EndpointBindingFailed)?;
        }
        Ok(())
    }

    /// Core has already committed and promoted this exact credential. Dropping
    /// the provisional guard preserves promoted entries and newer credentials.
    pub(crate) fn take_committed(&mut self) -> Option<CodexRuntime> {
        self.provisional.take();
        self.runtime.take()
    }

    pub(crate) fn revoke_provisional(&mut self) {
        self.provisional.take();
    }

    pub(crate) fn abort(&mut self) -> Result<(), AgentResumeReapError> {
        self.revoke_provisional();
        self.runtime
            .take()
            .map(CodexRuntime::reap)
            .transpose()
            .map(|_| ())
    }
}

impl Drop for PreparedProviderRuntime {
    fn drop(&mut self) {
        let _ = self.abort();
    }
}

pub use termloop_agent_runtime::CodexRuntime;
