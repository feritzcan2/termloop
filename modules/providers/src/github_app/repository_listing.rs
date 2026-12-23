//! Every repository the App and the stored tokens see, for an admin to choose
//! from. Only read, never kept: what stays is whether a token was shown any
//! private repository of its owner. GitHub shows everybody the public ones,
//! so a token that sees only those may have been given access to nothing.

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use termloop_platform::{MonotonicDeadline, SecureSecret};

use super::registration::valid_owner_login;
use super::stored_token::ReadyToken;
use super::token_check::body;
use super::{
    GitHubAppApiMethod, GitHubAppConnection, GitHubAppFailure, GitHubTokenCheckFailure,
    GitHubTokenKind, ReadyApp, repository_key, status_failure,
};
use crate::GitHubRepository;
use crate::pull_request_verdicts::valid_repository;

pub(super) const PAGE_ITEMS: usize = 50;
pub(super) const PAGES_MAX: usize = 10;
const LISTED_MAX: usize = 2_000;
const FAILURES_MAX: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubListedRepository {
    pub repository: GitHubRepository,
    /// A public one is visible to every token.
    pub private: bool,
}

/// Whose view could not be read, or not to its end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitHubRepositorySource {
    /// The App, on the installation of one owner when it is known.
    App { owner: Option<String> },
    /// The token stored for an owner; without one, all of them.
    Token { owner: Option<String> },
}

#[derive(Debug, Default)]
pub struct GitHubRepositoryList {
    /// By owner and name, each once.
    pub repositories: Vec<GitHubListedRepository>,
    /// Owners of whom only public repositories were seen, with a fine-grained
    /// token that may not have been given access.
    pub only_public_owners: Vec<String>,
    /// There may be more repositories than were read.
    pub more: bool,
    pub failures: Vec<(GitHubRepositorySource, GitHubAppFailure)>,
}

/// Whether a token was shown a private repository of its owner.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum PrivateRepositories {
    #[default]
    NotAsked,
    Seen,
    /// None in the whole list.
    NoneSeen,
    /// None in a list that was cut.
    Unsaid,
}

/// What GitHub shows a token of its owner's repositories.
#[derive(Debug, Clone, Default)]
pub(super) struct TokenView {
    pub private: PrivateRepositories,
    /// Keys of public repositories: reading one proves no access.
    pub public: BTreeSet<String>,
}

impl TokenView {
    pub(super) fn of<'a>(
        owner: &str,
        listed: impl IntoIterator<Item = (&'a GitHubRepository, bool)>,
        more: bool,
    ) -> Self {
        let mut view = Self {
            private: if more {
                PrivateRepositories::Unsaid
            } else {
                PrivateRepositories::NoneSeen
            },
            public: BTreeSet::new(),
        };
        for (repository, private) in listed {
            if !repository.owner.eq_ignore_ascii_case(owner) {
                continue;
            }
            if private {
                view.private = PrivateRepositories::Seen;
            } else {
                view.public.insert(repository_key(repository));
            }
        }
        view
    }
}

pub(super) struct Pages<F> {
    pub items: Vec<Value>,
    pub more: bool,
    /// Why it ended early. What was read before stands.
    pub cut_by: Option<F>,
}

/// Reads pages until a short one, a failure, or `PAGES_MAX`. The first one
/// must come.
pub(super) fn read_pages<F>(
    mut page: impl FnMut(usize) -> Result<Vec<Value>, F>,
) -> Result<Pages<F>, F> {
    let mut items = page(1)?;
    let mut last = items.len();
    for number in 2..=PAGES_MAX {
        if last < PAGE_ITEMS {
            break;
        }
        match page(number) {
            Ok(listed) => {
                last = listed.len();
                items.extend(listed);
            }
            Err(failure) => {
                return Ok(Pages {
                    items,
                    more: true,
                    cut_by: Some(failure),
                });
            }
        }
    }
    Ok(Pages {
        items,
        more: last >= PAGE_ITEMS,
        cut_by: None,
    })
}

/// `None` for anything that is not a repository GitHub could have.
pub(super) fn listed_repository(facts: &Value) -> Option<GitHubListedRepository> {
    Some(GitHubListedRepository {
        repository: GitHubRepository::from_slug(facts["full_name"].as_str()?)
            .filter(valid_repository)?,
        private: facts["private"] != false,
    })
}

fn token_failure(failure: GitHubTokenCheckFailure) -> GitHubAppFailure {
    use GitHubTokenCheckFailure as Failure;
    match failure {
        Failure::Malformed | Failure::Rejected | Failure::Expired => {
            GitHubAppFailure::TokenRejected
        }
        Failure::Refused => GitHubAppFailure::TokenRefused,
        Failure::RateLimited => GitHubAppFailure::RateLimited,
        Failure::Unreachable => GitHubAppFailure::Offline,
        Failure::OwnerNotFound
        | Failure::RepositoryNotVisible
        | Failure::RepositoryMoved
        | Failure::Unexpected => GitHubAppFailure::Malformed,
    }
}

