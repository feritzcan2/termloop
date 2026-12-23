//! Adding, checking again, showing, and removing the access tokens an admin
//! stores for repository owners.
//!
//! They are kept like the App's key: one private document in the daemon's
//! state directory, apart from the state document. No answer, error, or log
//! ever holds one.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use termloop_providers::{
    GitHubAppConnection, GitHubRepository, GitHubStoredToken, GitHubTokenCheckFailure,
    GitHubTokenState, GitHubTokenStatus, stored_tokens_from_private_document,
    stored_tokens_to_private_document,
};

use crate::companion_integrations::repository_pull_requests::observe_project_github_repository;
use crate::project::{GitHubRepositoryName, valid_owner};
use crate::{CoreError, CoreRuntime, required_string};

mod discovery;

pub(super) use discovery::project_of;
pub use discovery::{
    GitHubTokenChoice, GitHubTokenChoiceCancellation, GitHubTokenDiscovery, PendingTokenChoices,
};

/// Under the state directory; its directory and file are private to the
/// daemon's OS user.
pub const GITHUB_TOKENS_DIRECTORY: &str = "github-tokens";
const GITHUB_TOKENS_FILE: &str = "tokens.json";
const DOCUMENT_MAX_BYTES: usize = 256 * 1024;
/// Everything one check asks GitHub.
const CHECK_DEADLINE: Duration = Duration::from_secs(30);

/// Why a token was not stored, checked, or removed, or why GitHub work with
/// one failed. Fixed admin-facing copy; none carries the token or anything
/// GitHub answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum GitHubTokenRefusal {
    #[error("this does not look like a GitHub access token; copy the whole token and try again")]
    Malformed,
    #[error(
        "GitHub does not accept this access token. It may be mistyped, revoked, or expired. Create a new one and add it"
    )]
    Rejected,
    #[error("this access token has expired. Create a new one and add it")]
    Expired,
    #[error(
        "GitHub refused this access token. If the organization uses single sign-on or approves tokens, authorize or approve the token there, then try again"
    )]
    Refused,
    #[error("GitHub has no user or organization with this name")]
    OwnerNotFound,
    #[error(
        "this access token cannot see that repository. Check the name, the token's resource owner, and that the repository is selected under Repository access"
    )]
    RepositoryNotVisible,
    #[error(
        "GitHub shows this access token no repository. On GitHub, choose the owner of the repositories as resource owner and select them under Repository access; an organization may first have to approve the token"
    )]
    NoRepositoryVisible,
    #[error(
        "this access token cannot see any repository of this owner, so the stored one was kept. On GitHub, choose this owner as resource owner and select its repositories; an organization may first have to approve the token"
    )]
    OwnerNotVisible,
    #[error("the time to choose is over, or this token was already used")]
    ChoiceGone,
    #[error("this repository has another name or owner on GitHub now; enter that one")]
    RepositoryMoved,
    #[error("GitHub is limiting requests right now; try again in a few minutes")]
    RateLimited,
    #[error("GitHub could not be reached from the server; the token was not checked")]
    Unreachable,
    #[error("GitHub's answer could not be used; the token was not checked")]
    AnswerUnusable,
    #[error("the server could not store the token; nothing was changed")]
    StorageFailed,
    #[error("the server could not delete the stored token")]
    RemoveFailed,
    #[error(
        "the server cannot read its stored access tokens. Remove them on the dashboard's GitHub page, then add them again"
    )]
    StoredUnreadable,
    #[error("no access token is stored for this owner")]
    NotStored,
    #[error("the token was replaced or removed while it was being checked; try again")]
    Changed,
    #[error(
        "GitHub did not let this server read the repository with its GitHub App or stored access token. An admin should check the dashboard's GitHub page"
    )]
    AccessRefused,
    #[error("GitHub is not available on this server")]
    Unavailable,
}

impl From<GitHubTokenCheckFailure> for GitHubTokenRefusal {
    fn from(failure: GitHubTokenCheckFailure) -> Self {
        match failure {
            GitHubTokenCheckFailure::Malformed => Self::Malformed,
            GitHubTokenCheckFailure::Rejected => Self::Rejected,
            GitHubTokenCheckFailure::Expired => Self::Expired,
            GitHubTokenCheckFailure::Refused => Self::Refused,
            GitHubTokenCheckFailure::OwnerNotFound => Self::OwnerNotFound,
            GitHubTokenCheckFailure::RepositoryNotVisible => Self::RepositoryNotVisible,
            GitHubTokenCheckFailure::RepositoryMoved => Self::RepositoryMoved,
            GitHubTokenCheckFailure::RateLimited => Self::RateLimited,
            GitHubTokenCheckFailure::Unreachable => Self::Unreachable,
            GitHubTokenCheckFailure::Unexpected => Self::AnswerUnusable,
        }
    }
}

