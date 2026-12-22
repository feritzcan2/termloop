//! `githubApp.*`: the server's own GitHub App. GitHub and file work runs on
//! blocking workers, never under the core lock; a closed connection does not
//! stop a completion between GitHub's answer and the stored key.

use serde_json::Value;
use termloop_core::CoreError;
use termloop_core::github_app::GitHubAppRefusal;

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
