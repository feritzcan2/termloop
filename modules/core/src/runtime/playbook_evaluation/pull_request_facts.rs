//! What a pull request says about itself, read by the daemon for each run of
//! an unattended agent as whoever else reads its repository, so that no agent
//! needs `gh` for it. Read off the core lock while the workspace is prepared,
//! given to the run, and kept nowhere. Like the CI results it cannot fail a
//! run: what cannot be read is given as exactly that.

use std::time::Duration;

use crate::task_source::OwnPullRequest;
use termloop_invocation::PlaybookPullRequest;
use termloop_platform::MonotonicDeadline;
use termloop_providers::{GitHubClient, GitHubRepository, ProviderFailure, PullRequestFacts};

/// Everything read here for one run.
const FACTS_READ_DEADLINE: Duration = Duration::from_secs(12);
const FACTS_REQUEST_DEADLINE: Duration = Duration::from_secs(8);

/// `GitHubClient` is the real source; tests use a fake. Both calls block and
/// never run under the core lock.
pub(crate) trait PullRequestFactsSource: Send + Sync {
    fn pull_request_facts(
        &self,
        repository: &GitHubRepository,
        number: u64,
        timeout: Duration,
    ) -> Result<PullRequestFacts, ProviderFailure>;

    /// Whether only its own people can read it. `None` when nobody says.
    fn repository_is_private(
        &self,
        _repository: &GitHubRepository,
        _timeout: Duration,
    ) -> Option<bool> {
        None
    }

    /// Whether the server's own `gh` login is who reads the repository.
    fn reads_with_own_login(&self, repository: &GitHubRepository, timeout: Duration) -> bool;
}

impl PullRequestFactsSource for GitHubClient {
    fn pull_request_facts(
        &self,
        repository: &GitHubRepository,
        number: u64,
        timeout: Duration,
    ) -> Result<PullRequestFacts, ProviderFailure> {
        GitHubClient::pull_request_facts(self, repository, number, timeout)
    }

    fn repository_is_private(
        &self,
        repository: &GitHubRepository,
        timeout: Duration,
    ) -> Option<bool> {
        GitHubClient::repository_is_private(self, repository, timeout)
    }

    fn reads_with_own_login(&self, repository: &GitHubRepository, timeout: Duration) -> bool {
        GitHubClient::reads_with_own_login(self, repository, timeout)
    }
}

/// Where a pull request comes from, as GitHub says.
pub(super) struct Origin {
    number: u64,
    is_of_the_repository: bool,
    author_is_trusted: bool,
    branch: String,
    head: Option<String>,
}

pub(super) struct RunPullRequest {
    pub(super) origins: Vec<Origin>,
    pub(super) pull_request: PlaybookPullRequest,
    /// Whether the agent may use the server's own `gh` login itself.
    pub(super) github_cli: bool,
    /// Where GitHub says the pull requests asked about begin, by number.
    pub(super) bases: Vec<(u64, String)>,
}

/// Reads pull request `number`, and of `compared`, the one a comparison
/// compares it with, where it begins.
pub(super) fn read_pull_request(
    source: Option<&dyn PullRequestFactsSource>,
    repository: Option<&str>,
    number: Option<u64>,
    compared: Option<u64>,
) -> RunPullRequest {
    let mut read = RunPullRequest {
        pull_request: PlaybookPullRequest::Unavailable,
        // Without a source the server has neither an App nor a token.
        github_cli: source.is_none(),
        bases: Vec::new(),
        origins: Vec::new(),
    };
    let (Some(source), Some(repository), Ok(deadline)) = (
        source,
        repository.and_then(GitHubRepository::from_slug),
        MonotonicDeadline::after(FACTS_READ_DEADLINE),
    ) else {
        return read;
    };
    let left = || {
        deadline
            .remaining()
            .map(|left| left.min(FACTS_REQUEST_DEADLINE))
    };
    let facts = |number: Option<u64>| {
        let number = number?;
        let facts = source
            .pull_request_facts(&repository, number, left()?)
            .ok()?;
        Some((number, facts))
    };
    for (number, facts) in [facts(number), facts(compared)].into_iter().flatten() {
        read.bases
            .extend(facts.base_oid.clone().map(|base| (number, base)));
        read.origins.push(Origin {
            number,
            is_of_the_repository: facts.is_of_the_repository,
            author_is_trusted: facts.author_is_trusted,
            branch: facts.head_branch.clone(),
            head: facts.head_oid.clone(),
        });
        if Some(number) != compared {
            read.pull_request = PlaybookPullRequest::Read {
                title: facts.title,
                description: facts.description,
                author: facts.author,
                base_branch: facts.base_branch,
                head_branch: facts.head_branch,
                draft: facts.draft,
                labels: facts.labels,
            };
        }
    }
    read.github_cli = left().is_some_and(|left| source.reads_with_own_login(&repository, left));
    read
}

impl RunPullRequest {
    /// Whether what a run executes was written by people of the repository:
    /// by the same rule that lets a pull request start work, for each of the
    /// run's. One that could not be read counts as a stranger's.
    pub(super) fn is_by_members(
        &self,
        request: &super::workspace::EvaluationWorkspaceRequest,
        own: &[OwnPullRequest],
        at: &str,
    ) -> bool {
        use super::workspace::EvaluationCommit as Commit;
        let trusts = |number: u64| {
            let repository = request
                .repository
                .as_deref()
                .and_then(GitHubRepository::from_slug);
            let origin = self.origins.iter().find(|origin| origin.number == number);
            let (Some(repository), Some(origin)) = (repository, origin) else {
                return false;
            };
            let is_own = |own: &OwnPullRequest| {
                own.is_at(&repository, number, &origin.branch, origin.head.as_deref())
                    // Its head can have moved since it was read.
                    && (!matches!(request.commit, Commit::PullRequestHead { .. })
                        || own.commits.iter().any(|commit| commit == at))
            };
            origin.is_of_the_repository && (origin.author_is_trusted || own.iter().any(is_own))
        };
        match (&request.commit, request.pull_request_number) {
            // The newest commit of a tracked branch, which only they can push.
            (Commit::Landed { .. }, None) => true,
            (_, None) => false,
            (Commit::Comparison { pair, .. }, Some(number)) => {
                trusts(number) && trusts(pair.second_number)
            }
            (_, Some(number)) => trusts(number),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
