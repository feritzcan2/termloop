//! The launch of the workflow assistant: once per message, unattended, and
//! read-only in the Project's own checkout.

use termloop_domain::{AgentLaunchSelection, WorkflowAssistantContinuation};
use termloop_invocation::{AgentConversationLaunch, WORKFLOW_ASSISTANT_INSTRUCTIONS_VERSION};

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

impl AgentLaunchPlan {
    /// Goes on with `known` where this launch's provider, account, and
    /// instructions are the ones it began with. Nothing else of the launch
    /// changes: its limits are those of a fresh one.
    pub(crate) fn continue_assistant_conversation(
        &mut self,
        known: &WorkflowAssistantContinuation,
    ) -> bool {
        let same = self.assistant_continuation().is_some_and(|fresh| {
            fresh.resume_ref.provider == known.resume_ref.provider
                && fresh.account_id == known.account_id
                && fresh.instructions_version == known.instructions_version
        });
        if same {
            self.resume_ref = Some(known.resume_ref.clone());
            self.continues_conversation = true;
        }
        same
    }

    /// What the next message can go on with. Codex names no conversation to a
    /// run without a terminal, so there is none.
    pub(crate) fn assistant_continuation(&self) -> Option<WorkflowAssistantContinuation> {
        Some(WorkflowAssistantContinuation {
            resume_ref: self.resume_ref.clone()?,
            account_id: self
                .account
                .as_ref()
                .map(|account| account.account_id.clone()),
            instructions_version: WORKFLOW_ASSISTANT_INSTRUCTIONS_VERSION,
        })
    }
}

pub(super) fn workflow_assistant_launch(
    plan: &AgentLaunchPlan,
    conversation: AgentConversationLaunch<'_>,
    observation: Option<termloop_invocation::AgentObservationLaunch<'_>>,
    mcp: termloop_invocation::AgentMcpLaunch<'_>,
) -> Result<termloop_invocation::LaunchPayload, termloop_invocation::InvocationError> {
    let conversation = match &plan.resume_ref {
        Some(resume_ref) if plan.continues_conversation => {
            AgentConversationLaunch::Resume { resume_ref }
        }
        _ => conversation,
    };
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
