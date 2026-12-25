//! The launch of an agent that does work a person or a workflow asked for. It runs as a
//! step's fixer does: once, unattended, read-only on the server, in a
//! workspace leased at the commit it starts from.

use termloop_domain::{AgentLaunchSelection, AgentWorkRecord, PlaybookStepAnswer, TeamAgent};

use super::{AgentLaunchPlan, AgentMcpRole};
use crate::runtime::playbook_evaluation::workspace::PreparedEvaluation;
use crate::runtime::playbook_fixer::{CHANGE_FILE_MAX_BYTES, CHANGE_FILES_MAX};
use crate::{CoreError, CoreRuntime};

impl CoreRuntime {
    /// Plans the agent in its prepared workspace. `None` when it cannot start.
    pub(crate) fn plan_agent_work(
        &self,
        run_id: &str,
        work: &AgentWorkRecord,
        (agent, selection): (TeamAgent, AgentLaunchSelection),
        protected_paths: Vec<String>,
        prepared: &PreparedEvaluation,
    ) -> Result<Option<AgentLaunchPlan>, CoreError> {
        let Some(run) = &prepared.run else {
            return Ok(None);
        };
        let Some(mut plan) = self.plan_evaluator_launch_in(
            &work.project_id,
            prepared.workspace.directory.clone(),
            None,
            &agent.provider,
            selection,
        )?
        else {
            return Ok(None);
        };
        plan.mcp_role = AgentMcpRole::AgentWork {
            run_id: run_id.to_owned(),
        };
        plan.fork_name = Some("Agent work".into());
        plan.agent_work_context = Some(termloop_invocation::AgentWorkContext {
            title: work.title.clone(),
            instructions: work.instructions.clone(),
            base_branch: work.base_branch.clone(),
            checkout_commit: prepared.workspace.commit.clone(),
            team_agent: termloop_invocation::PlaybookEvaluatorTeamAgent {
                name: agent.name,
                instructions: agent.instructions,
                outside_tools: Vec::new(),
            },
            run_environment: self.told_run_environment(&work.project_id, run),
            repository_rules: prepared.repository_rules.clone(),
            github_cli: prepared.github_cli,
            protected_paths,
            files_max: CHANGE_FILES_MAX,
            file_max_bytes: CHANGE_FILE_MAX_BYTES,
            answered: work
                .origin
                .as_ref()
                .map(|origin| termloop_invocation::AgentWorkAnswer {
                    step: origin.milestone_title.clone(),
                    yes: origin.answer == PlaybookStepAnswer::Yes,
                    pull_request: origin.pull_request_number,
                    commit: origin.commit.clone(),
                    evidence: origin.evidence.clone(),
                    finds_cause: origin.finds_cause,
                }),
            approved: work.request.clone(),
            way: work
                .origin
                .as_ref()
                .and_then(|origin| self.way_of_work(&work.project_id, origin)),
        });
        Ok(Some(plan))
    }

    pub(super) fn revalidate_agent_work_launch(
        &self,
        plan: &AgentLaunchPlan,
    ) -> Result<(), CoreError> {
        match &plan.mcp_role {
            AgentMcpRole::AgentWork { run_id }
                if !self.agent_work_may_start(run_id, &plan.session_id, plan.runtime_epoch) =>
            {
                Err(CoreError::TrackerReportStale)
            }
            _ => Ok(()),
        }
    }
}

pub(super) fn agent_work_launch(
    plan: &AgentLaunchPlan,
    conversation: termloop_invocation::AgentConversationLaunch<'_>,
    observation: Option<termloop_invocation::AgentObservationLaunch<'_>>,
    mcp: termloop_invocation::AgentMcpLaunch<'_>,
) -> Result<termloop_invocation::LaunchPayload, termloop_invocation::InvocationError> {
    termloop_invocation::agent_work_headless(
        &plan.agent_id,
        &plan.cwd,
        &plan.interactive_options.clone().unwrap_or_default(),
        conversation.in_account(plan.account.as_ref()),
        // Codex exec reports through neither hooks nor an App Server.
        observation.filter(|_| plan.agent_id == "claude"),
        mcp,
        plan.agent_work_context
            .as_ref()
            .ok_or(termloop_invocation::InvocationError::InvalidPromptBinding)?,
    )
}
