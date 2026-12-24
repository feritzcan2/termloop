//! What GitHub says about an access token before it is stored: whose it is,
//! whether it reaches a repository, and which permissions it has. Only reads
//! are sent. What GitHub does not say beforehand stays unknown: for a
//! fine-grained token that is every write.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use termloop_platform::{MonotonicDeadline, SecureSecret};

use super::registration::valid_owner_login;
use super::repository_listing::{Listed, TokenView};
use super::stored_token::{ASKED_PERMISSIONS, valid_token};
use super::{
    Acting, AppAccess, GITHUB_APP_REQUEST_TIMEOUT, GitHubAppApiFailure, GitHubAppApiMethod,
    GitHubAppApiRequest, GitHubAppApiResponse, GitHubAppConnection, GitHubAppFailure,
    GitHubPermissionAccess, GitHubPermissionState, GitHubStoredToken, GitHubTokenAccount,
    GitHubTokenKind, GitHubTokenPermission, GitHubTokenPermissionCheck, repository_key,
};
use crate::pull_request_verdicts::valid_repository;
use crate::{GitHubRepository, parse_rfc3339_epoch_ms};

/// Why a token is not stored. Fixed words, never GitHub's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitHubTokenCheckFailure {
    /// It is not text GitHub would ever issue.
    Malformed,
    Rejected,
    Expired,
    /// GitHub knows the token but refuses to answer it, for example because
    /// an organization wants it authorized or approved first.
    Refused,
    OwnerNotFound,
    /// No such repository, or the token may not see it.
    RepositoryNotVisible,
    /// The repository now has another name or owner.
    RepositoryMoved,
    RateLimited,
    Unreachable,
    Unexpected,
}

/// What GitHub says of a token whatever it is used on.
#[derive(Debug, Clone)]
pub(super) struct TokenIdentity {
    pub login: String,
    pub id: u64,
    pub expires_at_epoch_ms: Option<u64>,
    /// Only a classic token has scopes; it may have none.
    pub scopes: Option<Vec<String>>,
}

impl TokenIdentity {
    pub fn kind(&self) -> GitHubTokenKind {
        if self.scopes.is_some() {
            GitHubTokenKind::Classic
        } else {
            GitHubTokenKind::FineGrained
        }
    }
}

impl AppAccess {
    /// What a call of this kind needs of a stored token.
    pub(super) fn token_permissions(
        self,
    ) -> &'static [(GitHubTokenPermission, GitHubPermissionAccess)] {
        use GitHubPermissionAccess::{Read, Write};
        use GitHubTokenPermission::{Actions, Checks, CommitStatuses, Contents, PullRequests};
        match self {
            Self::CommitStatusWrite => &[(CommitStatuses, Write)],
            Self::CommentWrite | Self::PullRequestOpen => &[(PullRequests, Write)],
            Self::PullRequestList => &[
                (PullRequests, Read),
                (Contents, Read),
                (Checks, Read),
                (CommitStatuses, Read),
            ],
            Self::PullRequestRead => &[(PullRequests, Read), (Contents, Read)],
            Self::CommitCompare => &[(Contents, Read)],
            Self::CommitChecksRead => &[
                (Checks, Read),
                (CommitStatuses, Read),
                (Actions, Read),
                (Contents, Read),
            ],
            Self::JobLogRead => &[(Actions, Read)],
            Self::ContentsWrite => &[(Contents, Write)],
            // An access token has a permission of its own for issues, which
            // is not among those an admin is told about.
            Self::IssueRead | Self::IssueWrite => &[],
        }
    }
}

/// GitHub writes `2026-06-30 12:00:00 UTC`, or an offset such as `+0200`.
fn expiration(value: &str) -> Option<u64> {
    let mut parts = value.split_whitespace();
    let (date, time, zone) = (parts.next()?, parts.next()?, parts.next()?);
    let zone = match zone {
        "UTC" | "Z" => "Z".to_owned(),
        offset if offset.len() == 5 && offset.is_ascii() => {
            format!("{}:{}", &offset[..3], &offset[3..])
        }
        _ => return None,
    };
    parse_rfc3339_epoch_ms(&format!("{date}T{time}{zone}"))
}

impl GitHubAppConnection {
    /// Checks `token` for `owner`, against `repository` when one is named.
    /// Blocking; never call under the core lock.
    pub fn check_token(
        &self,
        owner: &str,
        repository: Option<&GitHubRepository>,
        token: Vec<u8>,
        timeout: Duration,
    ) -> Result<GitHubStoredToken, GitHubTokenCheckFailure> {
        let token = zeroize::Zeroizing::new(token);
        if !valid_token(&token) {
            return Err(GitHubTokenCheckFailure::Malformed);
        }
        let secret = SecureSecret::new(token.to_vec()).ok_or(GitHubTokenCheckFailure::Malformed)?;
        self.check(owner, repository, Arc::new(secret), None, timeout)
    }

