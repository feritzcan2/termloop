//! The reads that are the server's personal login's even where its App acts,
//! made with the token an admin stored for the repository's owner when there
//! is one. Without stored tokens nothing here changes who reads.

use std::time::Duration;

use termloop_platform::MonotonicDeadline;

use crate::github_app::{AppAccess, GitHubActor};
use crate::{
    GitHubClient, GitHubRepository, ProviderFailure, PullRequestQuery, PullRequestQueryResult,
};

impl GitHubClient {
    /// The client that reads `repository` with its owner's stored token, and
    /// the time left for it. `None`: this client reads as it always does.
    pub(crate) fn with_stored_token(
        &self,
        repository: &GitHubRepository,
        timeout: Duration,
    ) -> Result<Option<(Self, Duration)>, ProviderFailure> {
        if self.repository_token.is_some() || !self.app.may_have_stored_token(&repository.owner) {
            return Ok(None);
        }
        let deadline = MonotonicDeadline::after(timeout).map_err(|_| ProviderFailure::Timeout)?;
        match self.app.actor(repository, timeout)? {
            GitHubActor::Token(_) => {
                let left = deadline.remaining().ok_or(ProviderFailure::Timeout)?;
                self.acting_on(repository, AppAccess::PullRequestList, left)
                    .map(Some)
            }
            GitHubActor::App(_) | GitHubActor::Personal => Ok(None),
        }
    }

    /// Answers every query, those of owners with a stored token as that token
    /// and the rest together as the personal login, in query order.
    pub(crate) fn query_with_stored_tokens(
        &self,
        queries: &[PullRequestQuery],
        timeout: Duration,
    ) -> Result<Vec<PullRequestQueryResult>, ProviderFailure> {
        let deadline = MonotonicDeadline::after(timeout).map_err(|_| ProviderFailure::Timeout)?;
        let mut groups: Vec<(Option<&GitHubRepository>, Vec<usize>)> = Vec::new();
        for (index, query) in queries.iter().enumerate() {
            let own = self
                .app
                .may_have_stored_token(&query.repository.owner)
                .then_some(&query.repository);
            match groups.iter_mut().find(|(known, _)| match (known, own) {
                (Some(known), Some(own)) => known.same_as(own),
                (None, None) => true,
                _ => false,
            }) {
                Some((_, indexes)) => indexes.push(index),
                None => groups.push((own, vec![index])),
            }
        }
        let mut results: Vec<Option<PullRequestQueryResult>> = vec![None; queries.len()];
        let mut first_failure = None;
        for (own, indexes) in groups {
            let group = indexes
                .iter()
                .map(|&index| queries[index].clone())
                .collect::<Vec<_>>();
            let answer = deadline
                .remaining()
                .ok_or(ProviderFailure::Timeout)
                .and_then(|left| {
                    let acting = match own {
                        Some(repository) => self.with_stored_token(repository, left)?,
                        None => None,
                    };
                    match acting {
                        Some((client, left)) => client.query_as_one(&group, left),
                        None => self.query_as_one(&group, left),
                    }
                });
            match answer {
                Ok(answers) => {
                    for (index, answer) in indexes.into_iter().zip(answers) {
                        results[index] = Some(answer);
                    }
                }
                Err(failure) => {
                    first_failure.get_or_insert(failure);
                    for index in indexes {
                        results[index] = Some(PullRequestQueryResult {
                            query: queries[index].clone(),
                            matches: Vec::new(),
                            truncated: false,
                            parent_resolved: true,
                            failure: Some(failure),
                            retry_after_epoch_ms: None,
                        });
                    }
                }
            }
        }
        let results = results.into_iter().flatten().collect::<Vec<_>>();
        match first_failure {
            Some(failure) if results.iter().all(|result| result.failure.is_some()) => Err(failure),
            _ => Ok(results),
        }
    }
}