fn refuse(refusal: GitHubTokenRefusal) -> CoreError {
    CoreError::GitHubTokenRefused(refusal)
}

/// Reads and writes every stored token. Blocking file access.
#[derive(Debug, Clone)]
pub struct GitHubTokenStore {
    directory: PathBuf,
    /// One change at a time, from the file to the connection.
    changing: Arc<Mutex<()>>,
}

/// The document exists but could not be read or written. Deliberately says
/// nothing about its content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the stored GitHub access tokens could not be read or written")]
pub struct GitHubTokenStoreError;

impl GitHubTokenStore {
    pub fn new(state_directory: &Path) -> Self {
        Self {
            directory: state_directory.join(GITHUB_TOKENS_DIRECTORY),
            changing: Arc::default(),
        }
    }

    fn file(&self) -> PathBuf {
        self.directory.join(GITHUB_TOKENS_FILE)
    }

    pub fn load(&self) -> Result<Vec<GitHubStoredToken>, GitHubTokenStoreError> {
        let bytes =
            termloop_platform::read_bounded_file_if_present(&self.file(), DOCUMENT_MAX_BYTES)
                .map_err(|_| GitHubTokenStoreError)?
                .map(zeroize::Zeroizing::new);
        match bytes {
            None => Ok(Vec::new()),
            Some(bytes) => stored_tokens_from_private_document(&bytes).ok_or(GitHubTokenStoreError),
        }
    }

    pub fn save(&self, tokens: &[GitHubStoredToken]) -> Result<(), GitHubTokenStoreError> {
        if tokens.is_empty() {
            return termloop_platform::remove_file_if_present(&self.file())
                .map(|_| ())
                .map_err(|_| GitHubTokenStoreError);
        }
        let document = stored_tokens_to_private_document(tokens).ok_or(GitHubTokenStoreError)?;
        termloop_platform::ensure_private_directory(&self.directory)
            .and_then(|()| termloop_platform::atomic_replace_private_file(&self.file(), &document))
            .map_err(|_| GitHubTokenStoreError)
    }
}

fn same_owner(token: &GitHubStoredToken, owner: &str) -> bool {
    token.account().owner.eq_ignore_ascii_case(owner)
}

/// Where the tokens are and who uses them.
#[derive(Clone)]
struct TokenParts {
    app: GitHubAppConnection,
    store: GitHubTokenStore,
}

impl TokenParts {
    /// Stores each of `added` for its owner and lets them act, in that order:
    /// all or none.
    fn keep(
        &self,
        added: Vec<GitHubStoredToken>,
        still_wanted: impl FnOnce(&[GitHubStoredToken]) -> bool,
    ) -> Result<(), GitHubTokenRefusal> {
        let _one = self
            .store
            .changing
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.app.stored_tokens_unreadable() {
            return Err(GitHubTokenRefusal::StoredUnreadable);
        }
        let mut tokens = self.app.stored_tokens();
        if !still_wanted(&tokens) {
            return Err(GitHubTokenRefusal::Changed);
        }
        tokens.retain(|known| {
            !added
                .iter()
                .any(|token| same_owner(known, &token.account().owner))
        });
        tokens.extend(added.iter().cloned());
        self.store
            .save(&tokens)
            .map_err(|_| GitHubTokenRefusal::StorageFailed)?;
        for token in added {
            self.app.use_stored_token(token);
        }
        Ok(())
    }

    fn token_json(&self, owner: &str) -> Value {
        self.app
            .stored_token_statuses()
            .iter()
            .find(|status| status.account.owner.eq_ignore_ascii_case(owner))
            .map_or(Value::Null, token_json)
    }
}

