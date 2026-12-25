//! The launch of the agent that works a Project's environment out: once,
//! unattended, in an empty folder, with the tools of its own container only.

use termloop_domain::{AgentLaunchSelection, AgentRunNote, EnvironmentAttempt};
use termloop_invocation::{EnvironmentSetupAttempt, EnvironmentSetupContext};

use super::workflow_assistant::CONTAINER_ASSISTANT_PROVIDER;
use super::{AgentLaunchPlan, AgentMcpRole};
use crate::runtime::playbook_evaluation::environment_setup::agent::AGENT_TIME;
use crate::runtime::playbook_evaluation::environment_setup::set_up::BUILDER_COMMAND_SECONDS;
use crate::runtime::playbook_evaluation::run_container::BUILDER_COMMANDS_MAX;
use crate::{CoreError, CoreRuntime};

const ENVIRONMENT_SETUP_FOLDER: &str = "environment-setup.v1";
const ENVIRONMENT_SETUP_NAME: &str = "Environment setup";

impl CoreRuntime {
    /// `None` when the agent cannot start.
    pub(crate) fn plan_environment_setup(
        &self,
        run_id: &str,
        project_id: &str,
        selection: AgentLaunchSelection,
        attempts: Vec<EnvironmentAttempt>,
    ) -> Result<Option<AgentLaunchPlan>, CoreError> {
        let Some(mut plan) =
            self.plan_in_an_empty_folder(ENVIRONMENT_SETUP_FOLDER, project_id, selection)?
        else {
            return Ok(None);
        };
        plan.mcp_role = AgentMcpRole::EnvironmentSetup {
            run_id: run_id.to_owned(),
        };
        plan.fork_name = Some(ENVIRONMENT_SETUP_NAME.into());
        plan.environment_setup_context = Some(EnvironmentSetupContext {
            commands_max: BUILDER_COMMANDS_MAX,
            command_minutes: BUILDER_COMMAND_SECONDS / 60,
            total_minutes: u32::try_from(AGENT_TIME.as_secs() / 60).unwrap_or(u32::MAX),
            docker: self.docker_rule_of(project_id),
            attempts: attempts
                .into_iter()
                .map(|attempt| EnvironmentSetupAttempt {
                    failure: serde_json::to_value(attempt.failure)
                        .ok()
                        .and_then(|failure| failure.as_str().map(str::to_owned))
                        .unwrap_or_default(),
                    detail: attempt.detail,
                    output: attempt.output,
                })
                .collect(),
        });
        Ok(Some(plan))
    }

    pub(crate) fn note_environment_setup_agent(
        &mut self,
        project_id: &str,
        run_id: &str,
        selection: &AgentLaunchSelection,
    ) {
        let note = AgentRunNote {
            agent_name: Some(ENVIRONMENT_SETUP_NAME.into()),
            provider: Some(CONTAINER_ASSISTANT_PROVIDER.into()),
            model: Some(selection.model.clone()),
            ..AgentRunNote::default()
        };
        self.note_agent_run(project_id, run_id, None, None, note);
    }

    pub(super) fn revalidate_environment_setup_launch(
        &self,
        plan: &AgentLaunchPlan,
    ) -> Result<(), CoreError> {
        match &plan.mcp_role {
            AgentMcpRole::EnvironmentSetup { run_id }
                if !self.environment_setup_may_start(
                    run_id,
                    &plan.session_id,
                    plan.runtime_epoch,
                ) =>
            {
                Err(CoreError::TrackerReportStale)
            }
            _ => Ok(()),
        }
    }
}

pub(super) fn environment_setup_launch(
    plan: &AgentLaunchPlan,
    conversation: termloop_invocation::AgentConversationLaunch<'_>,
    observation: Option<termloop_invocation::AgentObservationLaunch<'_>>,
    mcp: termloop_invocation::AgentMcpLaunch<'_>,
) -> Result<termloop_invocation::LaunchPayload, termloop_invocation::InvocationError> {
    termloop_invocation::environment_setup_headless(
        &plan.agent_id,
        &plan.cwd,
        &plan.interactive_options.clone().unwrap_or_default(),
        conversation.in_account(plan.account.as_ref()),
        observation,
        mcp,
        plan.environment_setup_context
            .as_ref()
            .ok_or(termloop_invocation::InvocationError::InvalidPromptBinding)?,
    )
}
