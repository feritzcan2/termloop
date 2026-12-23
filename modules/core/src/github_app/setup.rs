//! Creating, showing, and forgetting the server's GitHub App.
//!
//! `begin` hands an admin's browser a manifest and a one-time `state`. GitHub
//! sends that browser back with a `code` and the state; `complete` consumes
//! the state under the core lock and exchanges the code outside it. Only the
//! daemon ever sees what the code is exchanged for.

use std::sync::{Arc, Weak};
use std::time::Duration;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use termloop_domain::TaskSourceProvider;
use termloop_platform::MonotonicDeadline;
use termloop_providers::{
    GITHUB_APP_REQUEST_TIMEOUT, GitHubActor, GitHubAppConnection, GitHubAppContentsAccess,
    GitHubAppFailure, GitHubAppIdentity, GitHubAppInstallation, GitHubAppManifest,
};

use super::{GitHubAppStore, GitHubTokenStore, PendingTokenChoices, stored_tokens::token_json};
use crate::companion_integrations::repository_pull_requests::observe_project_github_repository;
use crate::{CoreError, CoreRuntime, required_string};

/// How long an admin has to create the App on GitHub and come back.
pub const GITHUB_APP_STATE_TTL_MS: u64 = 15 * 60_000;
/// Everything one status read asks GitHub.
const STATUS_DEADLINE: Duration = Duration::from_secs(15);

/// Why the App was not created or removed. Fixed admin-facing copy; none
/// carries the code, the state, or anything GitHub answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum GitHubAppRefusal {
    #[error("this server already has a GitHub App; remove it here first")]
    AlreadyConfigured,
    #[error("this server is finishing another GitHub App right now; try again in a moment")]
    Busy,
    #[error(
        "this answer from GitHub does not belong to a creation started here, or it was already used or is too old. Start again"
    )]
    StateInvalid,
    #[error("GitHub did not accept the answer it gave; it may be too old. Start again")]
    CodeRefused,
    #[error(
        "GitHub could not be reached from the server to finish. If GitHub already lists the new App, delete it there, then start again"
    )]
    Unreachable,
    #[error(
        "GitHub's answer could not be used. If GitHub already lists the new App, delete it there, then start again"
    )]
    AnswerUnusable,
    #[error(
        "the server could not store the App's key. Delete the new App on GitHub, then start again"
    )]
    StorageFailed,
    #[error("the server could not delete its stored GitHub App")]
    RemoveFailed,
    #[error("GitHub is not available on this server")]
    Unavailable,
}

struct PendingState {
    digest: [u8; 32],
    until_epoch_ms: u64,
}

/// In memory only: a restart forgets a creation that was under way.
#[derive(Default)]
pub(crate) struct GitHubAppSetup {
    pub(super) store: Option<GitHubAppStore>,
    pub(super) tokens: Option<GitHubTokenStore>,
    pub(super) token_choices: PendingTokenChoices,
    pending: Option<PendingState>,
    /// Alive while a completion runs outside the core lock.
    completing: Weak<()>,
}

pub struct GitHubAppCompletion {
    code: String,
    app: GitHubAppConnection,
    store: GitHubAppStore,
    _running: Arc<()>,
}

pub struct GitHubAppRemoval {
    app: GitHubAppConnection,
    store: GitHubAppStore,
}

struct ObservedProject {
    id: String,
    name: String,
    folder: std::path::PathBuf,
}

pub struct GitHubAppStatusPlan {
    app: Option<GitHubAppConnection>,
    projects: Vec<ObservedProject>,
}

fn state_digest(state: &str) -> [u8; 32] {
    Sha256::digest(state.as_bytes()).into()
}

fn optional_string<'a>(params: &'a Value, key: &str) -> Option<&'a str> {
    params.get(key).and_then(Value::as_str)
}

impl CoreRuntime {
    fn github_app_parts(&self) -> Result<(GitHubAppConnection, GitHubAppStore), CoreError> {
        self.github_client
            .as_ref()
            .map(|github| github.app().clone())
            .zip(self.github_app.store.clone())
            .ok_or(CoreError::GitHubAppRefused(GitHubAppRefusal::Unavailable))
    }

    /// Starts one creation, replacing any that was not finished.
    pub fn begin_github_app(
        &mut self,
        params: &Value,
        now_epoch_ms: u64,
    ) -> Result<Value, CoreError> {
        let manifest = GitHubAppManifest::new(
            &required_string(params, "returnUrl")?,
            optional_string(params, "organization"),
            optional_string(params, "name"),
        )
        .map_err(|error| CoreError::InvalidParams(error.to_string()))?;
        let (app, _) = self.github_app_parts()?;
        refuse_configured(&app)?;
        if self.github_app.completing.upgrade().is_some() {
            return Err(CoreError::GitHubAppRefused(GitHubAppRefusal::Busy));
        }
        let state = termloop_platform::generate_access_nonce();
        let until_epoch_ms = now_epoch_ms.saturating_add(GITHUB_APP_STATE_TTL_MS);
        self.github_app.pending = Some(PendingState {
            digest: state_digest(&state),
            until_epoch_ms,
        });
        Ok(json!({
            "postUrl": manifest.post_url(),
            "manifest": manifest.to_json(),
            "state": state,
            "expiresAtEpochMs": until_epoch_ms,
        }))
    }

