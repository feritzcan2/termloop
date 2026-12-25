//! The launch of an agent that changes what a step's judge blocked. It runs
//! as its judge does: once, unattended, read-only on the server, in a
//! workspace leased at the commit it starts from.

use serde_json::json;
use termloop_domain::{AgentLaunchSelection, PlaybookMilestone, TeamAgent};

use super::{AgentLaunchPlan, AgentMcpRole};
use crate::runtime::playbook_evaluation::workspace::PreparedEvaluation;
use crate::runtime::playbook_fixer::{CHANGE_FILE_MAX_BYTES, CHANGE_FILES_MAX};
use crate::{CoreError, CoreRuntime};

impl CoreRuntime {
    /// Plans the fixer in its prepared workspace. `None` when it cannot start.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn plan_playbook_fixer(
        &self,
        run_id: &str,
        project_id: &str,
        task_id: &str,
        milestone: &PlaybookMilestone,
        complete_when: &str,
        (agent, selection): (TeamAgent, AgentLaunchSelection),
        finding: termloop_invocation::PlaybookFixerFinding,
        protected_paths: Vec<String>,
        prepared: &PreparedEvaluation,
    ) -> Result<Option<AgentLaunchPlan>, CoreError> {
        let workspace = &prepared.workspace;
        let Some(run) = &prepared.run else {
            return Ok(None);
        };
        let Some(mut task) = self.unattended_evaluator_context(
            task_id,
            &json!({ "step": { "title": milestone.title, "completeWhen": complete_when } }),
            Some(workspace.commit.clone()),
            termloop_invocation::PlaybookEvaluatorCheckout {
                commit: workspace.commit.clone(),
                base_commit: workspace.base_commit.clone(),
                reason: termloop_invocation::PlaybookEvaluatorCheckoutReason::PullRequestHead,
            },
            prepared,
        ) else {
            return Ok(None);
        };
        task.team_agent = Some(termloop_invocation::PlaybookEvaluatorTeamAgent {
            name: agent.name,
            instructions: agent.instructions,
            outside_tools: Vec::new(),
        });
        task.run_environment = Some(self.told_run_environment(project_id, run));
        let Some(mut plan) = self.plan_evaluator_launch_in(
            project_id,
            workspace.directory.clone(),
            None,
            &agent.provider,
            selection,
        )?
        else {
            return Ok(None);
        };
        plan.mcp_role = AgentMcpRole::PlaybookFixer {
            run_id: run_id.to_owned(),
        };
        plan.fork_name = Some("Playbook fix".into());
        plan.playbook_fixer_context = Some(termloop_invocation::PlaybookFixerContext {
            task,
            finding,
            job: milestone.fixer_job.clone(),
            protected_paths,
            files_max: CHANGE_FILES_MAX,
            file_max_bytes: CHANGE_FILE_MAX_BYTES,
        });
        Ok(Some(plan))
    }

    pub(super) fn revalidate_playbook_fixer_launch(
        &self,
        plan: &AgentLaunchPlan,
    ) -> Result<(), CoreError> {
        match &plan.mcp_role {
            AgentMcpRole::PlaybookFixer { run_id }
                if !self.fixer_run_may_start(run_id, &plan.session_id, plan.runtime_epoch) =>
            {
                Err(CoreError::TrackerReportStale)
            }
            _ => Ok(()),
        }
    }
}

impl AgentLaunchPlan {
    /// Whether it runs once and non-interactively.
    pub(super) fn runs_headless(&self) -> bool {
        self.playbook_fixer_context.is_some()
            || self.agent_work_context.is_some()
            || matches!(
                self.mcp_role,
                AgentMcpRole::WorkflowAssistant { .. }
                    | AgentMcpRole::ProductOwner { .. }
                    | AgentMcpRole::OutsideAction { .. }
                    | AgentMcpRole::ContainerAssistant { .. }
                    | AgentMcpRole::EnvironmentSetup { .. }
                    | AgentMcpRole::StepHelper { .. }
            )
            || self.runs_headless_playbook_evaluator()
    }

    pub(crate) fn session_identity(&self) -> (String, u64) {
        (self.session_id.clone(), self.runtime_epoch)
    }
}

pub(super) fn playbook_fixer_launch(
    plan: &AgentLaunchPlan,
    conversation: termloop_invocation::AgentConversationLaunch<'_>,
    observation: Option<termloop_invocation::AgentObservationLaunch<'_>>,
    mcp: termloop_invocation::AgentMcpLaunch<'_>,
) -> Result<termloop_invocation::LaunchPayload, termloop_invocation::InvocationError> {
    termloop_invocation::playbook_fixer_headless(
        &plan.agent_id,
        &plan.cwd,
        &plan.interactive_options.clone().unwrap_or_default(),
        conversation.in_account(plan.account.as_ref()),
        // Codex exec reports through neither hooks nor an App Server.
        observation.filter(|_| plan.agent_id == "claude"),
        mcp,
        plan.playbook_fixer_context
            .as_ref()
            .ok_or(termloop_invocation::InvocationError::InvalidPromptBinding)?,
    )
}
