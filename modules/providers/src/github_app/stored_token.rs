//! Access tokens an admin stored, one per repository owner: what may be shown
//! of one, what never may, and what GitHub said about it while it was used.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};
use termloop_platform::SecureSecret;
use zeroize::{Zeroize, Zeroizing};

use super::registration::valid_owner_login;
use super::repository_listing::{PrivateRepositories, TokenView};
use super::{
    AppAccess, CACHED_REPOSITORIES_MAX, GitHubAppConnection, GitHubAppFailure, repository_key,
};
use crate::pull_request_verdicts::valid_repository;
use crate::{GitHubRepository, GitHubSuppression};

const STORED_VERSION: u32 = 1;
const TOKENS_MAX: usize = 100;
const TOKEN_MAX_BYTES: usize = 512;
/// How long a rejected token is not tried again. GitHub hardly ever takes one
/// back, but a wrong answer of its own must not end the work for good.
const REJECTED_PAUSE_MS: u64 = 5 * 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitHubTokenKind {
    FineGrained,
    Classic,
}

/// A repository permission, as GitHub names it on a fine-grained token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitHubTokenPermission {
    Contents,
    PullRequests,
    CommitStatuses,
    Checks,
    Actions,
    Workflows,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitHubPermissionAccess {
    Read,
    Write,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitHubPermissionState {
    Works,
    Missing,
    /// GitHub does not say before it is used.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GitHubTokenPermissionCheck {
    pub permission: GitHubTokenPermission,
    pub access: GitHubPermissionAccess,
    pub state: GitHubPermissionState,
}

/// The public facts of a stored token. Logins come from GitHub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubTokenAccount {
    /// Whose repositories it is used for.
    pub owner: String,
    /// The account GitHub shows for everything done with it.
    pub login: String,
    pub id: u64,
    pub kind: GitHubTokenKind,
    pub added_at_epoch_ms: u64,
    pub expires_at_epoch_ms: Option<u64>,
}

/// A checked token. Only its account is ever printed.
#[derive(Clone)]
pub struct GitHubStoredToken {
    account: GitHubTokenAccount,
    secret: Arc<SecureSecret>,
    /// `owner/name` it was last checked against, and what GitHub said.
    checked: Option<(String, Vec<GitHubTokenPermissionCheck>)>,
    /// Not stored: GitHub is asked again after a restart.
    view: TokenView,
}

impl std::fmt::Debug for GitHubStoredToken {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GitHubStoredToken")
            .field("account", &self.account)
            .finish_non_exhaustive()
    }
}

impl GitHubStoredToken {
    /// `None` unless everything is well-formed.
    pub fn new(
        account: GitHubTokenAccount,
        secret: Arc<SecureSecret>,
        checked: Option<(String, Vec<GitHubTokenPermissionCheck>)>,
    ) -> Option<Self> {
        let owner_of = |slug: &str| GitHubRepository::from_slug(slug).map(|found| found.owner);
        (valid_owner_login(&account.owner)
            && valid_owner_login(&account.login)
            && account.id > 0
            && valid_token(secret.expose())
            && checked.as_ref().is_none_or(|(repository, _)| {
                owner_of(repository).is_some_and(|owner| owner.eq_ignore_ascii_case(&account.owner))
            }))
        .then_some(Self {
            account,
            secret,
            checked,
            view: TokenView::default(),
        })
    }

    pub(super) fn with_view(self, view: TokenView) -> Self {
        Self { view, ..self }
    }

    pub fn account(&self) -> &GitHubTokenAccount {
        &self.account
    }

    pub fn checked_repository(&self) -> Option<&str> {
        self.checked
            .as_ref()
            .map(|(repository, _)| repository.as_str())
    }

    /// Whether both are the very same token, checked at whatever time.
    pub fn same_token(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.secret, &other.secret)
    }

    pub(super) fn secret(&self) -> Arc<SecureSecret> {
        self.secret.clone()
    }
}

