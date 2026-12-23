use termloop_domain::{
    PlaybookEvaluationOutcome, PlaybookEvaluationRecord, PlaybookPullRequestWatch,
    PlaybookRouteMove,
};

use super::super::{CoreWriteAuthority, CurrentState, Store, StoreError};

impl Store {
    pub fn playbook_pull_request_watch(&self, task_id: &str) -> Option<&PlaybookPullRequestWatch> {
        self.state
            .playbook_pull_request_watches
            .iter()
            .find(|watch| watch.task_id == task_id)
    }

    /// Records what the watch of one Task's pull request saw, and the exit it
    /// makes the Task take, in one commit: a fact is never handled without
    /// its move, nor moved for twice.
    pub fn record_playbook_pull_request_watch(
        &mut self,
        _authority: &CoreWriteAuthority,
        watch: PlaybookPullRequestWatch,
        route_move: Option<PlaybookRouteMove>,
        expected_revision: u64,
    ) -> Result<(), StoreError> {
        if expected_revision != self.state.revision {
            return Err(StoreError::RevisionConflict);
        }
        let mut next = self.state.clone();
        if let Some(route_move) = route_move {
            super::playbook_route::apply_route_move(&mut next, &watch.task_id, route_move)?;
        }
        next.playbook_pull_request_watches
            .retain(|known| known.task_id != watch.task_id);
        next.playbook_pull_request_watches.push(watch);
        if let Some(rule) = crate::validation::invalid_state_rule(&next) {
            return Err(StoreError::InvalidState { rule });
        }
        let previous = std::mem::replace(&mut self.state, next);
        self.commit_or_restore(previous)?;
        Ok(())
    }
}

/// Ties the yes a finished run gave to what was read for that run.
pub(super) fn note_yes(state: &mut CurrentState, record: &PlaybookEvaluationRecord) {
    let (PlaybookEvaluationOutcome::Passed, Some(yes_at)) =
        (record.outcome, record.finished_at_epoch_ms)
    else {
        return;
    };
    if let Some(watch) = state
        .playbook_pull_request_watches
        .iter_mut()
        .find(|watch| watch.task_id == record.task_id)
    {
        watch.note_yes(&record.milestone_id, &record.id, yes_at);
    }
}

/// Every watch belongs to an existing Task and is that Task's only one.
pub(crate) fn watches_are_invalid(state: &CurrentState) -> bool {
    let watches = &state.playbook_pull_request_watches;
    watches.iter().enumerate().any(|(index, watch)| {
        !watch.is_valid()
            || !state.tasks.iter().any(|task| task.id == watch.task_id)
            || watches[index + 1..]
                .iter()
                .any(|other| other.task_id == watch.task_id)
    })
}
