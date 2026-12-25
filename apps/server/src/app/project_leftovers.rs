//! What is left of a deleted Project in the container engine: the image of its
//! environment and its dependency caches. Only things with this server's own
//! label are looked at, and whatever a run still uses is left for a later try.

use std::time::Duration;

use super::AppState;

/// Its last runs are stopped within seconds, but a download may be under way,
/// and the engine may be off. What is still there after the last try goes with
/// the next start.
const RETRIES: [Duration; 8] = [
    Duration::from_secs(10),
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(10 * 60),
    Duration::from_secs(20 * 60),
    Duration::from_secs(30 * 60),
    Duration::from_secs(60 * 60),
];

/// Removes it in the background. `deleted` is the Project just deleted, or
/// `None` when the server starts.
pub(super) fn clear(state: &AppState, deleted: Option<String>) {
    if !state.product.is_teams() {
        return;
    }
    let state = state.clone();
    let mut shutdown = state.resume_shutdown.clone();
    tokio::spawn(async move {
        if let Some(deleted) = &deleted {
            // Its setup, when one is under way.
            let _ = state.core.lock().await.cancel_environment_set_up(deleted);
        }
        for pause in RETRIES {
            super::playbook_evaluation::reap_obsolete_evaluators(&state).await;
            if clear_once(&state).await {
                return;
            }
            tokio::select! {
                () = tokio::time::sleep(pause) => {}
                _ = shutdown.wait_for(|stops| *stops) => return,
            }
        }
        if !clear_once(&state).await {
            tracing::warn!("something of a deleted Project could not be removed yet");
        }
    });
}

/// Whether nothing is left.
async fn clear_once(state: &AppState) -> bool {
    let images = super::environment_setup::remove_unneeded_images(state).await;
    let caches = super::playbook_run_command::remove_unneeded_caches(state).await;
    images && caches
}
