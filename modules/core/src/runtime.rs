//! Private serialized command/transaction runtime.

mod agent_accounts;
mod agent_activity;
mod agent_attention;
pub(crate) mod agent_work;
pub(crate) mod workflow_assistant;
pub use agent_accounts::AgentAccountSwitchPlan;
pub use agent_activity::{AgentActivityBackfillPlan, ObservedAgentActivity};
pub(crate) mod agent_run_activity;
mod agent_run_history;
mod codex_thread_name;
pub(crate) mod generated_input_delivery;
pub(crate) mod outside_action;
pub(crate) mod playbook_evaluation;
mod playbook_evaluation_history;
pub mod playbook_fixer;
pub(crate) mod preview_tickets;
pub(crate) mod provider_observation_ingress;
pub(crate) mod provider_runtime;
pub(crate) mod pull_request_task;
pub(crate) mod request;
pub(crate) mod server_activity;
mod session_retirement;
pub(crate) mod step_trials;
pub(crate) mod steward_change;
pub(crate) mod work_folders;
pub(crate) mod workflow_pull_request;

use crate::{CoreError, CoreRuntime};
use serde_json::Value;

impl CoreRuntime {
    pub fn project_exists(&self, project_id: &str) -> bool {
        !self.project_delete_reservations.contains(project_id)
            && !self
                .project_assistant_reset_reservations
                .contains(project_id)
            && self
                .store
                .projects()
                .iter()
                .any(|project| project.id == project_id)
    }

