//! The server's own GitHub App.
//!
//! A company that hosts TermLoop Teams owns one GitHub App whose private key
//! exists only on its server. Where that App is installed, the daemon acts as
//! the App: it signs a short-lived JWT, finds the repository's installation,
//! and mints an installation access token restricted to that one repository
//! and to the permissions one kind of call needs. The token then reaches `gh`
//! like any other: through the child's `GH_TOKEN`, never argv.
//!
//! An admin can also store an access token for a repository owner
//! (`stored_token`), which acts where the App does not.
//!
//! Which identity acts is decided per repository and never mixed:
//!
//! - the App is installed, or whether it is could not be established (GitHub
//!   unreachable, the key refused, the stored App unreadable): the App or a
//!   typed failure;
//! - else, a token is stored for the owner: that token or a typed failure,
//!   also when GitHub rejects it;
//! - else: the personal `gh` login, exactly as without this module.
//!
//! The App's tokens, their expiry, and installation answers live in memory
//! only and are dropped with the App. Durable storage of the App and of
//! stored tokens belongs to core.

mod agent_request;
mod api;
mod change_push;
mod jwt;
mod manifest;
mod pull_request_open;
mod registration;
mod repository_listing;
mod stored_token;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
mod token_check;
mod token_discovery;

pub use agent_request::{AgentGitHubAction, AgentGitHubAnswer, AgentGitHubRequest};
pub use api::{
    GitHubAppApi, GitHubAppApiFailure, GitHubAppApiMethod, GitHubAppApiRequest,
    GitHubAppApiResponse,
};
pub use change_push::{GitHubAppBotAuthor, GitHubAppContentsAccess, LivePullRequest};
pub use manifest::{GitHubAppManifest, GitHubAppManifestError};
pub use pull_request_open::{NewPullRequest, OpenedPullRequest};
pub use registration::{GitHubAppIdentity, GitHubAppRegistration};
pub use repository_listing::{
    GitHubListedRepository, GitHubRepositoryList, GitHubRepositorySource,
};
pub use stored_token::{
    GitHubPermissionAccess, GitHubPermissionState, GitHubStoredToken, GitHubTokenAccount,
    GitHubTokenKind, GitHubTokenPermission, GitHubTokenPermissionCheck,
    GitHubTokenRepositoryStatus, GitHubTokenState, GitHubTokenStatus,
    stored_tokens_from_private_document, stored_tokens_to_private_document,
};
pub use token_check::GitHubTokenCheckFailure;
pub use token_discovery::{GitHubDiscoveredRepository, GitHubDiscoveredToken};

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use termloop_platform::{MonotonicDeadline, SecureSecret};

use crate::pull_request_verdicts::valid_repository;
use crate::{
    GitHubClient, GitHubRepository, GitHubSuppression, GitHubWriteFailure, ProviderFailure,
    parse_rfc3339_epoch_ms,
};
use api::HttpsGitHubAppApi;
use jwt::AppSigner;
use stored_token::{ReadyToken, TokenSlot};

/// One request to GitHub's App API; a call may need two before its own.
pub const GITHUB_APP_REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// An installation token is not used in the last part of its (one hour) life.
pub const INSTALLATION_TOKEN_EXPIRY_MARGIN_MS: u64 = 5 * 60_000;
/// GitHub's own maximum; a server clock that runs behind never extends it.
const INSTALLATION_TOKEN_LIFETIME_MAX_MS: u64 = 60 * 60_000;
/// How long "installed" is believed before GitHub is asked again.
pub const INSTALLATION_PRESENT_TTL_MS: u64 = 10 * 60_000;
/// How long "not installed" is: short, so a new installation is used soon.
pub const INSTALLATION_ABSENT_TTL_MS: u64 = 30_000;
/// The pause after GitHub rate-limits the App API without saying how long.
const RATE_LIMIT_PAUSE_MS: u64 = 5 * 60_000;
const RATE_LIMIT_PAUSE_MAX_MS: u64 = 30 * 60_000;
/// GitHub documents no length; its newer tokens are far longer than 40 bytes.
const INSTALLATION_TOKEN_MAX_BYTES: usize = 4 * 1024;
const CACHED_REPOSITORIES_MAX: usize = 256;