/// Exactly what a client may know of a stored token.
pub(super) fn token_json(status: &GitHubTokenStatus) -> Value {
    let account = &status.account;
    let mut row = json!({
        "owner": account.owner,
        "accountLogin": account.login,
        "kind": account.kind,
        "addedAtEpochMs": account.added_at_epoch_ms,
        "state": match status.state {
            GitHubTokenState::Accepted => "accepted",
            GitHubTokenState::Rejected => "rejected",
            GitHubTokenState::Expired => "expired",
        },
        "repositories": status
            .repositories
            .iter()
            .map(|seen| {
                let mut row = json!({
                    "repository": seen.repository,
                    "permissions": seen.permissions,
                });
                if seen.public {
                    row["public"] = true.into();
                }
                row
            })
            .collect::<Vec<_>>(),
    });
    if let Some(expires) = account.expires_at_epoch_ms {
        row["expiresAtEpochMs"] = expires.into();
    }
    if status.only_public {
        row["onlyPublicRepositories"] = true.into();
    }
    row
}

pub struct GitHubTokenAddition {
    parts: TokenParts,
    owner: String,
    repository: Option<GitHubRepository>,
    projects: TokenProjects,
    token: zeroize::Zeroizing<Vec<u8>>,
}

pub struct GitHubTokenRecheck {
    parts: TokenParts,
    owner: String,
    repository: Option<GitHubRepository>,
}

pub struct GitHubTokenRemoval {
    parts: TokenParts,
    owner: String,
}

/// Every Project's id and folder, to be read once outside the core lock.
pub(super) struct TokenProjects(Vec<(String, PathBuf)>);

impl TokenProjects {
    /// Blocking: reads each Project's Git configuration.
    pub(super) fn repositories(&self) -> Vec<(&str, GitHubRepository)> {
        self.0
            .iter()
            .filter_map(|(id, folder)| {
                Some((id.as_str(), observe_project_github_repository(folder).ok()?))
            })
            .collect()
    }
}

/// Takes the token out of `params`, so that no copy outlives its plan.
fn token_param(params: &mut Value) -> Result<zeroize::Zeroizing<Vec<u8>>, CoreError> {
    let token = match params.get_mut("token").map(Value::take) {
        Some(Value::String(token)) => zeroize::Zeroizing::new(token.into_bytes()),
        _ => return Err(CoreError::InvalidParams("token".into())),
    };
    // Copied with a stray line end or space around it more often than not.
    Ok(zeroize::Zeroizing::new(token.trim_ascii().to_vec()))
}

fn owner_param(params: &Value) -> Result<String, CoreError> {
    let owner = required_string(params, "owner")?;
    if valid_owner(&owner) {
        Ok(owner)
    } else {
        Err(CoreError::InvalidParams("owner".into()))
    }
}

/// `owner`, or a repository in any form Add project takes.
fn owner_or_repository(raw: &str) -> Result<(String, Option<GitHubRepository>), CoreError> {
    let raw = raw.trim();
    if valid_owner(raw) {
        return Ok((raw.to_owned(), None));
    }
    let name = GitHubRepositoryName::parse(raw)?;
    Ok((
        name.owner().to_owned(),
        Some(GitHubRepository {
            owner: name.owner().to_owned(),
            name: name.name().to_owned(),
        }),
    ))
}

impl CoreRuntime {
    /// Lets the GitHub client use the tokens stored under `state_directory`.
    /// Call it once that client exists, before anything uses it. `Err` when
    /// tokens are stored but unreadable: GitHub work outside the App then
    /// fails until they are removed.
    pub fn configure_github_tokens(
        &mut self,
        state_directory: &Path,
    ) -> Result<(), GitHubTokenStoreError> {
        let Some(github) = &self.github_client else {
            return Ok(());
        };
        let store = GitHubTokenStore::new(state_directory);
        let loaded = store.load();
        self.github_app.tokens = Some(store);
        match loaded {
            Ok(tokens) => {
                github.app().use_stored_tokens(tokens);
                Ok(())
            }
            Err(error) => {
                github.app().mark_stored_tokens_unreadable();
                Err(error)
            }
        }
    }

    /// The App and the stored tokens the GitHub client acts with.
    pub fn github_app_connection(&self) -> Option<GitHubAppConnection> {
        self.github_client
            .as_ref()
            .map(|github| github.app().clone())
    }

    fn github_token_parts(&self) -> Result<TokenParts, CoreError> {
        self.github_app_connection()
            .zip(self.github_app.tokens.clone())
            .map(|(app, store)| TokenParts { app, store })
            .ok_or(refuse(GitHubTokenRefusal::Unavailable))
    }

    pub(super) fn token_projects(&self) -> TokenProjects {
        TokenProjects(
            self.store
                .projects()
                .iter()
                .map(|project| (project.id.clone(), PathBuf::from(&project.folder_path)))
                .collect(),
        )
    }

