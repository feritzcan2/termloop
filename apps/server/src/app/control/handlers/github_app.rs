//! `githubApp.*`: the server's own GitHub App, and `githubToken.*`: the access
//! tokens an admin stored for repository owners. GitHub and file work runs on
//! blocking workers, never under the core lock; a closed connection does not
//! stop one between GitHub's answer and the stored secret.

use serde_json::Value;
use termloop_core::CoreError;
use termloop_core::github_app::{GitHubAppRefusal, GitHubTokenRefusal};

use super::super::super::{AppState, current_epoch_ms};

async fn blocking(
    work: impl FnOnce() -> Result<Value, CoreError> + Send + 'static,
) -> Result<Value, CoreError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| CoreError::GitHubAppRefused(GitHubAppRefusal::Unavailable))?
}

pub(in crate::app::control) async fn github_app(
    method: &str,
    params: Value,
    state: &AppState,
) -> Result<Value, CoreError> {
    match method {
        "githubApp.begin" => state
            .core
            .lock()
            .await
            .begin_github_app(&params, current_epoch_ms()),
        "githubApp.complete" => {
            let completion = state
                .core
                .lock()
                .await
                .plan_github_app_completion(&params, current_epoch_ms())?;
            blocking(move || completion.execute()).await
        }
        "githubApp.remove" => {
            let removal = state.core.lock().await.plan_github_app_removal()?;
            blocking(move || removal.execute()).await
        }
        _ => {
            let status = state.core.lock().await.plan_github_app_status();
            blocking(move || Ok(status.observe())).await
        }
    }
}

pub(in crate::app::control) async fn github_token(
    method: &str,
    params: Value,
    state: &AppState,
) -> Result<Value, CoreError> {
    let core = state.core.lock().await;
    let work: Box<dyn FnOnce() -> Result<Value, CoreError> + Send> = match method {
        "githubToken.set" => {
            let addition = core.plan_github_token_addition(params)?;
            Box::new(move || addition.execute())
        }
        "githubToken.check" => {
            let recheck = core.plan_github_token_recheck(&params)?;
            Box::new(move || recheck.execute())
        }
        _ => {
            let removal = core.plan_github_token_removal(&params)?;
            Box::new(move || removal.execute())
        }
    };
    drop(core);
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| CoreError::GitHubTokenRefused(GitHubTokenRefusal::Unavailable))?
}
