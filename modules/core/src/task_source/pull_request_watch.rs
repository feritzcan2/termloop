//! Reading the pull requests of Tasks that stand past a watched step.
//!
//! This is one more question of the source's own refresh, asked in one
//! request for all its watched Tasks and only while there is one, so it has
//! that refresh's cadence, accounts, and rate-limit pauses. A pull request the
//! refresh did not see open has merged or closed, which ends its watch.

use std::collections::HashSet;

use termloop_providers::{GitHubRepository, MAX_WATCHED_PULL_REQUESTS, WatchedPullRequest};

use super::pull_request_landing::FollowedTaskChange;
use super::{TaskSourceConfiguration, TaskSourceFailure};
use crate::runtime::playbook_evaluation::review_feedback::PullRequestWatchSource;
use crate::{CoreError, CoreRuntime};

/// What one refresh read about its watched Tasks' pull requests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestWatchObservation {
    /// Before GitHub was asked, so a yes given meanwhile is not older than
    /// what this says.
    pub read_at_epoch_ms: u64,
    /// By Task.
    pub read: Vec<(String, WatchedPullRequest)>,
    /// Nothing was read; the next refresh asks again.
    pub failure: Option<TaskSourceFailure>,
}

/// Blocking: asks GitHub. Never call under the core lock. `None` when there
/// is nothing to ask. `rotation` picks which are asked when more wait than
/// one request takes.
pub(super) fn observe_watched(
    source: &dyn PullRequestWatchSource,
    repository: &GitHubRepository,
    watched: &[FollowedTaskChange],
    may_be_open: impl Fn(u64) -> bool,
    rotation: usize,
) -> Option<PullRequestWatchObservation> {
    let repository_name = format!("{}/{}", repository.owner, repository.name);
    let watched = watched
        .iter()
        .filter(|task| task.repository.eq_ignore_ascii_case(&repository_name))
        .filter(|task| may_be_open(task.number))
        .collect::<Vec<_>>();
    let mut numbers = watched
        .iter()
        .map(|task| task.number)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    if numbers.is_empty() {
        return None;
    }
    numbers.sort_unstable();
    if numbers.len() > MAX_WATCHED_PULL_REQUESTS {
        let windows = numbers.len().div_ceil(MAX_WATCHED_PULL_REQUESTS);
        numbers.rotate_left((rotation % windows) * MAX_WATCHED_PULL_REQUESTS);
        numbers.truncate(MAX_WATCHED_PULL_REQUESTS);
    }
    let read_at_epoch_ms = termloop_platform::current_epoch_ms();
    let (read, failure) = match source.watched_pull_requests(repository, &numbers) {
        Ok(read) => (read, None),
        Err(failure) => (
            Vec::new(),
            Some(super::pull_request::provider_failure(failure)),
        ),
    };
    Some(PullRequestWatchObservation {
        read_at_epoch_ms,
        read: watched
            .into_iter()
            .filter_map(|task| {
                let read = read.iter().find(|read| read.number == task.number)?;
                Some((task.task_id.clone(), read.clone()))
            })
            .collect(),
        failure,
    })
}

impl CoreRuntime {
    /// Of `followed`, the open Tasks whose pull request is watched.
    pub(super) fn watched_task_changes(
        &self,
        followed: &[FollowedTaskChange],
    ) -> Vec<FollowedTaskChange> {
        followed
            .iter()
            .filter(|task| !task.closed_unmerged && self.pull_request_is_watched(&task.task_id))
            .cloned()
            .collect()
    }

    /// Moves the Tasks whose watched yes no longer holds, revalidated against
    /// the Tasks the source still links.
    pub(super) fn apply_pull_request_watch(
        &mut self,
        source: &TaskSourceConfiguration,
        observation: PullRequestWatchObservation,
        now_epoch_ms: u64,
    ) -> Result<(), CoreError> {
        for (task_id, read) in &observation.read {
            let linked = self.store.issue_links().iter().any(|link| {
                link.task_id == *task_id
                    && link.source_id.as_deref() == Some(source.id.as_str())
                    && !link.pull_request_closed_unmerged
                    && link.external_id.as_deref() == Some(read.number.to_string().as_str())
            });
            if linked {
                self.apply_watched_pull_request(
                    task_id,
                    read,
                    observation.read_at_epoch_ms,
                    now_epoch_ms,
                )?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