pub(super) fn valid_token(token: &[u8]) -> bool {
    !token.is_empty() && token.len() <= TOKEN_MAX_BYTES && token.iter().all(u8::is_ascii_graphic)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct StoredDocument {
    version: u32,
    tokens: Vec<StoredToken>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct StoredToken {
    owner: String,
    login: String,
    account_id: u64,
    kind: GitHubTokenKind,
    added_at_epoch_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expires_at_epoch_ms: Option<u64>,
    token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    checked_repository: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    permissions: Vec<GitHubTokenPermissionCheck>,
}

impl Drop for StoredToken {
    fn drop(&mut self) {
        self.token.zeroize();
    }
}

/// The private-state document. It holds the secrets: only for a file the
/// daemon's OS user alone can read.
pub fn stored_tokens_to_private_document(
    tokens: &[GitHubStoredToken],
) -> Option<Zeroizing<Vec<u8>>> {
    if tokens.len() > TOKENS_MAX {
        return None;
    }
    let tokens = tokens
        .iter()
        .map(|token| {
            let (checked_repository, permissions) = token.checked.clone().unzip();
            Some(StoredToken {
                owner: token.account.owner.clone(),
                login: token.account.login.clone(),
                account_id: token.account.id,
                kind: token.account.kind,
                added_at_epoch_ms: token.account.added_at_epoch_ms,
                expires_at_epoch_ms: token.account.expires_at_epoch_ms,
                token: String::from_utf8(token.secret.expose().to_vec()).ok()?,
                checked_repository,
                permissions: permissions.unwrap_or_default(),
            })
        })
        .collect::<Option<Vec<_>>>()?;
    serde_json::to_vec(&StoredDocument {
        version: STORED_VERSION,
        tokens,
    })
    .ok()
    .map(Zeroizing::new)
}

/// All or nothing: a token that cannot be used is never quietly left out.
pub fn stored_tokens_from_private_document(bytes: &[u8]) -> Option<Vec<GitHubStoredToken>> {
    let document: StoredDocument = serde_json::from_slice(bytes).ok()?;
    if document.version != STORED_VERSION || document.tokens.len() > TOKENS_MAX {
        return None;
    }
    document
        .tokens
        .into_iter()
        .map(|mut stored| {
            let secret = SecureSecret::new(std::mem::take(&mut stored.token).into_bytes())?;
            let permissions = std::mem::take(&mut stored.permissions);
            GitHubStoredToken::new(
                GitHubTokenAccount {
                    owner: std::mem::take(&mut stored.owner),
                    login: std::mem::take(&mut stored.login),
                    id: stored.account_id,
                    kind: stored.kind,
                    added_at_epoch_ms: stored.added_at_epoch_ms,
                    expires_at_epoch_ms: stored.expires_at_epoch_ms,
                },
                Arc::new(secret),
                stored
                    .checked_repository
                    .take()
                    .map(|repository| (repository, permissions)),
            )
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitHubTokenState {
    Accepted,
    Rejected,
    Expired,
}

/// What a client may know of a stored token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubTokenStatus {
    pub account: GitHubTokenAccount,
    pub state: GitHubTokenState,
    /// GitHub shows this fine-grained token no private repository of the
    /// owner. There may be none, or it was given access to none.
    pub only_public: bool,
    pub repositories: Vec<GitHubTokenRepositoryStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubTokenRepositoryStatus {
    /// `owner/name`.
    pub repository: String,
    /// Known to be public: reads that work there prove no access.
    pub public: bool,
    pub permissions: Vec<GitHubTokenPermissionCheck>,
}

type Permissions = HashMap<(GitHubTokenPermission, GitHubPermissionAccess), GitHubPermissionState>;

/// What GitHub said while the token was used, in memory only.
#[derive(Default)]
struct Observed {
    rejected_at_epoch_ms: Option<u64>,
    repositories: BTreeMap<String, Permissions>,
    view: TokenView,
}

/// One stored token in use.
pub(super) struct ReadyToken {
    stored: GitHubStoredToken,
    suppression: GitHubSuppression,
    observed: Mutex<Observed>,
}

impl ReadyToken {
    fn new(stored: GitHubStoredToken) -> Self {
        let mut observed = Observed {
            view: stored.view.clone(),
            ..Observed::default()
        };
        if let Some((repository, checks)) = &stored.checked {
            observed.repositories.insert(
                repository.to_ascii_lowercase(),
                checks
                    .iter()
                    .map(|check| ((check.permission, check.access), check.state))
                    .collect(),
            );
        }
        Self {
            stored,
            suppression: GitHubSuppression::default(),
            observed: Mutex::new(observed),
        }
    }

    fn observed(&self) -> MutexGuard<'_, Observed> {
        self.observed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn owner(&self) -> &str {
        &self.stored.account.owner
    }

    pub(super) fn kind(&self) -> GitHubTokenKind {
        self.stored.account.kind
    }

    /// Whether both owners were given the same token, also after a restart.
    pub(super) fn same_secret(&self, other: &Self) -> bool {
        self.stored.secret.expose() == other.stored.secret.expose()
    }

    pub(super) fn private_repositories(&self) -> PrivateRepositories {
        self.observed().view.private
    }

    pub(super) fn sees_only_public(&self) -> bool {
        self.kind() == GitHubTokenKind::FineGrained
            && self.private_repositories() == PrivateRepositories::NoneSeen
    }

    pub(super) fn note_view(&self, view: TokenView) {
        self.observed().view = view;
    }

    pub(super) fn account_id(&self) -> u64 {
        self.stored.account.id
    }

    pub(super) fn suppression(&self) -> GitHubSuppression {
        self.suppression.clone()
    }

    fn state(&self, now: u64) -> GitHubTokenState {
        if self
            .stored
            .account
            .expires_at_epoch_ms
            .is_some_and(|expires| expires <= now)
        {
            GitHubTokenState::Expired
        } else if self.observed().rejected_at_epoch_ms.is_some() {
            GitHubTokenState::Rejected
        } else {
            GitHubTokenState::Accepted
        }
    }

    /// The secret, unless GitHub no longer accepts it.
    pub(super) fn usable(&self, now: u64) -> Result<Arc<SecureSecret>, GitHubAppFailure> {
        let paused = self
            .observed()
            .rejected_at_epoch_ms
            .is_some_and(|at| now.saturating_sub(at) < REJECTED_PAUSE_MS);
        if paused || self.state(now) == GitHubTokenState::Expired {
            return Err(GitHubAppFailure::TokenRejected);
        }
        Ok(self.stored.secret())
    }

    pub(super) fn reject(&self, now: u64) {
        self.observed().rejected_at_epoch_ms = Some(now);
    }

    pub(super) fn note_success(&self, repository_key: &str, access: AppAccess) {
        self.note(repository_key, |known| {
            for needed in access.token_permissions() {
                known.insert(*needed, GitHubPermissionState::Works);
            }
        });
        self.observed().rejected_at_epoch_ms = None;
    }

    /// GitHub names no permission: it is one of those the call needs and that
    /// is not known to work.
    pub(super) fn note_refusal(&self, repository_key: &str, access: AppAccess) {
        let needed = access.token_permissions();
        self.note(repository_key, |known| {
            let works = |needed| known.get(needed).copied() == Some(GitHubPermissionState::Works);
            let suspects = needed
                .iter()
                .filter(|needed| !works(needed))
                .copied()
                .collect::<Vec<_>>();
            // Everything worked before, so one of several was taken away.
            let state = if suspects.len() == 1 || needed.len() == 1 {
                GitHubPermissionState::Missing
            } else {
                GitHubPermissionState::Unknown
            };
            let changed = if suspects.is_empty() {
                needed.to_vec()
            } else {
                suspects
            };
            for permission in changed {
                known.insert(permission, state);
            }
        });
    }

    fn note(&self, repository_key: &str, change: impl FnOnce(&mut Permissions)) {
        let mut observed = self.observed();
        if observed.repositories.len() >= CACHED_REPOSITORIES_MAX
            && !observed.repositories.contains_key(repository_key)
        {
            observed.repositories.clear();
        }
        change(
            observed
                .repositories
                .entry(repository_key.to_owned())
                .or_default(),
        );
    }

    /// What is known of one permission on one repository.
    pub(super) fn permission(
        &self,
        repository: &GitHubRepository,
        permission: GitHubTokenPermission,
        access: GitHubPermissionAccess,
    ) -> GitHubPermissionState {
        self.observed()
            .repositories
            .get(&repository_key(repository))
            .and_then(|known| known.get(&(permission, access)).copied())
            .unwrap_or(GitHubPermissionState::Unknown)
    }

    fn status(&self, now: u64) -> GitHubTokenStatus {
        let state = self.state(now);
        let checked = self.stored.checked_repository();
        let only_public = self.sees_only_public();
        let observed = self.observed();
        let repositories = observed
            .repositories
            .iter()
            .map(|(key, known)| {
                let name = checked
                    .filter(|checked| checked.eq_ignore_ascii_case(key))
                    .unwrap_or(key);
                GitHubTokenRepositoryStatus {
                    repository: name.to_owned(),
                    public: observed.view.public.contains(key),
                    permissions: rows(known),
                }
            })
            .collect();
        GitHubTokenStatus {
            account: self.stored.account.clone(),
            state,
            only_public,
            repositories,
        }
    }
}

/// Every permission TermLoop asks for, in the order the dashboard lists them.
pub(super) const ASKED_PERMISSIONS: [(GitHubTokenPermission, GitHubPermissionAccess); 9] = [
    (
        GitHubTokenPermission::Contents,
        GitHubPermissionAccess::Read,
    ),
    (
        GitHubTokenPermission::Contents,
        GitHubPermissionAccess::Write,
    ),
    (
        GitHubTokenPermission::PullRequests,
        GitHubPermissionAccess::Read,
    ),
    (
        GitHubTokenPermission::PullRequests,
        GitHubPermissionAccess::Write,
    ),
    (
        GitHubTokenPermission::CommitStatuses,
        GitHubPermissionAccess::Read,
    ),
    (
        GitHubTokenPermission::CommitStatuses,
        GitHubPermissionAccess::Write,
    ),
    (GitHubTokenPermission::Checks, GitHubPermissionAccess::Read),
    (GitHubTokenPermission::Actions, GitHubPermissionAccess::Read),
    (
        GitHubTokenPermission::Workflows,
        GitHubPermissionAccess::Write,
    ),
];

fn rows(known: &Permissions) -> Vec<GitHubTokenPermissionCheck> {
    ASKED_PERMISSIONS
        .iter()
        .map(|&(permission, access)| GitHubTokenPermissionCheck {
            permission,
            access,
            state: known
                .get(&(permission, access))
                .copied()
                .unwrap_or(GitHubPermissionState::Unknown),
        })
        .collect()
}

#[derive(Default)]
pub(super) struct TokenSlot {
    /// Tokens are stored but cannot be read, so nobody knows for which
    /// owners: where the App does not act, nothing does.
    unreadable: bool,
    by_owner: BTreeMap<String, Arc<ReadyToken>>,
}

impl TokenSlot {
    pub(super) fn owners(&self) -> Vec<&String> {
        self.by_owner.keys().collect()
    }

    pub(super) fn all(&self) -> impl Iterator<Item = Arc<ReadyToken>> {
        self.by_owner.values().cloned()
    }

    pub(super) fn of(&self, owner: &str) -> Result<Option<Arc<ReadyToken>>, GitHubAppFailure> {
        if self.unreadable {
            return Err(GitHubAppFailure::TokenRejected);
        }
        Ok(self.by_owner.get(&owner.to_ascii_lowercase()).cloned())
    }
}

impl GitHubAppConnection {
    /// Replaces every stored token with these.
    pub fn use_stored_tokens(&self, tokens: Vec<GitHubStoredToken>) {
        *self.tokens() = TokenSlot {
            unreadable: false,
            by_owner: tokens
                .into_iter()
                .map(|token| {
                    (
                        token.account.owner.to_ascii_lowercase(),
                        Arc::new(ReadyToken::new(token)),
                    )
                })
                .collect(),
        };
    }

    /// Adds or replaces the token of its owner; the others go on as they are.
    pub fn use_stored_token(&self, token: GitHubStoredToken) {
        self.tokens().by_owner.insert(
            token.account.owner.to_ascii_lowercase(),
            Arc::new(ReadyToken::new(token)),
        );
    }

    /// Whether there is an App or a stored token at all, usable or not.
    pub fn may_act(&self) -> bool {
        self.identity().is_some()
            || self.is_unusable()
            || self.stored_tokens_unreadable()
            || !self.tokens().by_owner.is_empty()
    }

    /// Whether a token acts for `owner` where the App does not, or nobody can
    /// tell.
    pub(crate) fn may_have_stored_token(&self, owner: &str) -> bool {
        !matches!(self.tokens().of(owner), Ok(None))
    }

    /// Drops the token of `owner`; whether there was one.
    pub fn forget_stored_token(&self, owner: &str) -> bool {
        self.tokens()
            .by_owner
            .remove(&owner.to_ascii_lowercase())
            .is_some()
    }

    pub fn mark_stored_tokens_unreadable(&self) {
        *self.tokens() = TokenSlot {
            unreadable: true,
            by_owner: BTreeMap::new(),
        };
    }

    pub fn stored_tokens_unreadable(&self) -> bool {
        self.tokens().unreadable
    }

    /// The stored tokens with their secrets, only for the private document.
    pub fn stored_tokens(&self) -> Vec<GitHubStoredToken> {
        self.tokens()
            .by_owner
            .values()
            .map(|token| token.stored.clone())
            .collect()
    }

    pub fn stored_token_statuses(&self) -> Vec<GitHubTokenStatus> {
        let now = self.api.now_epoch_ms();
        self.tokens()
            .by_owner
            .values()
            .map(|token| token.status(now))
            .collect()
    }

    /// GitHub refused a push made with the stored token of `repository`'s
    /// owner; whether that is who pushes there.
    pub fn note_refused_push(
        &self,
        repository: &GitHubRepository,
        permission: GitHubTokenPermission,
    ) -> bool {
        if !valid_repository(repository) {
            return false;
        }
        // The App is asked first, and its installation was just looked up.
        let Ok(super::Acting::Token(token)) =
            self.acting(repository, super::GITHUB_APP_REQUEST_TIMEOUT)
        else {
            return false;
        };
        token.note(&repository_key(repository), |known| {
            known.insert(
                (permission, GitHubPermissionAccess::Write),
                GitHubPermissionState::Missing,
            );
        });
        true
    }
}

#[cfg(test)]
mod tests;
