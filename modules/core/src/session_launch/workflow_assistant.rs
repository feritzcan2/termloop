//! The launch of the workflow assistant: once per message, unattended, and
//! read-only in the Project's own checkout.

use termloop_domain::AgentLaunchSelection;

use super::{AgentLaunchPlan, AgentMcpRole};
use crate::{CoreError, CoreRuntime};

impl CoreRuntime {
    /// `None` when the agent cannot start.
    pub(crate) fn plan_workflow_assistant(
        &self,
        turn_id: &str,
        project_id: &str,
        agent_id: &str,
        selection: AgentLaunchSelection,
    ) -> Result<Option<AgentLaunchPlan>, CoreError> {
        let cwd = self
            .store
            .projects()
            .iter()
            .find(|project| project.id == project_id)
            .map(|project| project.folder_path.clone())
            .ok_or(CoreError::NotFound)?;
        let Some(mut plan) =
            self.plan_evaluator_launch_in(project_id, cwd, None, agent_id, selection)?
        else {
            return Ok(None);
        };
        plan.mcp_role = AgentMcpRole::WorkflowAssistant {
            turn_id: turn_id.to_owned(),
        };
        plan.fork_name = Some("Workflow assistant".into());
        Ok(Some(plan))
    }

    pub(super) fn revalidate_workflow_assistant_launch(
        &self,
        plan: &AgentLaunchPlan,
    ) -> Result<(), CoreError> {
        match &plan.mcp_role {
            AgentMcpRole::WorkflowAssistant { turn_id }
                if !self.workflow_assistant_may_start(
                    turn_id,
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

pub(super) fn workflow_assistant_launch(
    plan: &AgentLaunchPlan,
    conversation: termloop_invocation::AgentConversationLaunch<'_>,
    observation: Option<termloop_invocation::AgentObservationLaunch<'_>>,
    mcp: termloop_invocation::AgentMcpLaunch<'_>,
) -> Result<termloop_invocation::LaunchPayload, termloop_invocation::InvocationError> {
    termloop_invocation::workflow_assistant_headless(
        &plan.agent_id,
        &plan.cwd,
        &plan.interactive_options.clone().unwrap_or_default(),
        conversation.in_account(plan.account.as_ref()),
        // Codex exec reports through neither hooks nor an App Server.
        observation.filter(|_| plan.agent_id == "claude"),
        mcp,
    )
}
