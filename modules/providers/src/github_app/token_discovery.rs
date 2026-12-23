//! Which repositories GitHub shows to an access token, so that nobody has to
//! say whose it is. Only reads are sent. Seeing a repository is not access:
//! anyone sees a public one, and what GitHub does not say stays unknown.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use termloop_platform::{MonotonicDeadline, SecureSecret};

use super::stored_token::valid_token;
use super::token_check::{TokenIdentity, account_may_push, body, writing_scopes};
use super::{
    GitHubAppConnection, GitHubPermissionState, GitHubStoredToken, GitHubTokenCheckFailure,
    GitHubTokenKind,
};
use crate::GitHubRepository;
use crate::pull_request_verdicts::valid_repository;

const PAGE_REPOSITORIES: usize = 50;
const PAGES_MAX: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubDiscoveredRepository {
    pub repository: GitHubRepository,
    /// A public one is visible to every token.
    pub private: bool,
    /// Whether the token may write code there.
    pub write: GitHubPermissionState,
}

/// A token GitHub accepts, with what it sees. It is stored for no owner yet.
/// Only its account and counts are ever printed.
pub struct GitHubDiscoveredToken {
    secret: Arc<SecureSecret>,
    identity: TokenIdentity,
    repositories: Vec<GitHubDiscoveredRepository>,
    more: bool,
}

impl std::fmt::Debug for GitHubDiscoveredToken {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GitHubDiscoveredToken")
            .field("login", &self.identity.login)
            .field("repositories", &self.repositories.len())
            .finish_non_exhaustive()
    }
}

impl GitHubDiscoveredToken {
    pub fn login(&self) -> &str {
        &self.identity.login
    }

    pub fn kind(&self) -> GitHubTokenKind {
        self.identity.kind()
    }

    /// In GitHub's order.
    pub fn repositories(&self) -> &[GitHubDiscoveredRepository] {
        &self.repositories
    }

    /// There may be more repositories than were read.
    pub fn more(&self) -> bool {
        self.more
    }
}

impl GitHubAppConnection {
    /// Asks GitHub whose `token` is and which repositories it sees, at most
    /// `PAGES_MAX` pages of them. Blocking; never call under the core lock.
    pub fn discover_token(
        &self,
        token: Vec<u8>,
        timeout: Duration,
    ) -> Result<GitHubDiscoveredToken, GitHubTokenCheckFailure> {
        use GitHubTokenCheckFailure as Failure;
        let token = zeroize::Zeroizing::new(token);
        if !valid_token(&token) {
            return Err(Failure::Malformed);
        }
        let secret = Arc::new(SecureSecret::new(token.to_vec()).ok_or(Failure::Malformed)?);
        let deadline = MonotonicDeadline::after(timeout).map_err(|_| Failure::Unreachable)?;
        let identity = self.identify(&secret, deadline)?;
        let mut repositories = Vec::new();
        let mut more = true;
        for page in 1..=PAGES_MAX {
            let listed = match self.repository_page(&secret, page, deadline) {
                Ok(listed) => listed,
                Err(Failure::Rejected) => return Err(Failure::Rejected),
                // What was read before stands, as an incomplete list.
                Err(failure) if page == 1 => return Err(failure),
                Err(_) => break,
            };
            repositories.extend(
                listed
                    .iter()
                    .filter_map(|facts| discovered(facts, &identity)),
            );
            if listed.len() < PAGE_REPOSITORIES {
                more = false;
                break;
            }
        }
        Ok(GitHubDiscoveredToken {
            secret,
            identity,
            repositories,
            more,
        })
    }

    fn repository_page(
        &self,
        secret: &SecureSecret,
        page: usize,
        deadline: MonotonicDeadline,
    ) -> Result<Vec<Value>, GitHubTokenCheckFailure> {
        let path = format!("/user/repos?sort=full_name&per_page={PAGE_REPOSITORIES}&page={page}");
        let answer = self.ask(secret, path, deadline)?;
        match answer.status {
            200 => match body(&answer)? {
                Value::Array(listed) => Ok(listed),
                _ => Err(GitHubTokenCheckFailure::Unexpected),
            },
            403 => Err(GitHubTokenCheckFailure::Refused),
            _ => Err(GitHubTokenCheckFailure::Unexpected),
        }
    }

    /// `token` for `owner`, checked against `repository` when one is named.
    /// Without an answer about the repository its permissions stay unknown.
    pub fn token_for_owner(
        &self,
        token: &GitHubDiscoveredToken,
        owner: &str,
        repository: Option<&GitHubRepository>,
        timeout: Duration,
    ) -> Result<GitHubStoredToken, GitHubTokenCheckFailure> {
        use GitHubTokenCheckFailure as Failure;
        let permissions =
            repository
                .zip(MonotonicDeadline::after(timeout).ok())
                .map(|(repository, deadline)| {
                    self.repository_permissions(
                        &token.secret,
                        repository,
                        token.identity.scopes.as_deref(),
                        deadline,
                    )
                    .map(|permissions| {
                        (
                            format!("{}/{}", repository.owner, repository.name),
                            permissions,
                        )
                    })
                });
        let checked = match permissions {
            None => None,
            Some(Ok(checked)) => Some(checked),
            Some(Err(failure @ (Failure::Rejected | Failure::Refused))) => return Err(failure),
            Some(Err(_)) => None,
        };
        self.checked_token(owner, &token.identity, token.secret.clone(), checked, None)
    }
}

/// `None` for anything that is not a repository GitHub could have.
fn discovered(facts: &Value, identity: &TokenIdentity) -> Option<GitHubDiscoveredRepository> {
    let repository =
        GitHubRepository::from_slug(facts["full_name"].as_str()?).filter(valid_repository)?;
    let write = match &identity.scopes {
        _ if !account_may_push(facts) => GitHubPermissionState::Missing,
        // GitHub tells the account's rights, not the fine-grained token's.
        None => GitHubPermissionState::Unknown,
        Some(scopes) => {
            let writes = scopes
                .iter()
                .any(|scope| writing_scopes(facts).contains(&scope.as_str()));
            if writes {
                GitHubPermissionState::Works
            } else {
                GitHubPermissionState::Missing
            }
        }
    };
    Some(GitHubDiscoveredRepository {
        repository,
        private: facts["private"] != false,
        write,
    })
}

#[cfg(test)]
mod tests;
