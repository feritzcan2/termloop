use termloop_domain::{
    CHANGE_PULL_REQUESTS_PER_TASK_MAX, TaskChangePullRequest,
    UNMATCHED_CHANGE_PULL_REQUESTS_PER_SOURCE_MAX, UnmatchedChangePullRequest,
};

use super::super::{CoreWriteAuthority, CurrentState, Store, StoreError};
use super::task_landing::has_pull_request_link;

/// What is now known about the later pull requests of changes. Applied in one
/// transaction; nothing new writes nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChangePullRequestUpdate {
    /// Each replaces the record of the same Task and pull request.
    pub pull_requests: Vec<TaskChangePullRequest>,
    /// `(source_id, all of its unmatched ones)`.
    pub unmatched: Option<(String, Vec<UnmatchedChangePullRequest>)>,
    /// `(task_id, pull request number)` of landings that were taken back.
    pub withdrawn_landings: Vec<(String, u64)>,
}

impl Store {
    pub fn task_change_pull_requests(&self) -> &[TaskChangePullRequest] {
        &self.state.task_change_pull_requests
    }

    pub fn unmatched_change_pull_requests(&self) -> &[UnmatchedChangePullRequest] {
        &self.state.unmatched_change_pull_requests
    }

    pub fn apply_change_pull_request_update(
        &mut self,
        _authority: &CoreWriteAuthority,
        update: ChangePullRequestUpdate,
    ) -> Result<u64, StoreError> {
        let previous = self.state.clone();
        for next in update.pull_requests {
            let records = &mut self.state.task_change_pull_requests;
            if let Some(known) = records
                .iter_mut()
                .find(|known| known.task_id == next.task_id && known.number == next.number)
            {
                *known = next;
                continue;
            }
            let of_task = |record: &TaskChangePullRequest| record.task_id == next.task_id;
            if records.iter().filter(|record| of_task(record)).count()
                >= CHANGE_PULL_REQUESTS_PER_TASK_MAX
            {
                // One that can no longer matter makes room, the oldest first.
                let Some(spent) = records
                    .iter()
                    .position(|record| of_task(record) && !record.is_live())
                else {
                    continue;
                };
                records.remove(spent);
            }
            records.push(next);
        }
        if let Some((source_id, unmatched)) = update.unmatched {
            let known = self
                .state
                .unmatched_change_pull_requests
                .iter()
                .filter(|record| record.source_id == source_id);
            if !known.eq(unmatched.iter()) {
                self.state
                    .unmatched_change_pull_requests
                    .retain(|record| record.source_id != source_id);
                self.state.unmatched_change_pull_requests.extend(unmatched);
            }
        }
        for (task_id, number) in update.withdrawn_landings {
            self.state.task_landings.retain(|landing| {
                landing.task_id != task_id || landing.pull_request_number != Some(number)
            });
        }
        if self.state.task_change_pull_requests == previous.task_change_pull_requests
            && self.state.unmatched_change_pull_requests == previous.unmatched_change_pull_requests
            && self.state.task_landings == previous.task_landings
        {
            return Ok(self.state.revision);
        }
        if change_pull_request_records_are_invalid(&self.state) {
            self.state = previous;
            return Err(StoreError::ConstraintViolation);
        }
        self.commit_or_restore(previous)
    }
}

/// Every record belongs to a Task with a pull request, once per number, and
/// every unmatched one to an existing source, within the bounds.
pub(crate) fn change_pull_request_records_are_invalid(state: &CurrentState) -> bool {
    let records = &state.task_change_pull_requests;
    let unmatched = &state.unmatched_change_pull_requests;
    records.iter().enumerate().any(|(index, record)| {
        !record.is_valid()
            || !has_pull_request_link(state, &record.task_id)
            || records[index + 1..]
                .iter()
                .any(|other| other.task_id == record.task_id && other.number == record.number)
            || records
                .iter()
                .filter(|other| other.task_id == record.task_id)
                .count()
                > CHANGE_PULL_REQUESTS_PER_TASK_MAX
    }) || unmatched.iter().any(|record| {
        !record.is_valid()
            || !state
                .task_source_configurations
                .iter()
                .any(|source| source.id == record.source_id)
            || unmatched
                .iter()
                .filter(|other| other.source_id == record.source_id)
                .count()
                > UNMATCHED_CHANGE_PULL_REQUESTS_PER_SOURCE_MAX
    })
}
