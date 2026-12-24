//! A Task imported by a GitHub pull-request Task Source: its import link, the
//! head commit last known for it, and whether its Project runs
//! Playbook automation for it without a Steward.
//!
//! A pull-request link exists only as the import record of a pull-request
//! source (the store refuses any other), and that source imports only pull
//! requests that passed its same-repository and trusted-author filter. So
//! the link is the proof that a Task came through that filter.

use termloop_domain::{IssueLink, IssueLinkProvider, TaskSourceProvider};
use termloop_store::TaskSourceRemoteUpdate;

use crate::{CoreError, CoreRuntime, store_error};

impl CoreRuntime {
    /// Whether this Project has an enabled GitHub pull-request Task Source.
    /// A Desktop daemon follows none.
    pub(crate) fn project_has_enabled_pull_request_source(&self, project_id: &str) -> bool {
        self.is_teams()
            && self
                .store
                .task_source_configurations()
                .iter()
                .any(|source| {
                    source.project_id == project_id
                        && source.enabled
                        && source.provider == TaskSourceProvider::GithubPullRequests
                })
    }

    /// The import link of a Task that an enabled pull-request source of the
    /// Task's own Project imported.
    pub(crate) fn enabled_pull_request_import_link(&self, task_id: &str) -> Option<&IssueLink> {
        let task = self.store.tasks().iter().find(|task| task.id == task_id)?;
        self.store.issue_links().iter().find(|link| {
            link.task_id == task_id
                && link.provider == IssueLinkProvider::PullRequest
                && link.source_id.as_deref().is_some_and(|source_id| {
                    self.store
                        .task_source_configurations()
                        .iter()
                        .any(|source| {
                            source.id == source_id
                                && source.project_id == task.project_id
                                && source.enabled
                                && source.provider == TaskSourceProvider::GithubPullRequests
                        })
                })
        })
    }

    /// The head commit last observed for the pull request this Task was
    /// imported from. `None` for every other Task, and while unknown.
    pub(crate) fn pull_request_task_head_oid(&self, task_id: &str) -> Option<&str> {
        self.store
            .issue_links()
            .iter()
            .find(|link| link.task_id == task_id && link.provider == IssueLinkProvider::PullRequest)
            .and_then(|link| link.head_oid.as_deref())
    }

    /// Moves each named Task to the head commit its own pull request is now
    /// known to have, and releases the verdicts given for another one, as a
    /// refresh that observes a new commit does. Title and brief stay as they
    /// are; a Task without a pull request, or already there, is left alone.
    pub(crate) fn move_pull_request_task_heads(
        &mut self,
        heads: Vec<(String, String)>,
        now_epoch_ms: u64,
    ) -> Result<(), CoreError> {
        let updates = heads
            .into_iter()
            .filter_map(|(task_id, head_oid)| {
                let link = self.store.issue_links().iter().find(|link| {
                    link.task_id == task_id && link.provider == IssueLinkProvider::PullRequest
                })?;
                if link.head_oid.as_deref() == Some(head_oid.as_str()) {
                    return None;
                }
                let task = self.store.tasks().iter().find(|task| task.id == task_id)?;
                Some(TaskSourceRemoteUpdate {
                    task_id,
                    title: task.title.clone(),
                    brief: task.brief.clone(),
                    external_updated_at: link.external_updated_at.clone()?,
                    head_oid: Some(head_oid),
                })
            })
            .collect::<Vec<_>>();
        if updates.is_empty() {
            return Ok(());
        }
        let task_ids = updates
            .iter()
            .map(|update| update.task_id.clone())
            .collect::<Vec<_>>();
        self.store
            .apply_task_source_remote_updates(&self.write_authority, updates, now_epoch_ms)
            .map_err(store_error)?;
        self.release_superseded_head_verdicts(&task_ids, now_epoch_ms)
    }
}

/// The first seven characters of a commit ID, as people read it.
pub(crate) fn short_commit_oid(oid: &str) -> &str {
    oid.get(..7).unwrap_or(oid)
}
