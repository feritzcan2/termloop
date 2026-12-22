//! Which runs may execute commands, and the life of their containers in the
//! workspace pool. A step whose agent runs commands waits until it can have a
//! container; it is never checked without one, and nothing ever runs on the
//! server itself instead.

use std::sync::Arc;

use serde_json::Value;
use termloop_domain::{ProjectRunEnvironment, TeamAgentPermission};

use super::run_container::{
    CONTAINER_RUNTIME_UNAVAILABLE, ContainerRuntime, RunCommandRefusal, RunContainer,
};
use crate::{CoreError, CoreRuntime};

/// Containers of all Projects together, those being removed included.
pub const RUN_CONTAINERS_MAX: usize = 4;
/// What a run may take from its claim until its commands can start: the
/// checkout, CI, the container, and the copy, each with its own limit.
pub(super) const RUN_PREPARATION_ALLOWANCE_MS: u64 = 10 * 60 * 1_000;

/// The typed wait reason of a step whose agent runs commands in a Project
/// without an enabled run environment.
pub(crate) const RUN_ENVIRONMENT_MISSING: &str = "runEnvironmentMissing";
pub(crate) const RUN_IMAGE_MISSING: &str = "runImageMissing";
pub(crate) const RUN_CONTAINER_FAILED: &str = "runContainerFailed";
/// What an admin fixes with the Project's run environment.
const RUN_ENVIRONMENT_REASONS: [&str; 4] = [
    RUN_ENVIRONMENT_MISSING,
    CONTAINER_RUNTIME_UNAVAILABLE,
    RUN_IMAGE_MISSING,
    RUN_CONTAINER_FAILED,
];

/// A container whose run is over. Its workspace and its place among
/// [`RUN_CONTAINERS_MAX`] stay taken until it is gone.
pub struct EndedRunContainer {
    run_id: String,
    container: Arc<RunContainer>,
}

impl EndedRunContainer {
    pub(super) fn new(run_id: &str, container: Arc<RunContainer>) -> Self {
        // No further command starts, even before the removal runs.
        container.close();
        Self {
            run_id: run_id.to_owned(),
            container,
        }
    }

    /// Blocking: never call it under the core lock. False when the container
    /// may still exist.
    pub fn remove(&self) -> bool {
        self.container.remove() || self.container.has_ended_by_itself()
    }
}

impl CoreRuntime {
    /// Composes the server's container engine. Without it a step that needs
    /// commands waits.
    pub fn configure_run_containers(&mut self, runtime: Arc<ContainerRuntime>) {
        self.playbook_evaluation.workspaces.containers = Some(runtime);
    }

    pub fn run_containers(&self) -> Option<Arc<ContainerRuntime>> {
        self.playbook_evaluation.workspaces.containers.clone()
    }

    /// The run environment the claimed step's agent needs. `None` when that
    /// agent runs no commands; a typed wait reason when it does and the
    /// Project has no enabled one.
    pub(crate) fn run_requirement(
        &self,
        project_id: &str,
        assignment: &Value,
    ) -> Option<Result<ProjectRunEnvironment, &'static str>> {
        let agent_id = self.assigned_team_agent_id(project_id, assignment)?;
        self.effective_team_agents()
            .into_iter()
            .find(|agent| agent.id == agent_id)
            .filter(|agent| agent.permission == TeamAgentPermission::Run)?;
        Some(self.enabled_run_environment(project_id))
    }

    /// The Project's run environment, as far as it decides how commands run.
    pub(crate) fn enabled_run_environment(
        &self,
        project_id: &str,
    ) -> Result<ProjectRunEnvironment, &'static str> {
        self.store
            .project_run_environments()
            .iter()
            .find(|environment| environment.project_id == project_id && environment.enabled)
            .map(ProjectRunEnvironment::for_commands)
            .ok_or(RUN_ENVIRONMENT_MISSING)
    }

    /// The container of the run this token's agent works in, while that
    /// run may use it. The container is found through the caller's own check
    /// and Session, so nothing a caller says can name another run's.
    pub fn run_container_of(&self, token: &str) -> Result<Arc<RunContainer>, CoreError> {
        let refused = || CoreError::RunCommandRefused(RunCommandRefusal::NotAvailable);
        if let Ok(run) = self.authenticated_fixer_run(token) {
            return Ok(run.container.clone());
        }
        let evaluation = self
            .authenticated_playbook_evaluation(token)
            .map_err(|_| refused())?;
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
            Some(Ok(environment)) if environment == *container.environment() => Ok(container),
            _ => Err(refused()),
        }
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
