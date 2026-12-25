//! Which runs may execute commands, and the life of their containers in the
//! workspace pool. Where the Project has a run environment turned on, a step
//! whose agent runs commands waits until it can have a container; it is never
//! checked without one. Where it has none, the same agent decides by reading
//! only. Nothing ever runs on the server itself instead.

use std::sync::{Arc, OnceLock};

use serde_json::Value;
use termloop_domain::{
    PlaybookEvaluationOutcome, PlaybookFixerOutcome, ProjectRunEnvironment, RunPackage,
    TeamAgentPermission,
};

use crate::companion_integrations::tracker_runtime::StewardRoutineClaim;
use crate::session_launch::AgentMcpRole;
use crate::{CoreError, CoreRuntime};
use termloop_teams_containers::{
    CONTAINER_RUNTIME_UNAVAILABLE, ContainerRuntime, RUN_CACHE_MISSING, RUN_CONTAINER_FAILED,
    RUN_DISK_LIMIT, RUN_IMAGE_MISSING, RUN_NETWORK_UNAVAILABLE, RUN_PROXY_FAILED,
    RUN_PROXY_IMAGE_MISSING, RUN_WAITS_MAX, RunCommandRefusal, RunContainer,
};

/// What a run may take from its claim until its commands can start: the
/// checkout, CI, the container, and the copy, each with its own limit, and
/// what its setup commands may wait for memory.
pub(super) const RUN_PREPARATION_ALLOWANCE_MS: u64 =
    10 * 60 * 1_000 + RUN_WAITS_MAX.as_millis() as u64;

/// Why an agent that changes code waits in a Project without an enabled run
/// environment. An agent that answers a step reads only there instead.
pub(crate) const RUN_ENVIRONMENT_MISSING: &str = "runEnvironmentMissing";
const RUN_ENDED_OVER_DISK_LIMIT: &str =
    "The run used more disk than the Project's run environment allows and was stopped.";
/// What an admin fixes with the Project's run environment.
const RUN_ENVIRONMENT_REASONS: [&str; 8] = [
    CONTAINER_RUNTIME_UNAVAILABLE,
    RUN_IMAGE_MISSING,
    RUN_CONTAINER_FAILED,
    RUN_DISK_LIMIT,
    RUN_CACHE_MISSING,
    RUN_NETWORK_UNAVAILABLE,
    RUN_PROXY_IMAGE_MISSING,
    RUN_PROXY_FAILED,
];

/// A container whose run is over. Its workspace and its place among the
/// jobs that work at once stay taken until it is gone.
pub struct EndedRunContainer {
    run_id: String,
    container: Arc<RunContainer>,
    /// Packages that it had to download, asked before it goes.
    missing: OnceLock<Vec<RunPackage>>,
}

impl EndedRunContainer {
    pub(super) fn new(run_id: &str, container: Arc<RunContainer>) -> Self {
        // No further command starts, even before the removal runs.
        container.close();
        Self {
            run_id: run_id.to_owned(),
            container,
            missing: OnceLock::new(),
        }
    }

    /// Blocking: never call it under the core lock. False when the container
    /// may still exist.
    pub fn remove(&self) -> bool {
        self.missing
            .get_or_init(|| self.container.missing_packages());
        self.container.remove() || self.container.has_ended_by_itself()
    }
}

impl CoreRuntime {
    /// Composes the server's container engine. Without it a step that needs
    /// commands waits.
    pub fn configure_run_containers(&mut self, runtime: Arc<ContainerRuntime>) {
        self.playbook_evaluation.workspaces.journals = runtime.journals.clone();
        self.playbook_evaluation.workspaces.containers = Some(runtime);
    }

    pub fn run_containers(&self) -> Option<Arc<ContainerRuntime>> {
        self.playbook_evaluation.workspaces.containers.clone()
    }