    /// The stored token of `owner` again, as GitHub has it now. `Ok(None)`
    /// when none is stored.
    pub fn check_stored_token(
        &self,
        owner: &str,
        repository: Option<&GitHubRepository>,
        timeout: Duration,
    ) -> Result<Option<GitHubStoredToken>, GitHubTokenCheckFailure> {
        let Some(stored) = self
            .stored_tokens()
            .into_iter()
            .find(|stored| stored.account().owner.eq_ignore_ascii_case(owner))
        else {
            return Ok(None);
        };
        let earlier = stored
            .checked_repository()
            .and_then(GitHubRepository::from_slug);
        self.check(
            &stored.account().owner,
            repository.or(earlier.as_ref()),
            stored.secret(),
            Some(stored.account().added_at_epoch_ms),
            timeout,
        )
        .map(Some)
        .inspect_err(|failure| {
            if *failure == GitHubTokenCheckFailure::Rejected
                && let Ok(Some(token)) = self.tokens().of(owner)
            {
                token.reject(self.api.now_epoch_ms());
            }
        })
    }

    fn check(
        &self,
        owner: &str,
        repository: Option<&GitHubRepository>,
        secret: Arc<SecureSecret>,
        added_at_epoch_ms: Option<u64>,
        timeout: Duration,
    ) -> Result<GitHubStoredToken, GitHubTokenCheckFailure> {
        use GitHubTokenCheckFailure as Failure;
        let deadline = MonotonicDeadline::after(timeout).map_err(|_| Failure::Unreachable)?;
        let identity = self.identify(&secret, deadline)?;
        let mut public = None;
        let checked = match repository {
            Some(repository) => {
                let (permissions, private) = self.repository_permissions(
                    &secret,
                    repository,
                    identity.scopes.as_deref(),
                    deadline,
                )?;
                public = (!private).then(|| repository_key(repository));
                Some((
                    format!("{}/{}", repository.owner, repository.name),
                    permissions,
                ))
            }
            None => {
                if !valid_owner_login(owner) {
                    return Err(Failure::OwnerNotFound);
                }
                match self
                    .ask(&secret, format!("/users/{owner}"), deadline)?
                    .status
                {
                    200 => None,
                    404 => return Err(Failure::OwnerNotFound),
                    _ => return Err(Failure::Unexpected),
                }
            }
        };
        // Reading a public repository proves nothing, so it is asked what else
        // the token sees. Without an answer that stays open.
        let mut view = match self.pages_seen_by(&secret, deadline) {
            Ok(pages) => Listed::new(pages).view_of(owner),
            Err(_) => TokenView::default(),
        };
        view.public.extend(public);
        self.checked_token(owner, &identity, secret, checked, added_at_epoch_ms)
            .map(|stored| stored.with_view(view))
    }

    /// Whose token `secret` is, without anything about a repository.
    pub(super) fn identify(
        &self,
        secret: &SecureSecret,
        deadline: MonotonicDeadline,
    ) -> Result<TokenIdentity, GitHubTokenCheckFailure> {
        use GitHubTokenCheckFailure as Failure;
        let user = self.ask(secret, "/user".into(), deadline)?;
        let account = match user.status {
            200 => body(&user)?,
            403 => return Err(Failure::Refused),
            _ => return Err(Failure::Unexpected),
        };
        let expires_at_epoch_ms = user.token_expiration.as_deref().and_then(expiration);
        if expires_at_epoch_ms.is_some_and(|expires| expires <= self.api.now_epoch_ms()) {
            return Err(Failure::Expired);
        }
        // Only a classic token has scopes; it may have none.
        let scopes = user.oauth_scopes.as_ref().map(|scopes| {
            scopes
                .split(',')
                .map(|scope| scope.trim().to_owned())
                .collect::<Vec<_>>()
        });
        Ok(TokenIdentity {
            login: account["login"].as_str().unwrap_or_default().to_owned(),
            id: account["id"].as_u64().unwrap_or_default(),
            expires_at_epoch_ms,
            scopes,
        })
    }