/// Why the App could not act. Fixed words: nothing GitHub answered, and no
/// credential, is ever carried.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum GitHubAppFailure {
    /// GitHub does not accept the App's key, or the stored App is unreadable.
    #[error("GitHub does not accept this server's App credentials")]
    Unauthorized,
    /// The App is installed but suspended, or lacks a permission.
    #[error("GitHub refused the App access to this repository")]
    Refused,
    /// GitHub does not accept the owner's stored access token, it expired, or
    /// the server cannot read its stored tokens.
    #[error("GitHub does not accept the access token stored for this owner")]
    TokenRejected,
    /// The stored access token lacks a permission, or its account may not do
    /// this.
    #[error("the access token stored for this owner may not do this on the repository")]
    TokenRefused,
    #[error("GitHub rate-limited this server")]
    RateLimited,
    #[error("GitHub did not answer in time")]
    Timeout,
    #[error("GitHub could not be reached")]
    Offline,
    #[error("GitHub's answer could not be read")]
    Malformed,
    #[error("GitHub could not answer")]
    Failed,
}

impl From<GitHubAppFailure> for ProviderFailure {
    fn from(failure: GitHubAppFailure) -> Self {
        match failure {
            GitHubAppFailure::Unauthorized | GitHubAppFailure::TokenRejected => Self::Unauthorized,
            GitHubAppFailure::RateLimited => Self::RateLimited,
            GitHubAppFailure::Timeout => Self::Timeout,
            GitHubAppFailure::Offline => Self::Offline,
            GitHubAppFailure::Malformed => Self::MalformedResponse,
            GitHubAppFailure::Refused
            | GitHubAppFailure::TokenRefused
            | GitHubAppFailure::Failed => Self::ProviderFailure,
        }
    }
}

impl From<GitHubAppFailure> for GitHubWriteFailure {
    fn from(failure: GitHubAppFailure) -> Self {
        match failure {
            GitHubAppFailure::Refused | GitHubAppFailure::TokenRefused => Self::PermissionDenied,
            other => Self::Provider(other.into()),
        }
    }
}

/// Who a request to one repository is made as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GitHubActor {
    /// The daemon OS user's own `gh` login.
    Personal,
    /// The server's GitHub App, by its App id.
    App(u64),
    /// The access token stored for the repository's owner, by the id of the
    /// GitHub account it belongs to.
    Token(u64),
}

/// Whether the App can act on one repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitHubAppInstallation {
    Installed,
    Suspended,
    NotInstalled,
}

/// One kind of call, which is also the most its token may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum AppAccess {
    CommitStatusWrite,
    CommentWrite,
    /// Open pull requests, each with its head commit's check rollup.
    PullRequestList,
    /// Merged or followed pull requests, without checks.
    PullRequestRead,
    CommitCompare,
    CommitChecksRead,
    JobLogRead,
    /// Pushing one commit to one repository.
    ContentsWrite,
    /// Opening one pull request.
    PullRequestOpen,
    /// Issues and the conversation of pull requests, for an agent.
    IssueRead,
    IssueWrite,
}

impl AppAccess {
    fn permissions(self) -> Value {
        match self {
            Self::CommitStatusWrite => json!({ "statuses": "write" }),
            // A pull request's conversation comments fall under this
            // permission as well as under Issues, which the App never has.
            Self::CommentWrite | Self::PullRequestOpen | Self::IssueWrite => {
                json!({ "pull_requests": "write" })
            }
            Self::IssueRead => json!({ "pull_requests": "read", "metadata": "read" }),
            // GitHub fails the whole answer when one field may not be read.
            Self::PullRequestList => json!({
                "pull_requests": "read",
                "contents": "read",
                "checks": "read",
                "statuses": "read",
                "metadata": "read",
            }),
            Self::PullRequestRead => json!({
                "pull_requests": "read",
                "contents": "read",
                "metadata": "read",
            }),
            Self::CommitCompare => json!({ "contents": "read", "metadata": "read" }),
            Self::CommitChecksRead => json!({
                "checks": "read",
                "statuses": "read",
                "actions": "read",
                "contents": "read",
                "metadata": "read",
            }),
            Self::JobLogRead => json!({ "actions": "read", "metadata": "read" }),
            Self::ContentsWrite => json!({ "contents": "write" }),
        }
    }
}

