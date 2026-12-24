//! The launch of the Product Owner: once per turn, unattended, read-only, and
//! without a shell. It continues its own earlier conversation when it can.

use termloop_domain::{AgentLaunchSelection, ResumeRef};
use termloop_invocation::{
    AgentConversationLaunch, AgentMcpLaunch, AgentObservationLaunch, InvocationError,
    LaunchPayload, ProductOwnerContext,
};

use super::{AgentLaunchPlan, AgentMcpRole};
use crate::{CoreError, CoreRuntime};

/// The one provider whose unattended runs need no shell to read files and
/// can be continued later.
pub(crate) const PRODUCT_OWNER_PROVIDER: &str = "claude";

pub(crate) struct ProductOwnerLaunch {
    pub(crate) context: ProductOwnerContext,
    pub(crate) continues: Option<ResumeRef>,
}

impl CoreRuntime {
    /// A launch in exactly `directory`. `None` when the agent cannot start.
    pub(crate) fn plan_product_owner(
        &self,
        turn_id: &str,
        project_id: &str,
        directory: String,
        selection: AgentLaunchSelection,
        launch: ProductOwnerLaunch,
    ) -> Result<Option<AgentLaunchPlan>, CoreError> {
        let Some(mut plan) = self.plan_evaluator_launch_in(
            project_id,
            directory,
            None,
            PRODUCT_OWNER_PROVIDER,
            selection,
        )?
        else {
            return Ok(None);
        };
        plan.mcp_role = AgentMcpRole::ProductOwner {
            turn_id: turn_id.to_owned(),
        };
        plan.fork_name = Some(launch.context.agent_name.clone());
        if let Some(reference) = &launch.continues {
            plan.resume_ref = Some(reference.clone());
        }
        plan.product_owner = Some(launch);
        Ok(Some(plan))
    }

    pub(super) fn revalidate_product_owner_launch(
        &self,
        plan: &AgentLaunchPlan,
    ) -> Result<(), CoreError> {
        match &plan.mcp_role {
            AgentMcpRole::ProductOwner { turn_id }
                if !self.request_turn_may_start(turn_id, &plan.session_id) =>
            {
                Err(CoreError::TrackerReportStale)
            }
            _ => Ok(()),
        }
    }
}

impl AgentLaunchPlan {
    /// The provider conversation it will have, new or continued.
    pub(crate) fn conversation_reference(&self) -> Option<&ResumeRef> {
        self.resume_ref.as_ref()
    }
}

pub(super) fn product_owner_launch(
    plan: &AgentLaunchPlan,
    observation: Option<AgentObservationLaunch<'_>>,
    mcp: AgentMcpLaunch<'_>,
) -> Result<LaunchPayload, InvocationError> {
    let launch = plan
        .product_owner
        .as_ref()
        .ok_or(InvocationError::InvalidPromptBinding)?;
    let conversation = match &launch.continues {
        Some(resume_ref) => AgentConversationLaunch::Resume { resume_ref },
        None => AgentConversationLaunch::Fresh {
            resume_ref: plan.resume_ref.as_ref(),
        },
    };
    termloop_invocation::product_owner_headless(
        &plan.agent_id,
        &plan.cwd,
        &plan.interactive_options.clone().unwrap_or_default(),
        conversation.in_account(plan.account.as_ref()),
        observation,
        mcp,
        &launch.context,
    )
}
