use termloop_domain::ProjectRunCache;

use super::super::{CoreWriteAuthority, CurrentState, Store, StoreError};

pub(crate) fn caches_are_invalid(state: &CurrentState) -> bool {
    state
        .project_run_caches
        .iter()
        .enumerate()
        .any(|(index, cache)| {
            !cache.is_valid()
                || !state
                    .projects
                    .iter()
                    .any(|project| project.id == cache.project_id)
                || state.project_run_caches[..index]
                    .iter()
                    .any(|earlier| earlier.project_id == cache.project_id)
        })
}

impl Store {
    pub fn project_run_caches(&self) -> &[ProjectRunCache] {
        &self.state.project_run_caches
    }

    /// Records how a Project's warm-up ended, and the cache its runs read
    /// from now on.
    pub fn record_project_run_cache(
        &mut self,
        _authority: &CoreWriteAuthority,
        cache: ProjectRunCache,
    ) -> Result<(), StoreError> {
        if !cache.is_valid()
            || !self
                .state
                .projects
                .iter()
                .any(|project| project.id == cache.project_id)
        {
            return Err(StoreError::ConstraintViolation);
        }
        let previous = self.state.clone();
        self.state
            .project_run_caches
            .retain(|saved| saved.project_id != cache.project_id);
        self.state.project_run_caches.push(cache);
        self.commit_or_restore(previous).map(|_| ())
    }
}