    pub(super) fn checked_token(
        &self,
        owner: &str,
        identity: &TokenIdentity,
        secret: Arc<SecureSecret>,
        checked: Option<(String, Vec<GitHubTokenPermissionCheck>)>,
        added_at_epoch_ms: Option<u64>,
    ) -> Result<GitHubStoredToken, GitHubTokenCheckFailure> {
        GitHubStoredToken::new(
            GitHubTokenAccount {
                owner: owner.to_owned(),
                login: identity.login.clone(),
                id: identity.id,
                kind: identity.kind(),
                added_at_epoch_ms: added_at_epoch_ms.unwrap_or_else(|| self.api.now_epoch_ms()),
                expires_at_epoch_ms: identity.expires_at_epoch_ms,
            },
            secret,
            checked,
        )
        .ok_or(GitHubTokenCheckFailure::Unexpected)
    }

    /// What the token may do on `repository`, and whether that is private.
    pub(super) fn repository_permissions(
        &self,
        secret: &SecureSecret,
        repository: &GitHubRepository,
        scopes: Option<&[String]>,
        deadline: MonotonicDeadline,
    ) -> Result<(Vec<GitHubTokenPermissionCheck>, bool), GitHubTokenCheckFailure> {
        use GitHubPermissionAccess::{Read, Write};
        use GitHubPermissionState::{Missing, Unknown, Works};
        use GitHubTokenCheckFailure as Failure;
        use GitHubTokenPermission::{
            Actions, Checks, CommitStatuses, Contents, PullRequests, Workflows,
        };
        if !valid_repository(repository) {
            return Err(Failure::RepositoryNotVisible);
        }
        let root = format!("/repos/{}/{}", repository.owner, repository.name);
        let found = self.ask(secret, root.clone(), deadline)?;
        let facts = match found.status {
            200 => body(&found)?,
            301 | 302 | 307 | 308 => return Err(Failure::RepositoryMoved),
            403 => return Err(Failure::Refused),
            404 => return Err(Failure::RepositoryNotVisible),
            _ => return Err(Failure::Unexpected),
        };
        // A read that is answered works; a refused one lacks its permission.
        // Anything else says nothing.
        let read = |path: String| -> Result<(GitHubPermissionState, Value), Failure> {
            match self.ask(secret, format!("{root}{path}"), deadline) {
                Ok(answer) if answer.status == 200 => {
                    Ok((Works, body(&answer).unwrap_or(Value::Null)))
                }
                // An empty repository has no commits, but it was read.
                Ok(answer) if answer.status == 409 => Ok((Works, Value::Null)),
                Ok(answer) if answer.status == 403 => Ok((Missing, Value::Null)),
                Ok(_) | Err(Failure::Unreachable) => Ok((Unknown, Value::Null)),
                Err(failure) => Err(failure),
            }
        };
        let (contents, commits) = read("/commits?per_page=1".into())?;
        let (pull_requests, _) = read("/pulls?state=all&per_page=1".into())?;
        let (actions, _) = read("/actions/runs?per_page=1".into())?;
        let commit = commits[0]["sha"].as_str().filter(|sha| {
            matches!(sha.len(), 40 | 64) && sha.bytes().all(|byte| byte.is_ascii_hexdigit())
        });
        let (statuses, checks) = match commit {
            Some(commit) => (
                read(format!("/commits/{commit}/status?per_page=1"))?.0,
                read(format!("/commits/{commit}/check-runs?per_page=1"))?.0,
            ),
            None => (Unknown, Unknown),
        };

        let may_push = account_may_push(&facts);
        let scope = |names: &[&str]| {
            scopes.map(|scopes| scopes.iter().any(|scope| names.contains(&scope.as_str())))
        };
        let whole = writing_scopes(&facts);
        let write = |allowed: bool, scope: Option<bool>, read: GitHubPermissionState| match scope {
            _ if !allowed => Missing,
            Some(true) => Works,
            Some(false) => Missing,
            None if read == Missing => Missing,
            None => Unknown,
        };
        let open = facts["archived"] != true;
        let status_scopes = [whole, &["repo:status"]].concat();
        let state = |permission, access| match (permission, access) {
            (Contents, Read) => contents,
            (Contents, Write) => write(may_push, scope(whole), contents),
            (PullRequests, Read) => pull_requests,
            (PullRequests, Write) => write(open, scope(whole), pull_requests),
            (CommitStatuses, Read) => statuses,
            (CommitStatuses, Write) => write(may_push, scope(&status_scopes), statuses),
            (Checks, _) => checks,
            (Actions, _) => actions,
            (Workflows, _) => write(may_push, scope(&["workflow"]), Unknown),
        };
        let permissions = ASKED_PERMISSIONS
            .iter()
            .map(|&(permission, access)| GitHubTokenPermissionCheck {
                permission,
                access,
                state: state(permission, access),
            })
            .collect();
        Ok((permissions, facts["private"] != false))
    }

