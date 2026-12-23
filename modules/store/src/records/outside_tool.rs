use termloop_domain::OutsideToolSettings;

use super::super::{CoreWriteAuthority, Store, StoreError};

impl Store {
    pub fn outside_tools(&self) -> &OutsideToolSettings {
        &self.state.outside_tools
    }

    /// Replaces the outside tools agent actions may use. The same list
    /// commits nothing. Returns the list's revision.
    pub fn allow_outside_tools(
        &mut self,
        _authority: &CoreWriteAuthority,
        mut allowed: Vec<String>,
        expected_revision: u64,
    ) -> Result<u64, StoreError> {
        if self.state.outside_tools.revision != expected_revision {
            return Err(StoreError::RevisionConflict);
        }
        allowed.sort();
        if allowed == self.state.outside_tools.allowed {
            return Ok(expected_revision);
        }
        let next = OutsideToolSettings {
            revision: expected_revision
                .checked_add(1)
                .ok_or(StoreError::ConstraintViolation)?,
            allowed,
        };
        if !next.is_valid() {
            return Err(StoreError::ConstraintViolation);
        }
        let previous = self.state.clone();
        self.state.outside_tools = next;
        self.commit_or_restore(previous)?;
        Ok(self.state.outside_tools.revision)
    }
}