pub(super) struct Listed {
    repositories: Vec<GitHubListedRepository>,
    more: bool,
    cut_by: Option<GitHubAppFailure>,
}

impl Listed {
    pub(super) fn new(pages: Pages<GitHubTokenCheckFailure>) -> Self {
        Self {
            repositories: pages.items.iter().filter_map(listed_repository).collect(),
            more: pages.more,
            cut_by: pages.cut_by.map(token_failure),
        }
    }

    pub(super) fn view_of(&self, owner: &str) -> TokenView {
        let seen = self
            .repositories
            .iter()
            .map(|seen| (&seen.repository, seen.private));
        TokenView::of(owner, seen, self.more)
    }
}

impl GitHubRepositoryList {
    fn failed(&mut self, source: GitHubRepositorySource, failure: GitHubAppFailure) {
        if self.failures.len() < FAILURES_MAX {
            self.failures.push((source, failure));
        }
    }

    fn add(&mut self, listed: Listed, source: GitHubRepositorySource) {
        self.more |= listed.more;
        self.repositories.extend(listed.repositories);
        if let Some(failure) = listed.cut_by {
            self.failed(source, failure);
        }
    }

    fn finish(mut self) -> Self {
        let mut known = HashSet::new();
        self.repositories
            .retain(|listed| known.insert(repository_key(&listed.repository)));
        self.repositories
            .sort_by_cached_key(|listed| repository_key(&listed.repository));
        // The App may see what the token does not.
        let repositories = &self.repositories;
        self.only_public_owners.retain(|owner| {
            !repositories
                .iter()
                .any(|listed| listed.private && listed.repository.owner.eq_ignore_ascii_case(owner))
        });
        self.more |= self.repositories.len() > LISTED_MAX;
        self.repositories.truncate(LISTED_MAX);
        self
    }
}

impl GitHubAppConnection {
    /// Asks GitHub, only reading, what the App and every stored token see.
    /// One of them that fails costs only its own part. Blocking; never call
    /// under the core lock.
    pub fn list_repositories(&self, timeout: Duration) -> GitHubRepositoryList {
        let mut list = GitHubRepositoryList::default();
        let Ok(deadline) = MonotonicDeadline::after(timeout) else {
            return list;
        };
        match self.app() {
            Ok(None) => {}
            Ok(Some(app)) => self.list_as_app(&app, deadline, &mut list),
            Err(failure) => list.failed(GitHubRepositorySource::App { owner: None }, failure),
        }
        if self.stored_tokens_unreadable() {
            list.failed(
                GitHubRepositorySource::Token { owner: None },
                GitHubAppFailure::TokenRejected,
            );
        }
        for holders in self.tokens_by_secret(|_| true) {
            let source = |token: &ReadyToken| GitHubRepositorySource::Token {
                owner: Some(token.owner().to_owned()),
            };
            match self.list_as_token(&holders, deadline) {
                Ok(mut listed) => {
                    listed.repositories.retain(|seen| {
                        holders
                            .iter()
                            .any(|token| seen.repository.owner.eq_ignore_ascii_case(token.owner()))
                    });
                    list.only_public_owners.extend(
                        holders
                            .iter()
                            .filter(|token| token.sees_only_public())
                            .map(|token| token.owner().to_owned()),
                    );
                    list.add(listed, source(&holders[0]));
                }
                Err(failure) => {
                    for token in &holders {
                        list.failed(source(token), failure);
                    }
                }
            }
        }
        list.finish()
    }

    /// Finds out what fine-grained tokens see where that is not known yet, or
    /// was nothing private: the access may have been approved since.
    pub fn refresh_token_views(&self, timeout: Duration) {
        let Ok(deadline) = MonotonicDeadline::after(timeout) else {
            return;
        };
        let unsettled = |token: &ReadyToken| {
            token.kind() == GitHubTokenKind::FineGrained
                && matches!(
                    token.private_repositories(),
                    PrivateRepositories::NotAsked | PrivateRepositories::NoneSeen
                )
        };
        for holders in self.tokens_by_secret(unsettled) {
            // Not knowing is no failure of the token.
            let _ = self.list_as_token(&holders, deadline);
        }
    }

    /// The stored tokens, together where owners have the very same one.
    fn tokens_by_secret(&self, wanted: impl Fn(&ReadyToken) -> bool) -> Vec<Vec<Arc<ReadyToken>>> {
        let mut groups: Vec<Vec<Arc<ReadyToken>>> = Vec::new();
        for token in self.tokens().all().filter(|token| wanted(token)) {
            match groups.iter_mut().find(|group| group[0].same_secret(&token)) {
                Some(group) => group.push(token),
                None => groups.push(vec![token]),
            }
        }
        groups
    }

