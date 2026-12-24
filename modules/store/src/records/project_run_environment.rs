use termloop_domain::ProjectRunEnvironment;

use super::super::{CoreWriteAuthority, CurrentState, Store, StoreError};

pub(crate) fn environments_are_invalid(state: &CurrentState) -> bool {
    state
        .project_run_environments
        .iter()
        .enumerate()
        .any(|(index, environment)| {
            !environment.is_valid()
                || !state
                    .projects
                    .iter()
                    .any(|project| project.id == environment.project_id)
                || state.project_run_environments[..index]
                    .iter()
                    .any(|earlier| earlier.project_id == environment.project_id)
        })
}

impl Store {
    pub fn project_run_environments(&self) -> &[ProjectRunEnvironment] {
        &self.state.project_run_environments
    }

    /// Replaces the Project's run environment; one without a cache forgets the
    /// Project's cache with it. An unchanged one commits nothing. Returns the
    /// state revision.
    pub fn set_project_run_environment(
        &mut self,
        _authority: &CoreWriteAuthority,
        environment: ProjectRunEnvironment,
        expected_revision: u64,
    ) -> Result<u64, StoreError> {
        if expected_revision != self.state.revision {
            return Err(StoreError::RevisionConflict);
        }
        if !environment.is_valid()
            || !self
                .state
                .projects
                .iter()
                .any(|project| project.id == environment.project_id)
        {
            return Err(StoreError::ConstraintViolation);
        }
        let previous = self.state.clone();
        if !environment.has_cache() {
            self.state
                .project_run_caches
                .retain(|cache| cache.project_id != environment.project_id);
        }
        match self
            .state
            .project_run_environments
            .iter_mut()
            .find(|saved| saved.project_id == environment.project_id)
        {
            Some(saved) if *saved == environment => return Ok(self.state.revision),
            Some(saved) => *saved = environment,
            None => self.state.project_run_environments.push(environment),
        }
        self.state.runs_know_the_internet = true;
        self.commit_or_restore(previous)
    }
}
