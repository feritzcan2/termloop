//! The launch of an agent that does something outside TermLoop: unattended,
//! in an empty folder of its own, with exactly the tools its action names.

use termloop_domain::AgentLaunchSelection;

use super::{AgentLaunchPlan, AgentMcpRole};
use crate::{CoreError, CoreRuntime};

impl CoreRuntime {
    /// `None` when the agent cannot start.
    pub(crate) fn plan_outside_action(
        &self,
        run_id: &str,
        project_id: &str,
        directory: String,
        selection: AgentLaunchSelection,
        context: termloop_invocation::OutsideActionContext,
    ) -> Result<Option<AgentLaunchPlan>, CoreError> {
        let Some(mut plan) =
            self.plan_evaluator_launch_in(project_id, directory, None, "claude", selection)?
        else {
            return Ok(None);
        };
        plan.mcp_role = AgentMcpRole::OutsideAction {
            run_id: run_id.to_owned(),
        };
        plan.fork_name = Some("Outside action".into());
        plan.outside_action_context = Some(context);
        Ok(Some(plan))
    }

    pub(super) fn revalidate_outside_action_launch(
        &self,
        plan: &AgentLaunchPlan,
    ) -> Result<(), CoreError> {
        let AgentMcpRole::OutsideAction { run_id } = &plan.mcp_role else {
            return Ok(());
        };
        let may_start = plan.outside_action_context.as_ref().is_some_and(|context| {
            self.outside_action_may_start(
                run_id,
                &plan.session_id,
                plan.runtime_epoch,
                &context.tools,
            )
        });
        if may_start {
            Ok(())
        } else {
            Err(CoreError::TrackerReportStale)
        }
    }
}

pub(super) fn outside_action_launch(
    plan: &AgentLaunchPlan,
    conversation: termloop_invocation::AgentConversationLaunch<'_>,
    observation: Option<termloop_invocation::AgentObservationLaunch<'_>>,
    mcp: termloop_invocation::AgentMcpLaunch<'_>,
) -> Result<termloop_invocation::LaunchPayload, termloop_invocation::InvocationError> {
    termloop_invocation::outside_action_headless(
        &plan.agent_id,
        &plan.cwd,
        &plan.interactive_options.clone().unwrap_or_default(),
        conversation.in_account(plan.account.as_ref()),
        observation,
        mcp,
        plan.outside_action_context
            .as_ref()
            .ok_or(termloop_invocation::InvocationError::InvalidPromptBinding)?,
    )
}
