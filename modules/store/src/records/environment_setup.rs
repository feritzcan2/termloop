use termloop_domain::{
    EnvironmentSetup, EnvironmentSetupState, PastAgentRun, ProjectRunCache, ProjectRunEnvironment,
};

use super::super::{CoreWriteAuthority, CurrentState, Store, StoreError};

pub(crate) fn setups_are_invalid(state: &CurrentState) -> bool {
    state
        .environment_setups
        .iter()
        .enumerate()
        .any(|(index, setup)| {
            !setup.is_valid()
                || !state
                    .projects
                    .iter()
                    .any(|project| project.id == setup.project_id)
                || state.environment_setups[..index]
                    .iter()
                    .any(|earlier| earlier.project_id == setup.project_id)
        })
}

impl Store {
    pub fn environment_setups(&self) -> &[EnvironmentSetup] {
        &self.state.environment_setups
    }

    /// The newest one of each Project that had one.
    pub fn environment_setup(&self, project_id: &str) -> Option<&EnvironmentSetup> {
        self.state
            .environment_setups
            .iter()
            .find(|setup| setup.project_id == project_id)
    }

    /// Records a setup, and in the same commit the environment and the cache
    /// it made: neither is there without the other.
    pub fn keep_environment_setup(
        &mut self,
        _authority: &CoreWriteAuthority,
        setup: EnvironmentSetup,
        made: Option<(ProjectRunEnvironment, Option<ProjectRunCache>)>,
    ) -> Result<(), StoreError> {
        let project_id = setup.project_id.clone();
        let previous = self.state.clone();
        if let Some((environment, cache)) = made {
            if environment.project_id != project_id
                || setup.state != EnvironmentSetupState::Succeeded
                || cache
                    .as_ref()
                    .is_some_and(|cache| cache.project_id != project_id)
            {
                return Err(StoreError::ConstraintViolation);
            }
            self.state
                .project_run_environments
                .retain(|saved| saved.project_id != project_id);
            self.state.project_run_environments.push(environment);
            self.state.runs_know_the_internet = true;
            self.state
                .project_run_caches
                .retain(|saved| saved.project_id != project_id);
            self.state.project_run_caches.extend(cache);
        }
        // An agent's run stays findable after the setup it belonged to.
        let left = self.state.environment_setups.iter().find(|saved| {
            saved.project_id == project_id
                && saved.agent_run.as_ref().is_some_and(|run| {
                    setup.agent_run.as_ref().map(|next| &next.id) != Some(&run.id)
                })
        });
        if let Some(left) = left.cloned() {
            self.state.pending_runs.past_run(PastAgentRun::Setup(left));
        }
        self.state
            .environment_setups
            .retain(|saved| saved.project_id != project_id);
        self.state.environment_setups.push(setup);
        if setups_are_invalid(&self.state)
            || super::project_run_environment::environments_are_invalid(&self.state)
            || super::project_run_cache::caches_are_invalid(&self.state)
        {
            self.state = previous;
            return Err(StoreError::ConstraintViolation);
        }
        self.commit_or_restore(previous).map(|_| ())
    }

    /// What an earlier daemon was at is over, and turned nothing on.
    pub fn interrupt_environment_setups_on_restart(
        &mut self,
        _authority: &CoreWriteAuthority,
        now: u64,
    ) -> Result<(), StoreError> {
        let previous = self.state.clone();
        let mut changed = false;
        for setup in &mut self.state.environment_setups {
            if setup.state == EnvironmentSetupState::Running {
                setup.state = EnvironmentSetupState::Interrupted;
                setup.finished_at_epoch_ms = Some(now.max(setup.started_at_epoch_ms));
                changed = true;
            }
        }
        if !changed {
            return Ok(());
        }
        self.commit_or_restore(previous).map(|_| ())
    }
}
