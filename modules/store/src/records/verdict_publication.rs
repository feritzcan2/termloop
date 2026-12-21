use termloop_domain::{IssueLinkProvider, PullRequestVerdictPublication};

use super::super::{CoreWriteAuthority, CurrentState, Store, StoreError};

impl Store {
    pub fn pull_request_verdict_publications(&self) -> &[PullRequestVerdictPublication] {
        &self.state.pull_request_verdict_publications
    }

    pub fn pull_request_verdict_publication(
        &self,
        task_id: &str,
    ) -> Option<&PullRequestVerdictPublication> {
        self.state
            .pull_request_verdict_publications
            .iter()
            .find(|publication| publication.task_id == task_id)
    }

    /// Replaces what is recorded as published for one pull-request Task. An
    /// unchanged record writes nothing; an empty one removes the row.
    pub fn record_pull_request_verdict_publication(
        &mut self,
        _authority: &CoreWriteAuthority,
        publication: PullRequestVerdictPublication,
    ) -> Result<u64, StoreError> {
        if !publication.is_valid() || !has_pull_request_link(&self.state, &publication.task_id) {
            return Err(StoreError::ConstraintViolation);
        }
        let index = self
            .state
            .pull_request_verdict_publications
            .iter()
            .position(|known| known.task_id == publication.task_id);
        match index {
            Some(index) if self.state.pull_request_verdict_publications[index] == publication => {
                return Ok(self.state.revision);
            }
            None if publication.is_empty() => return Ok(self.state.revision),
            _ => {}
        }
        let previous = self.state.clone();
        match index {
            Some(index) if publication.is_empty() => {
                self.state.pull_request_verdict_publications.remove(index);
            }
            Some(index) => self.state.pull_request_verdict_publications[index] = publication,
            None => self
                .state
                .pull_request_verdict_publications
                .push(publication),
        }
        self.commit_or_restore(previous)
    }
}

fn has_pull_request_link(state: &CurrentState, task_id: &str) -> bool {
    state
        .issue_links
        .iter()
        .any(|link| link.task_id == task_id && link.provider == IssueLinkProvider::PullRequest)
}

/// Every publication is valid, non-empty, unique per Task, and belongs to a
/// Task with a pull-request link.
pub(crate) fn publications_are_invalid(state: &CurrentState) -> bool {
    let publications = &state.pull_request_verdict_publications;
    publications.iter().enumerate().any(|(index, publication)| {
        !publication.is_valid()
            || publication.is_empty()
            || !has_pull_request_link(state, &publication.task_id)
            || publications[index + 1..]
                .iter()
                .any(|other| other.task_id == publication.task_id)
    })
}