    /// Consumes the pending state: whatever follows, it never works again. A
    /// state that is not the pending one leaves that one alone.
    pub fn plan_github_app_completion(
        &mut self,
        params: &Value,
        now_epoch_ms: u64,
    ) -> Result<GitHubAppCompletion, CoreError> {
        let code = required_string(params, "code")?;
        let state = required_string(params, "state")?;
        let (app, store) = self.github_app_parts()?;
        // Digests are compared, so the time it takes says nothing about how
        // much of a guessed state was right.
        self.github_app
            .pending
            .take_if(|pending| pending.digest == state_digest(&state))
            .filter(|pending| pending.until_epoch_ms > now_epoch_ms)
            .ok_or(CoreError::GitHubAppRefused(GitHubAppRefusal::StateInvalid))?;
        refuse_configured(&app)?;
        let running = Arc::new(());
        self.github_app.completing = Arc::downgrade(&running);
        Ok(GitHubAppCompletion {
            code,
            app,
            store,
            _running: running,
        })
    }

    pub fn plan_github_app_removal(&self) -> Result<GitHubAppRemoval, CoreError> {
        let (app, store) = self.github_app_parts()?;
        Ok(GitHubAppRemoval { app, store })
    }

    /// The App, and the Projects that follow GitHub pull requests.
    pub fn plan_github_app_status(&self) -> GitHubAppStatusPlan {
        let follows = |project_id: &str| {
            self.store
                .task_source_configurations()
                .iter()
                .any(|source| {
                    source.provider == TaskSourceProvider::GithubPullRequests
                        && source.project_id == project_id
                })
        };
        GitHubAppStatusPlan {
            app: self
                .github_client
                .as_ref()
                .map(|github| github.app().clone()),
            projects: self
                .store
                .projects()
                .iter()
                .filter(|project| follows(&project.id))
                .map(|project| ObservedProject {
                    id: project.id.clone(),
                    name: project.name.clone(),
                    folder: (&project.folder_path).into(),
                })
                .collect(),
        }
    }
}

fn refuse_configured(app: &GitHubAppConnection) -> Result<(), CoreError> {
    if app.identity().is_some() || app.is_unusable() {
        return Err(CoreError::GitHubAppRefused(
            GitHubAppRefusal::AlreadyConfigured,
        ));
    }
    Ok(())
}

impl GitHubAppCompletion {
    /// Blocking: asks GitHub and writes the private document. Never call
    /// under the core lock. The App acts only once its key is stored.
    pub fn execute(self) -> Result<Value, CoreError> {
        let refuse = CoreError::GitHubAppRefused;
        let registration = self.app.convert_manifest(&self.code).map_err(|failure| {
            refuse(match failure {
                GitHubAppFailure::Refused => GitHubAppRefusal::CodeRefused,
                GitHubAppFailure::Malformed => GitHubAppRefusal::AnswerUnusable,
                _ => GitHubAppRefusal::Unreachable,
            })
        })?;
        self.store
            .save(&registration)
            .map_err(|_| refuse(GitHubAppRefusal::StorageFailed))?;
        self.app
            .connect(&registration)
            .map_err(|_| refuse(GitHubAppRefusal::AnswerUnusable))?;
        Ok(json!({ "app": app_json(registration.identity()) }))
    }
}

impl GitHubAppRemoval {
    /// Blocking file access. The App keeps acting when its document could
    /// not be deleted: a restart would bring it back.
    pub fn execute(self) -> Result<Value, CoreError> {
        self.store
            .remove()
            .map_err(|_| CoreError::GitHubAppRefused(GitHubAppRefusal::RemoveFailed))?;
        self.app.disconnect();
        Ok(json!({ "removed": true }))
    }
}

/// Exactly what a client may know of the App.
fn app_json(identity: &GitHubAppIdentity) -> Value {
    json!({
        "name": identity.name,
        "ownerLogin": identity.owner_login,
        "htmlUrl": identity.html_url,
        "installUrl": identity.install_url(),
    })
}

