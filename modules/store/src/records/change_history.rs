use termloop_domain::{ChangeHistory, ChangePathWatch, ProjectChangeHistory};

use super::super::{CoreWriteAuthority, CurrentState, Store, StoreError};

/// Every record is valid, belongs to an existing Project, and is that
/// Project's only one.
pub(crate) fn histories_are_invalid(state: &CurrentState) -> bool {
    let records = &state.project_change_histories;
    records.iter().enumerate().any(|(index, known)| {
        !known.is_valid()
            || !state
                .projects
                .iter()
                .any(|project| project.id == known.project_id)
            || records[index + 1..]
                .iter()
                .any(|other| other.project_id == known.project_id)
    })
}

impl Store {
    pub fn project_change_history(&self, project_id: &str) -> Option<&ProjectChangeHistory> {
        self.state
            .project_change_histories
            .iter()
            .find(|known| known.project_id == project_id)
    }

    /// Replaces what was counted before. The path is watched anew from then.
    pub fn put_change_history(
        &mut self,
        _authority: &CoreWriteAuthority,
        project_id: &str,
        history: ChangeHistory,
    ) -> Result<(), StoreError> {
        let counted_at = history.counted_at_epoch_ms;
        self.change_history_record(project_id, |record| {
            record.history = Some(history);
            if let Some(watch) = &mut record.watch {
                watch.since_epoch_ms = counted_at;
            }
        })
    }

    pub fn put_change_path_watch(
        &mut self,
        _authority: &CoreWriteAuthority,
        project_id: &str,
        watch: Option<ChangePathWatch>,
    ) -> Result<(), StoreError> {
        self.change_history_record(project_id, |record| record.watch = watch)
    }

    fn change_history_record(
        &mut self,
        project_id: &str,
        change: impl FnOnce(&mut ProjectChangeHistory),
    ) -> Result<(), StoreError> {
        let mut next = self
            .project_change_history(project_id)
            .cloned()
            .unwrap_or_else(|| ProjectChangeHistory {
                project_id: project_id.to_owned(),
                history: None,
                watch: None,
            });
        change(&mut next);
        if !next.is_valid()
            || !self
                .state
                .projects
                .iter()
                .any(|project| project.id == project_id)
        {
            return Err(StoreError::ConstraintViolation);
        }
        if self.project_change_history(project_id) == Some(&next) {
            return Ok(());
        }
        let previous = self.state.clone();
        self.state
            .project_change_histories
            .retain(|known| known.project_id != project_id);
        self.state.project_change_histories.push(next);
        self.commit_or_restore(previous).map(|_| ())
    }
}
