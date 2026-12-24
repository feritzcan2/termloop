use termloop_domain::SharedRunLimits;

use super::super::{CoreWriteAuthority, CurrentState, Store, StoreError};

pub(crate) fn limits_are_invalid(state: &CurrentState) -> bool {
    state
        .shared_run_limits
        .is_some_and(|limits| limits.problem().is_some())
}

impl Store {
    /// What an admin chose for every job of the server. `None` before that.
    pub fn shared_run_limits(&self) -> Option<&SharedRunLimits> {
        self.state.shared_run_limits.as_ref()
    }

    /// The same numbers again commit nothing.
    pub fn set_shared_run_limits(
        &mut self,
        _authority: &CoreWriteAuthority,
        limits: SharedRunLimits,
    ) -> Result<u64, StoreError> {
        if limits.problem().is_some() {
            return Err(StoreError::ConstraintViolation);
        }
        if self.state.shared_run_limits == Some(limits) {
            return Ok(self.state.revision);
        }
        let previous = self.state.clone();
        self.state.shared_run_limits = Some(limits);
        self.commit_or_restore(previous)
    }
}
