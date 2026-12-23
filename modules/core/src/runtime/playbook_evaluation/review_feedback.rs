//! What people the repository trusts still ask for on a pull request, given
//! to the agents that decide and fix a watched step. Read off the core lock
//! while their workspace is prepared, like the CI results, and like them it
//! cannot fail a run: what cannot be read is given as exactly that.

use std::time::Duration;

use termloop_invocation::{
    PlaybookReviewFeedback, PlaybookReviewFeedbackItem, PlaybookReviewFeedbackKind,
};
use termloop_providers::{
    GitHubClient, GitHubRepository, MAX_FEEDBACK_TEXTS, ProviderFailure, ReviewFeedbackKind,
    WatchedPullRequest,
};

pub(crate) const WATCH_READ_DEADLINE: Duration = Duration::from_secs(8);

/// The reads the watch of a pull request needs. `GitHubClient` is the real
/// source; tests use a fake. Both calls block and never run under the core
/// lock.
pub(crate) trait PullRequestWatchSource: Send + Sync {
    fn watched_pull_requests(
        &self,
        repository: &GitHubRepository,
        numbers: &[u64],
    ) -> Result<Vec<WatchedPullRequest>, ProviderFailure>;

    fn review_feedback_texts(
        &self,
        repository: &GitHubRepository,
        ids: &[String],
    ) -> Result<Vec<(String, String)>, ProviderFailure>;
}

impl PullRequestWatchSource for GitHubClient {
    fn watched_pull_requests(
        &self,
        repository: &GitHubRepository,
        numbers: &[u64],
    ) -> Result<Vec<WatchedPullRequest>, ProviderFailure> {
        GitHubClient::watched_pull_requests(self, repository, numbers, WATCH_READ_DEADLINE)
    }

    fn review_feedback_texts(
        &self,
        repository: &GitHubRepository,
        ids: &[String],
    ) -> Result<Vec<(String, String)>, ProviderFailure> {
        GitHubClient::review_feedback_texts(self, repository, ids, WATCH_READ_DEADLINE)
    }
}

/// Blocking: one request, and a second only when there is feedback.
pub(super) fn read_review_feedback(
    source: &dyn PullRequestWatchSource,
    repository: Option<&str>,
    number: Option<u64>,
) -> PlaybookReviewFeedback {
    let (Some(repository), Some(number)) =
        (repository.and_then(GitHubRepository::from_slug), number)
    else {
        return PlaybookReviewFeedback::Unavailable;
    };
    let Some(mut read) = source
        .watched_pull_requests(&repository, &[number])
        .ok()
        .and_then(|read| read.into_iter().find(|read| read.number == number))
    else {
        return PlaybookReviewFeedback::Unavailable;
    };
    // The newest that fit.
    read.feedback
        .sort_by_key(|item| std::cmp::Reverse(item.given_at_epoch_ms));
    let complete = read.feedback.len() <= MAX_FEEDBACK_TEXTS;
    read.feedback.truncate(MAX_FEEDBACK_TEXTS);
    read.feedback.reverse();
    let ids = read
        .feedback
        .iter()
        .map(|item| item.id.clone())
        .collect::<Vec<_>>();
    let texts = if ids.is_empty() {
        Vec::new()
    } else {
        source
            .review_feedback_texts(&repository, &ids)
            .unwrap_or_default()
    };
    PlaybookReviewFeedback::Read {
        conflicting: read.conflicting,
        complete,
        items: read
            .feedback
            .into_iter()
            .map(|item| PlaybookReviewFeedbackItem {
                kind: match item.kind {
                    ReviewFeedbackKind::ChangesRequested => {
                        PlaybookReviewFeedbackKind::ChangesRequested
                    }
                    ReviewFeedbackKind::Comment if item.author_reply => {
                        PlaybookReviewFeedbackKind::AuthorReply
                    }
                    ReviewFeedbackKind::Comment => PlaybookReviewFeedbackKind::Comment,
                },
                text: texts
                    .iter()
                    .find(|(id, _)| *id == item.id)
                    .map(|(_, text)| text.clone()),
                author: item.author,
                path: item.path,
                line: item.line,
            })
            .collect(),
    }
}

#[cfg(test)]
pub(crate) mod tests;
