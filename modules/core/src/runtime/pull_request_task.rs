//! A Task imported by a GitHub pull-request Task Source: its import link, the
//! head commit that source last observed, and whether its Project runs
//! Playbook automation for it without a Steward.
//!
//! A pull-request link exists only as the import record of a pull-request
//! source (the store refuses any other), and that source imports only pull
//! requests that passed its same-repository and trusted-author filter. So
//! the link is the proof that a Task came through that filter.

use termloop_domain::{IssueLink, IssueLinkProvider, TaskSourceProvider};

use crate::CoreRuntime;

impl CoreRuntime {
    /// Whether this Project has an enabled GitHub pull-request Task Source.
    pub(crate) fn project_has_enabled_pull_request_source(&self, project_id: &str) -> bool {
        self.store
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
}

/// The first seven characters of a commit ID, as people read it.
pub(crate) fn short_commit_oid(oid: &str) -> &str {
    oid.get(..7).unwrap_or(oid)
}
