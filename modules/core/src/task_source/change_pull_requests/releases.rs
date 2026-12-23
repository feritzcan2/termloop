//! Open pull requests from one tracked branch to another, with the changes
//! they carry. Read only: they decide nothing here. A change is carried when
//! the commit it landed as is contained in the pull request's head, exactly
//! as its landing is decided once that pull request merges.

use termloop_providers::GitHubRepository;

use super::reads::{ChangePullRequestHost, ChangeReadCache, Reads};
use crate::task_source::TaskSourceFailure;
use crate::task_source::pull_request_landing::FollowedTaskChange;

/// Most open release pull requests one source shows.
pub(crate) const MAX_RELEASE_PULL_REQUESTS: usize = 10;
/// Most Tasks one of them lists.
pub(crate) const MAX_RELEASE_TASKS: usize = 200;

/// An open, trusted pull request between two tracked branches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ListedRelease {
    pub(crate) number: u64,
    pub(crate) title: String,
    pub(crate) url: String,
    pub(crate) from_branch: String,
    pub(crate) to_branch: String,
    pub(crate) head_oid: String,
    pub(crate) draft: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleasePullRequest {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub from_branch: String,
    pub to_branch: String,
    pub head_oid: String,
    pub draft: bool,
    pub task_ids: Vec<String>,
    /// False while some Task could not be asked about yet.
    pub complete: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReleasePullRequestObservation {
    pub releases: Vec<ReleasePullRequest>,
    pub failure: Option<TaskSourceFailure>,
}

/// Blocking: asks the host. Never call under the core lock.
pub(crate) fn observe_releases(
    host: &dyn ChangePullRequestHost,
    repository: &GitHubRepository,
    cache: &ChangeReadCache,
    listed: Vec<ListedRelease>,
    followed: &[FollowedTaskChange],
) -> ReleasePullRequestObservation {
    // Containment needs no patch id.
    let mut reads = Reads::new(host, repository, &|_| Ok(None), cache);
    let releases = listed
        .into_iter()
        .take(MAX_RELEASE_PULL_REQUESTS)
        .map(|listed| {
            let mut task_ids = Vec::new();
            let mut complete = true;
            for task in followed {
                let landed = |branch: &str| {
                    task.landings
                        .iter()
                        .find(|landing| landing.branch == branch)
                };
                let Some(landing) =
                    landed(&listed.from_branch).filter(|_| landed(&listed.to_branch).is_none())
                else {
                    continue;
                };
                if task_ids.len() >= MAX_RELEASE_TASKS {
                    complete = false;
                    break;
                }
                match reads.contains(&landing.commit_oid, &listed.head_oid) {
                    Ok(true) => task_ids.push(task.task_id.clone()),
                    Ok(false) => {}
                    Err(_) => complete = false,
                }
            }
            ReleasePullRequest {
                number: listed.number,
                title: listed.title,
                url: listed.url,
                from_branch: listed.from_branch,
                to_branch: listed.to_branch,
                head_oid: listed.head_oid,
                draft: listed.draft,
                task_ids,
                complete,
            }
        })
        .collect();
    ReleasePullRequestObservation {
        releases,
        failure: reads.failure.get(),
    }
}
