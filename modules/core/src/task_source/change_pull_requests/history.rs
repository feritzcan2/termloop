//! Counts how a repository's changes really got from one long-lived branch
//! to the next in the last 90 days, so nobody has to know it.
//!
//! What merged and what a pull request is made of come from GitHub; whether
//! a commit is on a branch, and every diff, come from the Project's own clone
//! after its branches were fetched into private refs. A change is recognised
//! by the same evidence a refresh uses. Blocking and bounded: it never runs
//! under the core lock, and what it could not read is a typed failure or
//! `truncated`, never a number.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use termloop_domain::{
    CHANGE_HISTORY_BRANCHES_MAX, CHANGE_HISTORY_DAYS, ChangeHistory, ChangeHistoryBranch,
    ChangeHistoryFailure as Failure,
};
use termloop_gitio::{BranchLanding, GitError, GitRefName, GitRunner, ObjectId, PrivateFetch};
use termloop_providers::{
    ChangeDiffOf, ChangePullRequestFacts, CommitComparison, GitHubAppConnection, GitHubAppFailure,
    GitHubClient, GitHubRepository, MergedPullRequest, MergedPullRequestList, ProviderFailure,
    TrackedBranchMerges, parse_github_remote,
};

use super::reads::{ChangePullRequestHost, ChangeReadCache, Reads};
use crate::companion_integrations::GitHostProjectionReason;
use crate::companion_integrations::repository_pull_requests::observe_project_github_repository;
use crate::github_app::git_access::{is_refused, read_credential};
use crate::task_source::TaskSourceFailure;
use crate::task_source::pull_request_landing::PullRequestLandingHost;
use crate::{CoreError, CoreRuntime};

mod hop;
#[cfg(test)]
mod tests;

const DAY_MS: u64 = 24 * 60 * 60 * 1_000;
/// A change that came onto the later branch when the count begins was on the
/// earlier one before: that much more is read, and not counted.
const LEAD_MS: u64 = 30 * DAY_MS;
/// All of one count.
const COUNT_DEADLINE: Duration = Duration::from_secs(5 * 60);
const REMOTE_READ_DEADLINE: Duration = Duration::from_millis(2_500);
const PROVIDER_DEADLINE: Duration = Duration::from_secs(8);
/// Of 50 merged pull requests each, per branch.
const MAX_LIST_PAGES: usize = 4;
/// Facts requests: enough for every listed pull request of every branch.
const MAX_FACTS_REQUESTS: usize = 200;
const MAX_LANDINGS: usize = 3_000;

/// The usual names of long-lived branches, in the order changes travel. Only
/// looked at when the Project follows a single branch.
const USUAL_BRANCHES: [&[&str]; 4] = [
    &["development", "develop", "dev"],
    &["staging", "stage", "test"],
    &["main", "master"],
    &["production", "prod"],
];

/// What GitHub is asked; tests use a fake.
trait HistoryHost {
    fn merged(
        &self,
        repository: &GitHubRepository,
        base_branch: &str,
        since_epoch_ms: u64,
    ) -> Result<MergedPullRequestList, ProviderFailure>;

    fn facts(
        &self,
        repository: &GitHubRepository,
        numbers: &[u64],
    ) -> Result<Vec<Option<ChangePullRequestFacts>>, ProviderFailure>;
}

impl HistoryHost for GitHubClient {
    fn merged(
        &self,
        repository: &GitHubRepository,
        base_branch: &str,
        since_epoch_ms: u64,
    ) -> Result<MergedPullRequestList, ProviderFailure> {
        self.list_merged_pull_requests(
            repository,
            base_branch,
            since_epoch_ms,
            MAX_LIST_PAGES,
            PROVIDER_DEADLINE,
        )
    }

    fn facts(
        &self,
        repository: &GitHubRepository,
        numbers: &[u64],
    ) -> Result<Vec<Option<ChangePullRequestFacts>>, ProviderFailure> {
        self.change_pull_request_facts(repository, numbers, PROVIDER_DEADLINE)
    }
}

/// One count, planned under the core lock.
#[derive(Clone)]
pub struct ChangeHistoryCount {
    project_id: String,
    project_folder: PathBuf,
    tracked_branches: Vec<String>,
    github: Option<GitHubClient>,
}