pub(super) fn unknown_reason(failure: GitHubAppFailure) -> &'static str {
    match failure {
        GitHubAppFailure::Unauthorized | GitHubAppFailure::TokenRejected => "credentialsInvalid",
        GitHubAppFailure::Refused | GitHubAppFailure::TokenRefused => "refused",
        GitHubAppFailure::RateLimited => "rateLimited",
        GitHubAppFailure::Timeout => "timeout",
        GitHubAppFailure::Offline => "unreachable",
        GitHubAppFailure::Malformed | GitHubAppFailure::Failed => "unexpectedAnswer",
    }
}

impl GitHubAppStatusPlan {
    /// [`Self::observe`] for a connection that only reads: of what a token
    /// was used on, it learns only the repositories that are Projects.
    pub fn observe_for_viewer(self) -> Value {
        let mut status = self.observe();
        let projects = status["projects"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|project| project["repository"].as_str())
            .map(str::to_ascii_lowercase)
            .collect::<Vec<_>>();
        for token in status
            .get_mut("tokens")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            if let Some(repositories) = token["repositories"].as_array_mut() {
                repositories.retain(|row| {
                    row["repository"]
                        .as_str()
                        .is_some_and(|name| projects.contains(&name.to_ascii_lowercase()))
                });
            }
        }
        status
    }

    /// Blocking: reads local Git configuration and asks GitHub, within
    /// [`STATUS_DEADLINE`]. Never call under the core lock.
    pub fn observe(self) -> Value {
        let Some(app) = self.app else {
            return json!({ "state": "notConfigured", "projects": [] });
        };
        let identity = app.identity();
        let state = match &identity {
            Some(_) => "connected",
            None if app.is_unusable() => "unusable",
            None => "notConfigured",
        };
        let tokens = || {
            app.stored_token_statuses()
                .iter()
                .map(token_json)
                .collect::<Vec<_>>()
        };
        let mut status = json!({ "state": state, "projects": [] });
        let has_tokens = !tokens().is_empty();
        if has_tokens {
            status["tokens"] = tokens().into();
        }
        if app.stored_tokens_unreadable() {
            status["tokensUnreadable"] = true.into();
        }
        if state == "unusable" || (identity.is_none() && !has_tokens) {
            return status;
        }
        let deadline = MonotonicDeadline::after(STATUS_DEADLINE).ok();
        status["projects"] = self
            .projects
            .iter()
            .map(|project| observe_project(&app, project, deadline))
            .collect::<Vec<_>>()
            .into();
        if let Some(identity) = &identity {
            status["app"] = app_json(identity);
        }
        if has_tokens && let Some(remaining) = deadline.and_then(|deadline| deadline.remaining()) {
            app.refresh_token_views(remaining);
            status["tokens"] = tokens().into();
        }
        status
    }
}

fn observe_project(
    app: &GitHubAppConnection,
    project: &ObservedProject,
    deadline: Option<MonotonicDeadline>,
) -> Value {
    let mut row = json!({
        "projectId": project.id,
        "projectName": project.name,
        "installation": "unknown",
    });
    let Some(remaining) = deadline.and_then(|deadline| deadline.remaining()) else {
        row["reason"] = "timeout".into();
        return row;
    };
    let Ok(repository) = observe_project_github_repository(&project.folder) else {
        row["reason"] = "repositoryUnknown".into();
        return row;
    };
    row["repository"] = format!("{}/{}", repository.owner, repository.name).into();
    match app.installation_state(&repository, remaining.min(GITHUB_APP_REQUEST_TIMEOUT)) {
        Ok(state) => {
            row["installation"] = match state {
                GitHubAppInstallation::Installed => "installed",
                GitHubAppInstallation::Suspended => "suspended",
                GitHubAppInstallation::NotInstalled => "notInstalled",
            }
            .into();
            if state == GitHubAppInstallation::Installed {
                // The installation was just looked up; this asks again only
                // when an admin may have raised the permission since.
                let access = deadline
                    .and_then(|deadline| deadline.remaining())
                    .map(|left| {
                        app.contents_access(&repository, left.min(GITHUB_APP_REQUEST_TIMEOUT))
                    });
                match access {
                    Some(Ok(GitHubAppContentsAccess::Write)) => {
                        row["contentsPermission"] = "write".into();
                    }
                    Some(Ok(GitHubAppContentsAccess::ReadOnly)) => {
                        row["contentsPermission"] = "readOnly".into();
                    }
                    _ => {}
                }
            }
        }
        Err(failure) => row["reason"] = unknown_reason(failure).into(),
    }
    // Answered from the installation just looked up.
    if let Ok(actor) = app.actor(&repository, remaining.min(GITHUB_APP_REQUEST_TIMEOUT)) {
        row["actsAs"] = match actor {
            GitHubActor::App(_) => "app",
            GitHubActor::Token(_) => "token",
            GitHubActor::Personal => "personal",
        }
        .into();
    }
    row
}