/// The App and the stored tokens behind one [`GitHubClient`] and all its
/// clones. Without either it is inert.
#[derive(Clone)]
pub struct GitHubAppConnection {
    slot: Arc<Mutex<AppSlot>>,
    tokens: Arc<Mutex<TokenSlot>>,
    api: Arc<dyn GitHubAppApi>,
}

#[derive(Clone)]
enum AppSlot {
    Absent,
    /// An App is stored but cannot be used. Never treated as absent: that
    /// would quietly put a person's name on the App's writes.
    Unusable,
    Ready(Arc<ReadyApp>),
}

pub(crate) struct ReadyApp {
    identity: GitHubAppIdentity,
    signer: AppSigner,
    cache: Mutex<AppCache>,
}

#[derive(Default)]
struct AppCache {
    installations: HashMap<String, CachedInstallation>,
    tokens: HashMap<(String, AppAccess), CachedToken>,
    /// Rate-limit pauses of the installation of one owner, kept apart from
    /// the personal login's.
    suppressions: HashMap<String, GitHubSuppression>,
    paused_until_epoch_ms: Option<u64>,
    /// The account id of the App's own bot, which never changes.
    bot_user_id: Option<u64>,
}

#[derive(Clone, Copy)]
struct CachedInstallation {
    /// `None`: not installed.
    found: Option<Installation>,
    asked_at_epoch_ms: u64,
    until_epoch_ms: u64,
}

#[derive(Clone, Copy)]
struct Installation {
    id: u64,
    suspended: bool,
    /// Its owner accepted that the App may push.
    contents_write: bool,
    /// And that it may open pull requests.
    pull_requests_write: bool,
}

struct CachedToken {
    token: Arc<SecureSecret>,
    until_epoch_ms: u64,
}

/// Who acts on one repository besides the personal login.
enum Acting {
    App(Arc<ReadyApp>, Installation),
    Token(Arc<ReadyToken>),
    Nobody,
}

/// Whose token a [`RepositoryToken`] is.
#[derive(Clone)]
enum TokenHolder {
    App(Arc<ReadyApp>),
    Stored(Arc<ReadyToken>),
}

/// A token for one repository, held by the client clone that acts with it.
#[derive(Clone)]
pub(crate) struct RepositoryToken {
    token: Arc<SecureSecret>,
    holder: TokenHolder,
    repository_key: String,
    access: AppAccess,
    taken_at_epoch_ms: u64,
}

impl RepositoryToken {
    pub(crate) fn secret(&self) -> &SecureSecret {
        &self.token
    }

    /// GitHub no longer accepts it: the App asks everything again, a stored
    /// token is rejected.
    pub(crate) fn forget(&self) {
        match &self.holder {
            TokenHolder::App(app) => app.forget(&self.repository_key),
            TokenHolder::Stored(stored) => stored.reject(self.taken_at_epoch_ms),
        }
    }

    /// GitHub accepted the token but refused what it was used for.
    pub(crate) fn refused(&self) {
        if let TokenHolder::Stored(stored) = &self.holder {
            stored.note_refusal(&self.repository_key, self.access);
        }
    }

    pub(crate) fn worked(&self) {
        if let TokenHolder::Stored(stored) = &self.holder {
            stored.note_success(&self.repository_key, self.access);
        }
    }

    fn actor(&self) -> GitHubActor {
        match &self.holder {
            TokenHolder::App(app) => GitHubActor::App(app.identity.app_id),
            TokenHolder::Stored(stored) => GitHubActor::Token(stored.account_id()),
        }
    }