impl CoreRuntime {
    pub(crate) fn plan_change_history(
        &self,
        project_id: &str,
        tracked_branches: Vec<String>,
    ) -> Result<ChangeHistoryCount, CoreError> {
        let project = self
            .store
            .projects()
            .iter()
            .find(|project| project.id == project_id)
            .ok_or(CoreError::NotFound)?;
        Ok(ChangeHistoryCount {
            project_id: project_id.to_owned(),
            project_folder: PathBuf::from(&project.folder_path),
            tracked_branches,
            github: self.github_client.clone(),
        })
    }
}

impl ChangeHistoryCount {
    /// Blocking: runs Git and asks GitHub, for minutes at most. Never call
    /// under the core lock.
    pub fn count(&self) -> Result<ChangeHistory, Failure> {
        if self.tracked_branches.is_empty() {
            return Err(Failure::NoBranches);
        }
        let repository = observe_project_github_repository(&self.project_folder).map_err(
            |reason| match reason {
                GitHostProjectionReason::NoRemote
                | GitHostProjectionReason::MalformedRemote
                | GitHostProjectionReason::UnsupportedHost => Failure::NotOnGithub,
                GitHostProjectionReason::Timeout => Failure::TimedOut,
                _ => Failure::RepositoryUnavailable,
            },
        )?;
        let github = self.github.as_ref().ok_or(Failure::GithubUnavailable)?;
        let runner = GitRunner::discover()
            .and_then(|runner| runner.with_absolute_timeout(COUNT_DEADLINE))
            .map_err(git_failure)?;
        let branches = self.fetch_branches(&runner, Some(github.app()), &repository)?;
        Counting {
            host: github,
            repository: &repository,
            runner: &runner,
            folder: &self.project_folder,
            now: termloop_platform::current_epoch_ms(),
        }
        .count(branches, self.tracked_branches.len())
    }

    fn fetch_branches(
        &self,
        runner: &GitRunner,
        github: Option<&GitHubAppConnection>,
        repository: &GitHubRepository,
    ) -> Result<Vec<Branch>, Failure> {
        let mut remotes = runner
            .observe_remotes_with_timeout(&self.project_folder, REMOTE_READ_DEADLINE)
            .map_err(git_failure)?;
        remotes.sort_by_key(|remote| remote.name != b"origin");
        let remote = remotes
            .into_iter()
            .find(|remote| {
                remote.fetch_urls.iter().any(|url| {
                    parse_github_remote(url).is_ok_and(|found| found.same_as(repository))
                })
            })
            .ok_or(Failure::NotOnGithub)?;
        let credential = read_credential(github, repository).map_err(|failure| match failure {
            GitHubAppFailure::TokenRejected
            | GitHubAppFailure::TokenRefused
            | GitHubAppFailure::Refused
            | GitHubAppFailure::Unauthorized => Failure::AccessRefused,
            _ => Failure::GithubUnavailable,
        })?;
        let fetching = runner.clone().with_read_credential(credential);
        let mut found = Vec::new();
        for (index, (name, tracked)) in wanted_branches(&self.tracked_branches)
            .into_iter()
            .enumerate()
        {
            let private = GitRefName::from_bytes(
                format!("refs/termloop/history/{}/{index}", self.project_id).into_bytes(),
            )
            .map_err(git_failure)?;
            let fetched = PrivateFetch::branch(&name, private.clone()).and_then(|fetch| {
                fetching.fetch_private_refs(&self.project_folder, &remote.name, &[fetch])
            });
            match fetched {
                Ok(()) => {}
                Err(GitError::RemoteRefMissing) if !tracked => continue,
                Err(error) if is_refused(&fetching, &error) => return Err(Failure::AccessRefused),
                Err(error) => return Err(git_failure(error)),
            }
            let tip = runner
                .resolve_ref(&self.project_folder, &private)
                .map_err(git_failure)?
                .ok_or(Failure::BranchMissing)?;
            found.push(Branch { name, tracked, tip });
        }
        Ok(found)
    }
}

/// The branches to look at, in the order changes travel, and whether the
/// Project follows each.
fn wanted_branches(tracked: &[String]) -> Vec<(String, bool)> {
    let [only] = tracked else {
        return tracked
            .iter()
            .take(CHANGE_HISTORY_BRANCHES_MAX)
            .map(|name| (name.clone(), true))
            .collect();
    };
    // A branch with a name of its own stands between the usual first and
    // last ones.
    let place = USUAL_BRANCHES
        .iter()
        .position(|names| names.contains(&only.as_str()))
        .unwrap_or(1);
    USUAL_BRANCHES
        .iter()
        .enumerate()
        .flat_map(|(at, names)| {
            if at == place {
                vec![(only.clone(), true)]
            } else {
                names
                    .iter()
                    .map(|name| ((*name).to_owned(), false))
                    .collect()
            }
        })
        .collect()
}