    pub fn handle(&mut self, method: &str, params: Value) -> Result<Value, CoreError> {
        match method {
            "agent.accountList" => Ok(self.agent_account_list()),
            "agent.accountCreate" => self.create_agent_account(params),
            "agent.accountRename" => self.rename_agent_account(params),
            "agent.accountSetDefault" => self.set_default_agent_account(params),
            "agent.forkSettingsGet" => Ok(self.agent_fork_settings_get()),
            "agent.forkSettingsSet" => self.set_agent_fork_settings(params),
            "agent.libraryGet" => self.agent_library_get(),
            "agent.profileCreate" => self.create_agent_profile(params),
            "agent.profileUpdate" => self.update_agent_profile(params),
            "agent.profileDelete" => self.delete_agent_profile(params),
            "agent.profileFavorite" => self.favorite_agent_profile(params),
            "mcp.toolSettingsGet" => self.mcp_tool_settings_get(),
            "mcp.toolDescriptionUpdate" => self.update_mcp_tool_description(params),
            "mcp.toolDescriptionReset" => self.reset_mcp_tool_description(params),
            "project.create" => self.create_project(params),
            "project.list" => self.list_projects(),
            "project.taskAutomationGet" => self.get_project_task_automation(params),
            "project.taskAutomationSet" => self.set_project_task_automation(params),
            "project.runEnvironmentGet" => self.get_project_run_environment(params),
            "project.runEnvironmentSet" => self.set_project_run_environment(params),
            "project.updateDetails" => self.update_project_details(params),
            "project.delete" => {
                let result = self.delete_project(params);
                if result.is_ok() {
                    let sessions = self.store.sessions();
                    self.agent_conversation_activity.retain(|session_id| {
                        sessions.iter().any(|session| session.id == *session_id)
                    });
                    self.retain_current_tracker_runtime();
                    self.retain_current_task_source_runtime();
                }
                result
            }
            "task.create" => self.create_task(params),
            "task.list" => self.list_tasks(params),
            "task.inspectArchive" => self.inspect_task_archive(params),
            "task.archive" => self.archive_task(params),
            "task.abandonArchive" => self.abandon_task_archive(params),
            "task.restore" => self.restore_task(params),
            "task.archivedContext" => self.archived_task_context(params),
            "task.bindBranch" => self.bind_task_branch(params),
            "task.provisionWorktree" => self.provision_task_worktree(params),
            "task.dismissWorktreeProvisioning" => self.dismiss_task_worktree_provisioning(params),
            "task.rename" => self.rename_task(params),
            "task.updateBrief" => self.update_task_brief(params),
            "task.updateDeveloperNotes" => self.update_task_developer_notes(params),
            // The daemon's `task.close` is the one close path: it removes the
            // checkout and stops Agents outside the core lock. This in-core
            // close only parks Agents and backs unit tests.
            #[cfg(test)]
            "task.close" => self.close_task(params),
            "task.finalizeClosedWorktreeRemoval" => self.finalize_closed_worktree_removal(params),
            "task.reopen" => self.reopen_task(params),
            "task.delete" => self.delete_task(params),
            "task.deleteArchived" => self.delete_archived_task(params),
            "session.launchTerminal" => self.launch_terminal(params),
            "session.list" => self.list_sessions(),
            "session.listArchived" => self.list_archived_sessions(params),
            "session.inspectArchive" => self.inspect_session_archive(params),
            "session.archive" => self.archive_session(params),
            "session.restoreArchived" => self.restore_archived_session(params),
            "session.deleteArchived" => self.delete_archived_session(params),
            "session.rename" => self.rename_session(params),
            "agent.statusList" => self.agent_status_list(),
            "agent.attentionAcknowledge" => self.acknowledge_agent_attention(params),
            "agent.pendingWakesMute" => self.mute_agent_pending_wakes(params),
            "companion.transcriptList" => self.list_companion_transcript(params),
            "companion.transcriptClear" => self.clear_companion_transcript(params),
            "steward.configurationGet" => self.get_steward_configuration(params),
            "runConfiguration.list" => self.list_run_configurations(params),
            "runConfiguration.create" => self.create_run_configuration(params),
            "runConfiguration.update" => self.update_run_configuration(params),
            "runConfiguration.delete" => self.delete_run_configuration(params),
            "workflow.configurationList" => self.list_workflow_configurations(params),
            "workflow.configurationCreate" => self.create_workflow_configuration(params),
            "workflow.configurationUpdate" => self.update_workflow_configuration(params),
            "workflow.configurationDelete" => self.delete_workflow_configuration(params),
            "workflow.executionCancel" => self.cancel_workflow_execution(params),
            "configuration.versionList" => self.list_configuration_versions(params),
            "run.runtimeList" => self.list_run_runtime(params),
            "routine.configurationList" => self.list_tracker_configurations(params),
            "playbook.get" => self.get_playbook(params),
            "playbook.template" => self.playbook_template(params),
            "playbook.runtime" => self.playbook_runtime(params),
            "developer.list" => self.list_developers(params),
            "developer.setEnabled" => self.set_developer_enabled(params),
            "developer.contactSet" => self.set_developer_contact(params),
            "playbookCheck.list" => self.list_playbook_checks(params),
            "playbookCheck.save" => self.save_playbook_check(params),
            "playbookCheck.delete" => self.delete_playbook_check(params),
            "teamAgent.list" => Ok(self.list_team_agents()),
            "teamAgent.create" => self.create_team_agent(params),
            "teamAgent.update" => self.update_team_agent(params),
            "teamAgent.delete" => self.delete_team_agent(params),
            "outsideTool.update" => self.update_outside_tools(params),
            "playbook.checkAgain" => self.check_playbook_step_again(params),
            "playbook.tryStep" => self.try_playbook_step(params),
            "playbook.tryAction" => self.try_playbook_action(params),
            "playbook.stepTrialSet" => self.set_step_trial(params),
            "playbook.actionRunAgain" => self.run_outside_action_again(params),
            "playbookJob.list" => self.list_playbook_jobs(params),
            "workflowAssistant.get" => self.get_workflow_assistant(params),
            "request.list" => self.list_requests(params),
            "request.get" => self.get_request(params),
            "requestFlow.get" => self.get_request_flow(params),
            "agentRun.list" | "agentRun.get" => self.agent_runs(method, params, false),
            "agentWork.list" => self.list_agent_work(params),
            "playbook.evaluationHistory" => self.playbook_evaluation_history(params),
            "playbook.taskTimeline" => self.playbook_task_timeline(params),
            "routine.runtimeList" => self.list_tracker_runtime(params),
            _ => Err(CoreError::MethodNotFound),
        }
    }
}