    /// `status` as the typed failure of this token's holder.
    fn status_failure(&self, status: u16) -> GitHubAppFailure {
        match (&self.holder, status) {
            (TokenHolder::Stored(_), 401) => GitHubAppFailure::TokenRejected,
            (TokenHolder::Stored(_), 403) => GitHubAppFailure::TokenRefused,
            _ => status_failure(status),
        }
    }
}

fn repository_key(repository: &GitHubRepository) -> String {
    format!("{}/{}", repository.owner, repository.name).to_ascii_lowercase()
}

impl ReadyApp {
    fn cache(&self) -> MutexGuard<'_, AppCache> {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn forget(&self, repository_key: &str) {
        let mut cache = self.cache();
        cache.installations.remove(repository_key);
        cache.tokens.retain(|(known, _), _| known != repository_key);
    }

    fn suppression(&self, owner: &str) -> GitHubSuppression {
        let mut cache = self.cache();
        let key = owner.to_ascii_lowercase();
        if cache.suppressions.len() >= CACHED_REPOSITORIES_MAX
            && !cache.suppressions.contains_key(&key)
        {
            cache.suppressions.clear();
        }
        cache.suppressions.entry(key).or_default().clone()
    }
}

impl std::fmt::Debug for GitHubAppConnection {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GitHubAppConnection")
            .field("app", &self.identity())
            .field("tokens", &self.tokens().owners())
            .finish_non_exhaustive()
    }
}

impl Default for GitHubAppConnection {
    fn default() -> Self {
        Self::with_api(Arc::new(HttpsGitHubAppApi::default()))
    }
}

impl GitHubAppConnection {
    /// The same App logic over another transport; tests use a fake.
    pub fn with_api(api: Arc<dyn GitHubAppApi>) -> Self {
        Self {
            slot: Arc::new(Mutex::new(AppSlot::Absent)),
            tokens: Arc::default(),
            api,
        }
    }