fn git_failure(error: GitError) -> Failure {
    match error {
        GitError::RemoteRefMissing => Failure::BranchMissing,
        GitError::RemoteUnavailable => Failure::GithubUnavailable,
        GitError::RemoteRepositoryNotFound => Failure::AccessRefused,
        GitError::Timeout { .. } => Failure::TimedOut,
        GitError::NotRepository
        | GitError::GitUnavailable
        | GitError::UnsupportedVersion { .. }
        | GitError::PermissionDenied { .. } => Failure::RepositoryUnavailable,
        _ => Failure::Failed,
    }
}

fn provider_failure(failure: ProviderFailure) -> Failure {
    match failure {
        ProviderFailure::Unauthorized => Failure::AccessRefused,
        ProviderFailure::RateLimited => Failure::RateLimited,
        ProviderFailure::Timeout => Failure::TimedOut,
        ProviderFailure::OutputLimit | ProviderFailure::MalformedResponse => Failure::Failed,
        ProviderFailure::ProviderUnavailable
        | ProviderFailure::Offline
        | ProviderFailure::ProviderFailure => Failure::GithubUnavailable,
    }
}

/// A branch whose tip is held in the clone.
struct Branch {
    name: String,
    tracked: bool,
    tip: ObjectId,
}

struct BranchRead {
    name: String,
    tracked: bool,
    tip: String,
    /// Oldest first.
    landings: Vec<BranchLanding>,
    /// What landed before the first of them is not known.
    landings_truncated: bool,
    /// Oldest first.
    merged: Vec<MergedPullRequest>,
}

struct Counting<'a> {
    host: &'a dyn HistoryHost,
    repository: &'a GitHubRepository,
    runner: &'a GitRunner,
    folder: &'a Path,
    now: u64,
}

impl Counting<'_> {
    fn count(&self, branches: Vec<Branch>, tracked: usize) -> Result<ChangeHistory, Failure> {
        let mut since = self.now.saturating_sub(CHANGE_HISTORY_DAYS * DAY_MS);
        let read_since = since.saturating_sub(LEAD_MS);
        let mut truncated = tracked > CHANGE_HISTORY_BRANCHES_MAX;
        let mut read = Vec::new();
        let mut places = HashSet::new();
        for branch in branches {
            let log = self
                .runner
                .branch_landings(self.folder, &branch.tip, read_since, MAX_LANDINGS)
                .map_err(git_failure)?;
            // A branch nobody follows and nothing reached is not in use. Of
            // several with one meaning, the first in use counts.
            let place = USUAL_BRANCHES
                .iter()
                .position(|names| names.contains(&branch.name.as_str()));
            if !branch.tracked && (log.landings.is_empty() || !places.insert(place)) {
                continue;
            }
            let list = self
                .host
                .merged(self.repository, &branch.name, read_since)
                .map_err(provider_failure)?;
            truncated |= list.truncated || log.truncated;
            // The count begins where everything was read, after some lead.
            let mut begin_after = |known_since: u64| {
                let lead = LEAD_MS.min(self.now.saturating_sub(known_since) / 3);
                since = since.max(known_since + lead).min(self.now);
            };
            if list.read_since_epoch_ms > read_since {
                begin_after(list.read_since_epoch_ms);
            }
            if log.landings.len() == MAX_LANDINGS
                && log.truncated
                && let Some(oldest) = log.landings.last()
            {
                begin_after(oldest.committed_at_epoch_ms);
            }
            read.push(BranchRead {
                name: branch.name,
                tracked: branch.tracked,
                tip: branch.tip.as_hex().to_owned(),
                landings: log.landings.into_iter().rev().collect(),
                landings_truncated: log.truncated,
                merged: list.merged.into_iter().rev().collect(),
            });
        }
        let host = CloneHost {
            counting: self,
            landed: RefCell::default(),
            failure: Cell::new(None),
        };
        let cache = ChangeReadCache::default();
        let patch_id = |diff| {
            self.runner
                .stable_patch_id(self.folder, diff)
                .map_err(|error| host.failed(error))
        };
        let mut reads = Reads::new(&host, self.repository, &patch_id, &cache)
            .with_budget(MAX_FACTS_REQUESTS, COUNT_DEADLINE);
        let names = read
            .iter()
            .map(|branch| branch.name.clone())
            .collect::<Vec<_>>();
        let mut hops = Vec::new();
        for pair in read.windows(2) {
            let counted = hop::Hop {
                from: &pair[0],
                to: &pair[1],
                branches: &names,
                repository: self.repository,
                since,
                now: self.now,
                landed: &host.landed,
            }
            .count(&mut reads);
            let (hop, incomplete) = counted.map_err(|_| {
                host.failure
                    .get()
                    .unwrap_or_else(|| match reads.failure.get() {
                        Some(TaskSourceFailure::CredentialsInvalid) => Failure::AccessRefused,
                        Some(TaskSourceFailure::RateLimited) => Failure::RateLimited,
                        Some(TaskSourceFailure::ProviderUnavailable) => Failure::GithubUnavailable,
                        Some(_) => Failure::Failed,
                        None => Failure::TimedOut,
                    })
            })?;
            truncated |= incomplete;
            hops.push(hop);
        }
        Ok(ChangeHistory {
            counted_at_epoch_ms: self.now,
            since_epoch_ms: since,
            truncated,
            branches: read
                .iter()
                .map(|branch| ChangeHistoryBranch {
                    name: branch.name.clone(),
                    tracked: branch.tracked,
                    merged_pull_requests: branch
                        .merged
                        .iter()
                        .filter(|merged| merged.merged_at_epoch_ms >= since)
                        .count() as u64,
                })
                .collect(),
            hops,
        })
    }
}