    /// The run environment the claimed step's agent needs. `None` when that
    /// agent only reads: it runs no commands, or the Project has no enabled
    /// one. An enabled one that then fails is a typed wait, never `None`.
    pub(crate) fn run_requirement(
        &self,
        project_id: &str,
        assignment: &Value,
    ) -> Option<ProjectRunEnvironment> {
        let agent_id = self.assigned_team_agent_id(project_id, assignment)?;
        self.may_run_commands(agent_id)
            .then(|| self.enabled_run_environment(project_id).ok())
            .flatten()
    }

    fn may_run_commands(&self, team_agent_id: &str) -> bool {
        self.effective_team_agents()
            .iter()
            .any(|agent| agent.id == team_agent_id && agent.permission == TeamAgentPermission::Run)
    }

    /// Whether this Team agent may run commands but decides by reading alone in
    /// this Project, which has no run environment or has it turned off.
    pub(crate) fn only_reads_here(&self, project_id: &str, team_agent_id: &str) -> bool {
        self.enabled_run_environment(project_id).is_err() && self.may_run_commands(team_agent_id)
    }

    /// The Project's run environment, as far as it decides how commands run,
    /// when the Project is built and tested there.
    pub(crate) fn enabled_run_environment(
        &self,
        project_id: &str,
    ) -> Result<ProjectRunEnvironment, &'static str> {
        self.environment_for_changes(project_id)
            .ok()
            .filter(ProjectRunEnvironment::is_tried)
            .ok_or(RUN_ENVIRONMENT_MISSING)
    }

    /// The same for writing a change, for which the usual tools are enough:
    /// the company's own CI then says whether it builds.
    pub(crate) fn environment_for_changes(
        &self,
        project_id: &str,
    ) -> Result<ProjectRunEnvironment, &'static str> {
        self.saved_run_environment(project_id)
            .filter(|environment| environment.enabled)
            .map(|environment| self.with_run_limits(environment.for_commands()))
            .ok_or(RUN_ENVIRONMENT_MISSING)
    }

    /// The container of the run this token's agent works in, while that
    /// run may use it. The container is found through the caller's own check
    /// and Session, so nothing a caller says can name another run's.
    pub fn run_container_of(&mut self, token: &str) -> Result<Arc<RunContainer>, CoreError> {
        let refused = || CoreError::RunCommandRefused(RunCommandRefusal::NotAvailable);
        if let Ok(run) = self.authenticated_fixer_run(token) {
            return Ok(run.container.clone());
        }
        if let Ok(run) = self.authenticated_work_run(token) {
            return Ok(run.container.clone());
        }
        if let Some(container) = self.step_helper_container(token) {
            return Ok(container);
        }
        let evaluation = self
            .authenticated_playbook_evaluation(token)
            .map_err(|_| refused())?;
        self.only_show_moved_trial(&evaluation.capability.check_id);
        self.validate_playbook_evaluation(&evaluation, termloop_platform::current_epoch_ms())
            .map_err(|_| refused())?;
        let container = self
            .playbook_evaluation
            .workspaces
            .leases
            .get(&evaluation.capability.check_id)
            .filter(|lease| lease.session_id.as_deref() == Some(evaluation.session_id.as_str()))
            .and_then(|lease| lease.container.clone())
            .ok_or_else(refused)?;
        // An admin who takes the permission or the environment away stops the
        // commands of runs already under way.
        match self.run_requirement(&evaluation.capability.project_id, &evaluation.assignment) {
            Some(environment) if environment.lets_go_on(container.environment()) => Ok(container),
            _ => Err(refused()),
        }
    }

    /// Ends the caller's own run, whose container went over its disk budget.
    /// A step's check then waits with the typed reason and is tried again on
    /// the step's cadence, or once an admin saves the run environment; a
    /// fixer's attempt is over. The agent's Session is left to the sweep.
    pub fn end_run_over_disk_limit(&mut self, token: &str) {
        if let Ok(run) = self.authenticated_fixer_run(token) {
            // What was read for a submission may still be pushed, and that
            // submission then says how the run ended.
            let ended = run.container.is_over_disk_budget() && !run.container.changes_were_read();
            if ended {
                self.end_fixer_over_disk_limit(token);
            }
            return;
        }
        if self.end_work_over_disk_limit(token) || self.end_step_help_over_disk_limit(token) {
            return;
        }
        let Ok(evaluation) = self.authenticated_playbook_evaluation(token) else {
            return;
        };
        let check_id = evaluation.capability.check_id.clone();
        if !self
            .playbook_evaluation
            .workspaces
            .leases
            .get(&check_id)
            .and_then(|lease| lease.container.as_ref())
            .is_some_and(|container| container.is_over_disk_budget())
        {
            return;
        }
        let _ = self.interrupt_evaluation_record(
            &check_id,
            PlaybookEvaluationOutcome::Interrupted,
            RUN_ENDED_OVER_DISK_LIMIT,
        );
        let claim = StewardRoutineClaim {
            capability: Some(evaluation.capability),
            result: evaluation.assignment,
        };
        if self
            .defer_playbook_evaluation(&claim, RUN_DISK_LIMIT)
            .is_err()
            && let Some(capability) = &claim.capability
        {
            self.release_steward_routine_claim(capability);
        }
        self.playbook_evaluation.evaluations.remove(&check_id);
        self.mcp_authorizer.remove(&evaluation.session_id);
        self.pending_agent_forks.remove(&evaluation.session_id);
    }

    fn end_fixer_over_disk_limit(&mut self, token: &str) {
        let Ok(principal) = self.mcp_authorizer.authenticate(token) else {
            return;
        };
        let AgentMcpRole::PlaybookFixer { run_id } = principal.role() else {
            return;
        };
        self.playbook_fixer.runs.remove(run_id);
        let record = self
            .store
            .playbook_fixer_runs()
            .iter()
            .find(|run| run.id == *run_id && run.outcome == PlaybookFixerOutcome::InProgress)
            .cloned();
        if let Some(mut record) = record {
            record.finished_at_epoch_ms =
                Some(termloop_platform::current_epoch_ms().max(record.started_at_epoch_ms));
            record.outcome = PlaybookFixerOutcome::NothingPushed;
            record.reason = Some(RUN_ENDED_OVER_DISK_LIMIT.into());
            let _ = self
                .store
                .finish_playbook_fixer_run(&self.write_authority, record);
        }
        self.mcp_authorizer.remove(principal.session_id());
        self.pending_agent_forks.remove(principal.session_id());
    }

    /// Whether this check's run was given a container, for listing its tools.
    pub fn run_has_container(&self, check_id: &str) -> bool {
        self.playbook_evaluation
            .workspaces
            .leases
            .get(check_id)
            .is_some_and(|lease| lease.container.is_some())
    }

    /// The containers of runs that ended since the last call, to be removed
    /// outside the core lock and then settled.
    pub fn take_ended_run_containers(&mut self) -> Vec<EndedRunContainer> {
        std::mem::take(&mut self.playbook_evaluation.workspaces.ended_containers)
    }

    /// Frees the ended run's workspace once its container is gone, and brings
    /// waiting steps forward. One that may still exist is handed out again.
    pub fn settle_ended_run_container(&mut self, ended: EndedRunContainer, removed: bool) {
        if removed {
            let project_id = ended.container.environment().project_id.clone();
            let missing = ended.missing.into_inner().unwrap_or_default();
            self.note_missing_packages(&project_id, missing);
            self.note_wanted_build(&project_id, &ended.container);
            self.end_evaluation_workspace_lease(&ended.run_id);
        } else {
            self.playbook_evaluation
                .workspaces
                .ended_containers
                .push(ended);
        }
    }

    /// Asks the Project's steps that wait for a run environment again now.
    pub(crate) fn retry_steps_waiting_for_run_environment(&mut self, project_id: &str) {
        self.retry_waiting_evaluations(|reason, waiting_project| {
            waiting_project == project_id && RUN_ENVIRONMENT_REASONS.contains(&reason)
        });
    }
}

#[cfg(test)]
pub(crate) mod tests;