    /// What the one token of all `holders` sees, noted for each of them.
    fn list_as_token(
        &self,
        holders: &[Arc<ReadyToken>],
        deadline: MonotonicDeadline,
    ) -> Result<Listed, GitHubAppFailure> {
        let now = self.api.now_epoch_ms();
        let secret = holders[0].usable(now)?;
        let pages = self.pages_seen_by(&secret, deadline).map_err(|failure| {
            if failure == GitHubTokenCheckFailure::Rejected {
                holders.iter().for_each(|token| token.reject(now));
            }
            token_failure(failure)
        })?;
        let listed = Listed::new(pages);
        for token in holders {
            token.note_view(listed.view_of(token.owner()));
        }
        Ok(listed)
    }

    /// The repositories a person's token sees.
    pub(super) fn pages_seen_by(
        &self,
        secret: &SecureSecret,
        deadline: MonotonicDeadline,
    ) -> Result<Pages<GitHubTokenCheckFailure>, GitHubTokenCheckFailure> {
        read_pages(|page| {
            let path = format!("/user/repos?sort=full_name&per_page={PAGE_ITEMS}&page={page}");
            array(self.page(secret, path, deadline)?)
        })
    }

    fn page(
        &self,
        secret: &SecureSecret,
        path: String,
        deadline: MonotonicDeadline,
    ) -> Result<Value, GitHubTokenCheckFailure> {
        let answer = self.ask(secret, path, deadline)?;
        match answer.status {
            200 => body(&answer),
            403 => Err(GitHubTokenCheckFailure::Refused),
            _ => Err(GitHubTokenCheckFailure::Unexpected),
        }
    }

    fn list_as_app(
        &self,
        app: &ReadyApp,
        deadline: MonotonicDeadline,
        list: &mut GitHubRepositoryList,
    ) {
        let whole = || GitHubRepositorySource::App { owner: None };
        let installations = read_pages(|page| {
            let remaining = deadline.remaining().ok_or(GitHubAppFailure::Timeout)?;
            let path = format!("/app/installations?per_page={PAGE_ITEMS}&page={page}");
            let answer = self.send(app, GitHubAppApiMethod::Get, path, None, remaining)?;
            match answer.status {
                200 => serde_json::from_slice::<Vec<Value>>(&answer.body)
                    .map_err(|_| GitHubAppFailure::Malformed),
                // GitHub no longer knows the App.
                404 => Err(GitHubAppFailure::Unauthorized),
                status => Err(status_failure(status)),
            }
        });
        let installations = match installations {
            Ok(installations) => installations,
            Err(failure) => return list.failed(whole(), failure),
        };
        list.more |= installations.more;
        if let Some(failure) = installations.cut_by {
            list.failed(whole(), failure);
        }
        for installation in &installations.items {
            let source = GitHubRepositorySource::App {
                owner: installation["account"]["login"]
                    .as_str()
                    .filter(|login| valid_owner_login(login))
                    .map(str::to_owned),
            };
            match self.list_installation(app, installation, deadline) {
                Ok(listed) => list.add(listed, source),
                Err(failure) => list.failed(source, failure),
            }
        }
    }

    fn list_installation(
        &self,
        app: &ReadyApp,
        installation: &Value,
        deadline: MonotonicDeadline,
    ) -> Result<Listed, GitHubAppFailure> {
        if !installation["suspended_at"].is_null() {
            return Err(GitHubAppFailure::Refused);
        }
        let id = installation["id"]
            .as_u64()
            .filter(|id| *id > 0)
            .ok_or(GitHubAppFailure::Malformed)?;
        let remaining = deadline.remaining().ok_or(GitHubAppFailure::Timeout)?;
        // Names only: this token can read no code, and is not kept.
        let minted = self.mint_with(
            app,
            id,
            &json!({ "permissions": { "metadata": "read" } }),
            remaining,
        )?;
        read_pages(|page| {
            let path = format!("/installation/repositories?per_page={PAGE_ITEMS}&page={page}");
            array(self.page(&minted.token, path, deadline)?["repositories"].take())
        })
        .map(Listed::new)
        .map_err(|failure| match token_failure(failure) {
            GitHubAppFailure::TokenRejected => GitHubAppFailure::Unauthorized,
            GitHubAppFailure::TokenRefused => GitHubAppFailure::Refused,
            other => other,
        })
    }
}

fn array(value: Value) -> Result<Vec<Value>, GitHubTokenCheckFailure> {
    match value {
        Value::Array(listed) => Ok(listed),
        _ => Err(GitHubTokenCheckFailure::Unexpected),
    }
}

#[cfg(test)]
mod tests;