    fn slot(&self) -> MutexGuard<'_, AppSlot> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn tokens(&self) -> MutexGuard<'_, TokenSlot> {
        self.tokens.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Acts as `registration` from the next call on.
    pub fn connect(&self, registration: &GitHubAppRegistration) -> Result<(), GitHubAppFailure> {
        let signer = AppSigner::from_pem(registration.private_key().expose())
            .ok_or(GitHubAppFailure::Unauthorized)?;
        *self.slot() = AppSlot::Ready(Arc::new(ReadyApp {
            identity: registration.identity().clone(),
            signer,
            cache: Mutex::default(),
        }));
        Ok(())
    }

    /// An App is stored but cannot be used: calls that would go out as the
    /// App fail instead of going out as a person.
    pub fn mark_unusable(&self) {
        *self.slot() = AppSlot::Unusable;
    }

    /// Back to the personal login; drops the key and every token.
    pub fn disconnect(&self) {
        *self.slot() = AppSlot::Absent;
    }

    pub fn identity(&self) -> Option<GitHubAppIdentity> {
        match &*self.slot() {
            AppSlot::Ready(app) => Some(app.identity.clone()),
            AppSlot::Absent | AppSlot::Unusable => None,
        }
    }

    pub fn is_unusable(&self) -> bool {
        matches!(&*self.slot(), AppSlot::Unusable)
    }

    /// The App to act as, or `None` when there is none at all.
    fn app(&self) -> Result<Option<Arc<ReadyApp>>, GitHubAppFailure> {
        match &*self.slot() {
            AppSlot::Absent => Ok(None),
            AppSlot::Unusable => Err(GitHubAppFailure::Unauthorized),
            AppSlot::Ready(app) => Ok(Some(app.clone())),
        }
    }

    /// Whether the App is installed on `repository`. Without an App, it is
    /// not. Blocking; never call under the core lock.
    pub fn installation_state(
        &self,
        repository: &GitHubRepository,
        timeout: Duration,
    ) -> Result<GitHubAppInstallation, GitHubAppFailure> {
        let Some(app) = self.app()? else {
            return Ok(GitHubAppInstallation::NotInstalled);
        };
        Ok(match self.installation(&app, repository, timeout)? {
            None => GitHubAppInstallation::NotInstalled,
            Some(installation) if installation.suspended => GitHubAppInstallation::Suspended,
            Some(_) => GitHubAppInstallation::Installed,
        })
    }

    /// The App where it is installed, else the owner's stored token. A
    /// suspended installation still belongs to the App.
    fn acting(
        &self,
        repository: &GitHubRepository,
        timeout: Duration,
    ) -> Result<Acting, GitHubAppFailure> {
        if let Some(app) = self.app()?
            && let Some(installation) = self.installation(&app, repository, timeout)?
        {
            return Ok(Acting::App(app, installation));
        }
        let Some(token) = self.tokens().of(&repository.owner)? else {
            return Ok(Acting::Nobody);
        };
        if !valid_repository(repository) {
            return Err(GitHubAppFailure::Failed);
        }
        Ok(Acting::Token(token))
    }

    /// Who acts on `repository`. Blocking; never call under the core lock.
    pub fn actor(
        &self,
        repository: &GitHubRepository,
        timeout: Duration,
    ) -> Result<GitHubActor, GitHubAppFailure> {
        Ok(match self.acting(repository, timeout)? {
            Acting::App(app, _) => GitHubActor::App(app.identity.app_id),
            Acting::Token(token) => GitHubActor::Token(token.account_id()),
            Acting::Nobody => GitHubActor::Personal,
        })
    }

    fn installation(
        &self,
        app: &ReadyApp,
        repository: &GitHubRepository,
        timeout: Duration,
    ) -> Result<Option<Installation>, GitHubAppFailure> {
        if !valid_repository(repository) {
            return Err(GitHubAppFailure::Failed);
        }
        let key = repository_key(repository);
        let now = self.api.now_epoch_ms();
        if let Some(known) = app
            .cache()
            .installations
            .get(&key)
            .filter(|known| known.until_epoch_ms > now)
        {
            return Ok(known.found);
        }
        let response = self.send(
            app,
            GitHubAppApiMethod::Get,
            format!(
                "/repos/{}/{}/installation",
                repository.owner, repository.name
            ),
            None,
            timeout,
        )?;
        let found = match response.status {
            200 => {
                let body: Value = serde_json::from_slice(&response.body)
                    .map_err(|_| GitHubAppFailure::Malformed)?;
                Some(Installation {
                    id: body["id"]
                        .as_u64()
                        .filter(|id| *id > 0)
                        .ok_or(GitHubAppFailure::Malformed)?,
                    suspended: !body["suspended_at"].is_null(),
                    contents_write: body["permissions"]["contents"] == "write",
                    pull_requests_write: body["permissions"]["pull_requests"] == "write",
                })
            }
            // Only GitHub's plain "Not Found" means not installed. An App
            // GitHub no longer knows also answers 404, in other words.
            404 if response.message().as_deref() == Some("Not Found") => None,
            404 => return Err(GitHubAppFailure::Unauthorized),
            status => return Err(status_failure(status)),
        };
        let lifetime = if found.is_some() {
            INSTALLATION_PRESENT_TTL_MS
        } else {
            INSTALLATION_ABSENT_TTL_MS
        };
        let mut cache = app.cache();
        if cache.installations.len() >= CACHED_REPOSITORIES_MAX {
            cache.installations.clear();
        }
        cache.installations.insert(
            key,
            CachedInstallation {
                found,
                asked_at_epoch_ms: now,
                until_epoch_ms: now.saturating_add(lifetime),
            },
        );
        Ok(found)
    }

    /// A token for `repository` and one kind of call; `None` when the
    /// personal login acts there.
    fn repository_token(
        &self,
        repository: &GitHubRepository,
        access: AppAccess,
        timeout: Duration,
    ) -> Result<Option<RepositoryToken>, GitHubAppFailure> {
        let deadline = MonotonicDeadline::after(timeout).map_err(|_| GitHubAppFailure::Timeout)?;
        let repository_key = repository_key(repository);
        let (app, installation) = match self.acting(repository, timeout)? {
            Acting::Nobody => return Ok(None),
            Acting::Token(stored) => {
                let now = self.api.now_epoch_ms();
                return Ok(Some(RepositoryToken {
                    token: stored.usable(now)?,
                    holder: TokenHolder::Stored(stored),
                    repository_key,
                    access,
                    taken_at_epoch_ms: now,
                }));
            }
            Acting::App(app, installation) => (app, installation),
        };
        if installation.suspended {
            return Err(GitHubAppFailure::Refused);
        }
        let cache_key = (repository_key.clone(), access);
        let now = self.api.now_epoch_ms();
        let cached = app
            .cache()
            .tokens
            .get(&cache_key)
            .filter(|known| known.until_epoch_ms > now)
            .map(|known| known.token.clone());
        let token = match cached {
            Some(token) => token,
            None => {
                let remaining = deadline.remaining().ok_or(GitHubAppFailure::Timeout)?;
                let minted = self
                    .mint(&app, installation.id, repository, access, remaining)
                    .inspect_err(|failure| {
                        // Suspended or uninstalled since it was looked up.
                        if matches!(
                            failure,
                            GitHubAppFailure::Refused | GitHubAppFailure::Failed
                        ) {
                            app.forget(&repository_key);
                        }
                    })?;
                let token = minted.token.clone();
                let mut cache = app.cache();
                cache.tokens.retain(|_, known| known.until_epoch_ms > now);
                if cache.tokens.len() >= CACHED_REPOSITORIES_MAX {
                    cache.tokens.clear();
                }
                cache.tokens.insert(cache_key, minted);
                token
            }
        };
        Ok(Some(RepositoryToken {
            token,
            holder: TokenHolder::App(app),
            repository_key,
            access,
            taken_at_epoch_ms: now,
        }))
    }

    fn mint(
        &self,
        app: &ReadyApp,
        installation_id: u64,
        repository: &GitHubRepository,
        access: AppAccess,
        timeout: Duration,
    ) -> Result<CachedToken, GitHubAppFailure> {
        self.mint_with(
            app,
            installation_id,
            &json!({
                "repositories": [repository.name],
                "permissions": access.permissions(),
            }),
            timeout,
        )
    }

    fn mint_with(
        &self,
        app: &ReadyApp,
        installation_id: u64,
        restriction: &Value,
        timeout: Duration,
    ) -> Result<CachedToken, GitHubAppFailure> {
        let body = serde_json::to_vec(restriction).map_err(|_| GitHubAppFailure::Failed)?;
        let response = self.send(
            app,
            GitHubAppApiMethod::Post,
            format!("/app/installations/{installation_id}/access_tokens"),
            Some(body),
            timeout,
        )?;
        if response.status != 201 {
            return Err(status_failure(response.status));
        }
        #[derive(serde::Deserialize)]
        struct Minted {
            token: String,
            expires_at: String,
        }
        let minted: Minted =
            serde_json::from_slice(&response.body).map_err(|_| GitHubAppFailure::Malformed)?;
        let token = zeroize::Zeroizing::new(minted.token.into_bytes());
        if token.len() > INSTALLATION_TOKEN_MAX_BYTES || !token.iter().all(u8::is_ascii_graphic) {
            return Err(GitHubAppFailure::Malformed);
        }
        let now = self.api.now_epoch_ms();
        let expires = parse_rfc3339_epoch_ms(&minted.expires_at)
            .ok_or(GitHubAppFailure::Malformed)?
            .min(now.saturating_add(INSTALLATION_TOKEN_LIFETIME_MAX_MS));
        Ok(CachedToken {
            token: Arc::new(SecureSecret::new(token.to_vec()).ok_or(GitHubAppFailure::Malformed)?),
            until_epoch_ms: expires.saturating_sub(INSTALLATION_TOKEN_EXPIRY_MARGIN_MS),
        })
    }

    /// One request as the App itself, with a fresh JWT.
    fn send(
        &self,
        app: &ReadyApp,
        method: GitHubAppApiMethod,
        path: String,
        body: Option<Vec<u8>>,
        timeout: Duration,
    ) -> Result<GitHubAppApiResponse, GitHubAppFailure> {
        let now = self.api.now_epoch_ms();
        if app
            .cache()
            .paused_until_epoch_ms
            .is_some_and(|until| until > now)
        {
            return Err(GitHubAppFailure::RateLimited);
        }
        let jwt = app
            .signer
            .jwt(app.identity.app_id, now)
            .ok_or(GitHubAppFailure::Unauthorized)?;
        let response = self
            .api
            .send(
                &GitHubAppApiRequest {
                    method,
                    path,
                    bearer: Some(jwt),
                    body,
                },
                timeout.min(GITHUB_APP_REQUEST_TIMEOUT),
            )
            .map_err(transport_failure)?;
        if response.rate_limited {
            let pause = response
                .retry_after_seconds
                .map_or(RATE_LIMIT_PAUSE_MS, |seconds| seconds.saturating_mul(1_000))
                .clamp(1_000, RATE_LIMIT_PAUSE_MAX_MS);
            app.cache().paused_until_epoch_ms = Some(now.saturating_add(pause));
            return Err(GitHubAppFailure::RateLimited);
        }
        Ok(response)
    }
}

fn transport_failure(failure: GitHubAppApiFailure) -> GitHubAppFailure {
    match failure {
        GitHubAppApiFailure::Timeout => GitHubAppFailure::Timeout,
        GitHubAppApiFailure::Offline => GitHubAppFailure::Offline,
        GitHubAppApiFailure::Unreadable => GitHubAppFailure::Malformed,
    }
}

fn status_failure(status: u16) -> GitHubAppFailure {
    match status {
        401 => GitHubAppFailure::Unauthorized,
        403 | 422 => GitHubAppFailure::Refused,
        _ => GitHubAppFailure::Failed,
    }
}

impl GitHubClient {
    /// The App and the stored tokens this client and every clone of it acts
    /// with.
    pub fn app(&self) -> &GitHubAppConnection {
        &self.app
    }

