//! The launch of the workflow assistant: once per message, unattended, and
//! read-only in the Project's own checkout.

use termloop_domain::{AgentLaunchSelection, WorkflowAssistantContinuation};
use termloop_invocation::{
    AgentConversationLaunch, CONTAINER_ASSISTANT_INSTRUCTIONS_VERSION,
    WORKFLOW_ASSISTANT_INSTRUCTIONS_VERSION,
};

use super::{AgentLaunchPlan, AgentMcpRole};
use crate::{CoreError, CoreRuntime};

const CONTAINER_ASSISTANT_FOLDER: &str = "container-assistant.v1";
/// The one provider whose unattended run has no shell of its own.
pub(crate) const CONTAINER_ASSISTANT_PROVIDER: &str = "claude";
pub(crate) const CONTAINER_ASSISTANT_NAME: &str = "Docker setup";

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

    /// The same for the server's own conversation: in a folder that holds
    /// nothing, always the same one, because the provider keeps a conversation
    /// with the folder it began in. Its Session is one of `project_id`.
    pub(crate) fn plan_container_assistant(
        &self,
        turn_id: &str,
        project_id: &str,
        selection: AgentLaunchSelection,
    ) -> Result<Option<AgentLaunchPlan>, CoreError> {
        let plan =
            self.plan_in_an_empty_folder(CONTAINER_ASSISTANT_FOLDER, project_id, selection)?;
        Ok(plan.map(|mut plan| {
            plan.mcp_role = AgentMcpRole::ContainerAssistant {
                turn_id: turn_id.to_owned(),
            };
            plan.fork_name = Some(CONTAINER_ASSISTANT_NAME.into());
            plan
        }))
    }

    /// For the provider that needs no shell, in a folder of the server's own.
    pub(super) fn plan_in_an_empty_folder(
        &self,
        folder: &str,
        project_id: &str,
        selection: AgentLaunchSelection,
    ) -> Result<Option<AgentLaunchPlan>, CoreError> {
        let folder = self.store.state_directory().join(folder);
        termloop_platform::ensure_private_directory(&folder)
            .and_then(|()| termloop_platform::canonical_existing_directory_path(&folder))
            .map_err(|error| CoreError::Terminal(error.to_string()))
            .and_then(|folder| {
                self.plan_evaluator_launch_in(
                    project_id,
                    folder.to_string_lossy().into_owned(),
                    None,
                    CONTAINER_ASSISTANT_PROVIDER,
                    selection,
                )
            })
    }

    pub(super) fn revalidate_workflow_assistant_launch(
        &self,
        plan: &AgentLaunchPlan,
    ) -> Result<(), CoreError> {
        match &plan.mcp_role {
            AgentMcpRole::WorkflowAssistant { turn_id }
            | AgentMcpRole::ContainerAssistant { turn_id }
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

    /// Whether it answers about the container engine and no Project's workflow.
    pub fn is_container_assistant(&self) -> bool {
        matches!(self.mcp_role, AgentMcpRole::ContainerAssistant { .. })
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
            instructions_version: match self.mcp_role {
                AgentMcpRole::ContainerAssistant { .. } => CONTAINER_ASSISTANT_INSTRUCTIONS_VERSION,
                _ => WORKFLOW_ASSISTANT_INSTRUCTIONS_VERSION,
            },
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
    let headless = match plan.mcp_role {
        AgentMcpRole::ContainerAssistant { .. } => {
            termloop_invocation::container_assistant_headless
        }
        _ => termloop_invocation::workflow_assistant_headless,
    };
    headless(
        &plan.agent_id,
        &plan.cwd,
        &plan.interactive_options.clone().unwrap_or_default(),
        conversation.in_account(plan.account.as_ref()),
        // Codex exec reports through neither hooks nor an App Server.
        observation.filter(|_| plan.agent_id == "claude"),
        mcp,
    )
}
