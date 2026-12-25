//! The launch of the agent that finds out how a step is best done: once,
//! unattended, in an empty folder, with the tools of its own container only.

use termloop_domain::{AgentLaunchSelection, AgentRunNote};
use termloop_invocation::StepHelperContext;

use super::workflow_assistant::CONTAINER_ASSISTANT_PROVIDER;
use super::{AgentLaunchPlan, AgentMcpRole};
use crate::{CoreError, CoreRuntime};

const STEP_HELPER_FOLDER: &str = "step-helper.v1";
const STEP_HELPER_NAME: &str = "Step helper";

impl CoreRuntime {
    /// `None` when the agent cannot start.
    pub(crate) fn plan_step_helper(
        &self,
        run_id: &str,
        project_id: &str,
        selection: AgentLaunchSelection,
        context: StepHelperContext,
    ) -> Result<Option<AgentLaunchPlan>, CoreError> {
        let plan = self.plan_in_an_empty_folder(STEP_HELPER_FOLDER, project_id, selection)?;
        Ok(plan.map(|mut plan| {
            plan.mcp_role = AgentMcpRole::StepHelper {
                run_id: run_id.to_owned(),
            };
            plan.fork_name = Some(STEP_HELPER_NAME.into());
            plan.step_helper_context = Some(context);
            plan
        }))
    }

    pub(crate) fn note_step_helper(
        &mut self,
        project_id: &str,
        run_id: &str,
        selection: &AgentLaunchSelection,
    ) {
        let note = AgentRunNote {
            agent_name: Some(STEP_HELPER_NAME.into()),
            provider: Some(CONTAINER_ASSISTANT_PROVIDER.into()),
            model: Some(selection.model.clone()),
            ..AgentRunNote::default()
        };
        self.note_agent_run(project_id, run_id, None, None, note);
    }

    pub(super) fn revalidate_step_helper_launch(
        &self,
        plan: &AgentLaunchPlan,
    ) -> Result<(), CoreError> {
        match &plan.mcp_role {
            AgentMcpRole::StepHelper { run_id }
                if !self.step_helper_may_start(run_id, &plan.session_id, plan.runtime_epoch) =>
            {
                Err(CoreError::TrackerReportStale)
            }
            _ => Ok(()),
        }
    }
}

pub(super) fn step_helper_launch(
    plan: &AgentLaunchPlan,
    conversation: termloop_invocation::AgentConversationLaunch<'_>,
    observation: Option<termloop_invocation::AgentObservationLaunch<'_>>,
    mcp: termloop_invocation::AgentMcpLaunch<'_>,
) -> Result<termloop_invocation::LaunchPayload, termloop_invocation::InvocationError> {
    termloop_invocation::step_helper_headless(
        &plan.agent_id,
        &plan.cwd,
        &plan.interactive_options.clone().unwrap_or_default(),
        conversation.in_account(plan.account.as_ref()),
        observation,
        mcp,
        plan.step_helper_context
            .as_ref()
            .ok_or(termloop_invocation::InvocationError::InvalidPromptBinding)?,
    )
}