    /// `params` is consumed: the token in it is wiped with the plan.
    pub fn plan_github_token_addition(
        &self,
        mut params: Value,
    ) -> Result<GitHubTokenAddition, CoreError> {
        let token = token_param(&mut params)?;
        let (owner, repository) = owner_or_repository(&required_string(&params, "repository")?)?;
        Ok(GitHubTokenAddition {
            parts: self.github_token_parts()?,
            owner,
            repository,
            projects: self.token_projects(),
            token,
        })
    }

    pub fn plan_github_token_recheck(
        &self,
        params: &Value,
    ) -> Result<GitHubTokenRecheck, CoreError> {
        let owner = owner_param(params)?;
        let repository = match params.get("repository").and_then(Value::as_str) {
            None => None,
            Some(raw) => match owner_or_repository(raw)? {
                (named, Some(repository)) if named.eq_ignore_ascii_case(&owner) => Some(repository),
                _ => return Err(CoreError::InvalidParams("repository".into())),
            },
        };
        Ok(GitHubTokenRecheck {
            parts: self.github_token_parts()?,
            owner,
            repository,
        })
    }

    pub fn plan_github_token_removal(
        &self,
        params: &Value,
    ) -> Result<GitHubTokenRemoval, CoreError> {
        Ok(GitHubTokenRemoval {
            parts: self.github_token_parts()?,
            owner: owner_param(params)?,
        })
    }
}

impl GitHubTokenAddition {
    /// Blocking: asks GitHub, only reading, and writes the private document.
    /// Never call under the core lock. The token acts only once it is stored.
    pub fn execute(mut self) -> Result<Value, CoreError> {
        // Without a repository named, one of the owner's own Projects says
        // what the token can do there.
        let repository = self.repository.take().or_else(|| {
            self.projects
                .repositories()
                .into_iter()
                .map(|(_, repository)| repository)
                .find(|repository| repository.owner.eq_ignore_ascii_case(&self.owner))
        });
        let token = self
            .parts
            .app
            .check_token(
                &self.owner,
                repository.as_ref(),
                std::mem::take(&mut *self.token),
                CHECK_DEADLINE,
            )
            .map_err(|failure| refuse(failure.into()))?;
        self.parts.keep(vec![token], |_| true).map_err(refuse)?;
        Ok(json!({ "token": self.parts.token_json(&self.owner) }))
    }
}

impl GitHubTokenRecheck {
    /// Blocking: asks GitHub, only reading. Never call under the core lock.
    pub fn execute(self) -> Result<Value, CoreError> {
        let app = &self.parts.app;
        if app.stored_tokens_unreadable() {
            return Err(refuse(GitHubTokenRefusal::StoredUnreadable));
        }
        let token = app
            .check_stored_token(&self.owner, self.repository.as_ref(), CHECK_DEADLINE)
            .map_err(|failure| refuse(failure.into()))?
            .ok_or(refuse(GitHubTokenRefusal::NotStored))?;
        let checked = token.clone();
        self.parts
            .keep(vec![token], |known| {
                // Another owner may have the very same token.
                known.iter().any(|known| {
                    same_owner(known, &checked.account().owner) && known.same_token(&checked)
                })
            })
            .map_err(refuse)?;
        Ok(json!({ "token": self.parts.token_json(&self.owner) }))
    }
}

impl GitHubTokenRemoval {
    /// Blocking file access. The token keeps acting when it could not be
    /// deleted: a restart would bring it back. Unreadable tokens go together,
    /// since nobody knows whose they are.
    pub fn execute(self) -> Result<Value, CoreError> {
        let TokenParts { app, store } = &self.parts;
        let _one = store
            .changing
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let all_gone = app.stored_tokens_unreadable();
        let mut tokens = app.stored_tokens();
        let before = tokens.len();
        tokens.retain(|known| !same_owner(known, &self.owner));
        if tokens.len() == before && !all_gone {
            return Ok(json!({ "removed": false }));
        }
        store
            .save(&tokens)
            .map_err(|_| refuse(GitHubTokenRefusal::RemoveFailed))?;
        if all_gone {
            app.use_stored_tokens(Vec::new());
        } else {
            app.forget_stored_token(&self.owner);
        }
        Ok(json!({ "removed": true }))
    }
}

#[cfg(test)]
mod tests;