/// GitHub's facts, with every diff and every question about ancestry answered
/// by the clone: the branches are there, and it costs GitHub nothing.
struct CloneHost<'a> {
    counting: &'a Counting<'a>,
    /// By pull request: its merge result, and how many commits that is.
    landed: RefCell<HashMap<u64, (String, usize)>>,
    failure: Cell<Option<Failure>>,
}

impl CloneHost<'_> {
    fn failed(&self, error: GitError) -> ProviderFailure {
        self.failure.set(Some(git_failure(error)));
        ProviderFailure::ProviderUnavailable
    }

    fn landing(&self, of: &ChangeDiffOf) -> Result<Option<Vec<u8>>, GitError> {
        let Counting { runner, folder, .. } = self.counting;
        let object = |oid: &str| ObjectId::from_hex(oid.as_bytes().to_vec());
        match of {
            ChangeDiffOf::Commit(oid) => runner.landing_diff(folder, None, &object(oid)?),
            ChangeDiffOf::PullRequest(number) => {
                let landed = self.landed.borrow().get(number).cloned();
                let Some((merge, commits)) = landed else {
                    return Ok(None);
                };
                let merge = object(&merge)?;
                let mut base = merge.clone();
                for _ in 0..commits {
                    match runner.first_parent(folder, &base)? {
                        Some(parent) => base = parent,
                        None => return Ok(None),
                    }
                }
                runner.landing_diff(folder, Some(&base), &merge)
            }
        }
    }
}

impl PullRequestLandingHost for CloneHost<'_> {
    fn merges(
        &self,
        _repository: &GitHubRepository,
        _base_branches: &[String],
        _numbers: &[u64],
    ) -> Result<TrackedBranchMerges, ProviderFailure> {
        // A count lists whole branches instead.
        Err(ProviderFailure::ProviderFailure)
    }

    fn compare(
        &self,
        _repository: &GitHubRepository,
        base: &str,
        head: &str,
    ) -> Result<CommitComparison, ProviderFailure> {
        let Counting { runner, folder, .. } = self.counting;
        match runner.commit_contains(folder, head, base) {
            Ok(Some(true)) => Ok(CommitComparison::Ahead),
            // A commit that is not in the clone is on none of its branches.
            Ok(Some(false) | None) => Ok(CommitComparison::Diverged),
            Err(error) => Err(self.failed(error)),
        }
    }
}

impl ChangePullRequestHost for CloneHost<'_> {
    fn facts(
        &self,
        repository: &GitHubRepository,
        numbers: &[u64],
    ) -> Result<Vec<Option<ChangePullRequestFacts>>, ProviderFailure> {
        self.counting.host.facts(repository, numbers)
    }

    fn diff(
        &self,
        _repository: &GitHubRepository,
        of: &ChangeDiffOf,
    ) -> Result<Option<Vec<u8>>, ProviderFailure> {
        self.landing(of).map_err(|error| self.failed(error))
    }
}