    /// The same client over another App connection.
    pub fn with_app(mut self, app: GitHubAppConnection) -> Self {
        self.app = app;
        self
    }

    /// Who writes to `repository`. Every write that follows names the answer,
    /// so it succeeds as exactly that identity or not at all.
    pub fn write_actor(
        &self,
        repository: &GitHubRepository,
    ) -> Result<GitHubActor, GitHubWriteFailure> {
        Ok(self.app.actor(repository, GITHUB_APP_REQUEST_TIMEOUT)?)
    }

    /// The client a read of `repository` goes through, and the time left for
    /// it: this one, or a clone that acts as the App or with the owner's
    /// stored token.
    pub(crate) fn acting_on(
        &self,
        repository: &GitHubRepository,
        access: AppAccess,
        timeout: Duration,
    ) -> Result<(Self, Duration), ProviderFailure> {
        let deadline = MonotonicDeadline::after(timeout).map_err(|_| ProviderFailure::Timeout)?;
        let Some(token) = self.app.repository_token(repository, access, timeout)? else {
            return Ok((self.clone(), timeout));
        };
        Ok((
            self.with_repository_token(repository, token),
            deadline.remaining().ok_or(ProviderFailure::Timeout)?,
        ))
    }

    /// The client that writes as `actor`, or a failure; never another actor.
    pub(crate) fn writing_as(
        &self,
        actor: GitHubActor,
        repository: &GitHubRepository,
        access: AppAccess,
    ) -> Result<Self, GitHubWriteFailure> {
        if actor == GitHubActor::Personal {
            return Ok(self.clone());
        }
        self.app
            .repository_token(repository, access, GITHUB_APP_REQUEST_TIMEOUT * 2)?
            .filter(|token| token.actor() == actor)
            .map(|token| self.with_repository_token(repository, token))
            // Removed, replaced, or uninstalled since the actor was decided.
            .ok_or(GitHubWriteFailure::PermissionDenied)
    }

    fn with_repository_token(&self, repository: &GitHubRepository, token: RepositoryToken) -> Self {
        Self {
            suppression: match &token.holder {
                TokenHolder::App(app) => app.suppression(&repository.owner),
                TokenHolder::Stored(stored) => stored.suppression(),
            },
            repository_token: Some(token),
            ..self.clone()
        }
    }
}

#[cfg(test)]
mod tests;
