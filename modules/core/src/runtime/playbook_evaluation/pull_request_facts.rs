//! What a pull request says about itself, read by the daemon for each run of
//! an unattended agent as whoever else reads its repository, so that no agent
//! needs `gh` for it. Read off the core lock while the workspace is prepared,
//! given to the run, and kept nowhere. Like the CI results it cannot fail a
//! run: what cannot be read is given as exactly that.

use std::time::Duration;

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

    fn reads_with_own_login(&self, repository: &GitHubRepository, timeout: Duration) -> bool {
        GitHubClient::reads_with_own_login(self, repository, timeout)
    }
}

pub(super) struct RunPullRequest {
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

#[cfg(test)]
pub(crate) mod tests;