    /// One read with the token itself.
    pub(super) fn ask(
        &self,
        secret: &SecureSecret,
        path: String,
        deadline: MonotonicDeadline,
    ) -> Result<GitHubAppApiResponse, GitHubTokenCheckFailure> {
        let remaining = deadline
            .remaining()
            .ok_or(GitHubTokenCheckFailure::Unreachable)?;
        let response = self
            .api
            .send(
                &GitHubAppApiRequest {
                    method: GitHubAppApiMethod::Get,
                    path,
                    bearer: SecureSecret::new(secret.expose().to_vec()),
                    body: None,
                },
                remaining.min(GITHUB_APP_REQUEST_TIMEOUT),
            )
            .map_err(|failure| match failure {
                GitHubAppApiFailure::Timeout | GitHubAppApiFailure::Offline => {
                    GitHubTokenCheckFailure::Unreachable
                }
                GitHubAppApiFailure::Unreadable => GitHubTokenCheckFailure::Unexpected,
            })?;
        if response.rate_limited {
            return Err(GitHubTokenCheckFailure::RateLimited);
        }
        if response.status == 401 {
            return Err(GitHubTokenCheckFailure::Rejected);
        }
        Ok(response)
    }

    /// Whether a protection rule of `repository` covers `branch`. GitHub
    /// itself refuses the App's push to such a branch, but a person's token
    /// may be allowed to go around the rule, so for a stored token it is
    /// asked for. `exists` is whether the branch should be there already.
    pub fn push_would_bypass_protection(
        &self,
        repository: &GitHubRepository,
        branch: &str,
        exists: bool,
        timeout: Duration,
    ) -> Result<bool, GitHubAppFailure> {
        if !matches!(self.acting(repository, timeout)?, Acting::Token(_)) {
            return Ok(false);
        }
        let deadline = MonotonicDeadline::after(timeout).map_err(|_| GitHubAppFailure::Timeout)?;
        let remaining = || deadline.remaining().ok_or(GitHubAppFailure::Timeout);
        let root = format!("/repos/{}/{}", repository.owner, repository.name);
        let name = path_segment(branch);
        let ask = |path: String| {
            self.answer_as_installation(
                repository,
                AppAccess::CommitCompare,
                path,
                None,
                remaining()?,
            )
        };
        if exists {
            let (token, answer) = ask(format!("{root}/branches/{name}"))?;
            if answer.status != 200 {
                return Err(token.status_failure(answer.status));
            }
            let facts: Value =
                serde_json::from_slice(&answer.body).map_err(|_| GitHubAppFailure::Malformed)?;
            if facts["protected"]
                .as_bool()
                .ok_or(GitHubAppFailure::Malformed)?
            {
                return Ok(true);
            }
        }
        let (token, answer) = ask(format!("{root}/rules/branches/{name}?per_page=100"))?;
        // A private repository on a plan without rules has none.
        if answer.status == 403
            && answer
                .message()
                .is_some_and(|message| message.starts_with("Upgrade to GitHub"))
        {
            return Ok(false);
        }
        if answer.status != 200 {
            return Err(token.status_failure(answer.status));
        }
        let rules: Vec<Value> =
            serde_json::from_slice(&answer.body).map_err(|_| GitHubAppFailure::Malformed)?;
        // A plain push of one more commit breaks none of these.
        Ok(rules.iter().any(|rule| match rule["type"].as_str() {
            Some(
                "deletion" | "non_fast_forward" | "required_linear_history" | "copilot_code_review",
            ) => false,
            Some("creation") => !exists,
            _ => true,
        }))
    }
}

/// The account's own rights on a repository: no permission exceeds them.
pub(super) fn account_may_push(facts: &Value) -> bool {
    facts["permissions"]["push"] != false && facts["archived"] != true
}

/// The scopes of a classic token that let it write to a repository.
pub(super) fn writing_scopes(facts: &Value) -> &'static [&'static str] {
    if facts["private"] == false {
        &["repo", "public_repo"]
    } else {
        &["repo"]
    }
}

pub(super) fn body(answer: &GitHubAppApiResponse) -> Result<Value, GitHubTokenCheckFailure> {
    serde_json::from_slice(&answer.body).map_err(|_| GitHubTokenCheckFailure::Unexpected)
}

/// `branch` as one part of a request's path.
fn path_segment(branch: &str) -> String {
    use std::fmt::Write as _;
    let mut segment = String::with_capacity(branch.len());
    for byte in branch.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.') {
            segment.push(char::from(byte));
        } else {
            let _ = write!(&mut segment, "%{byte:02X}");
        }
    }
    segment
}

#[cfg(test)]
mod tests;
