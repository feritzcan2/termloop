//! What the server does by itself while no agent needs the container engine.

use termloop_contract::current::ProjectionTopic;
use termloop_core::{PackageFetchEnd, PackageFetchPlan};

use super::AppState;
use super::playbook_run_command::{invalidate, remove_ended_containers};

/// Begins what is due, if anything, and goes on without waiting for it.
pub(super) async fn begin_next(state: &AppState) {
    let now = termloop_platform::current_epoch_ms();
    let plan = state.core.lock().await.begin_package_fetch(now);
    if let Some(plan) = plan {
        tokio::spawn(fetch_packages(plan, state.clone()));
    }
}

async fn fetch_packages(plan: PackageFetchPlan, state: AppState) {
    let (project_id, run_id) = (plan.project_id().to_owned(), plan.run_id().to_owned());
    invalidate(&state, vec![ProjectionTopic::Project]).await;
    let end = tokio::task::spawn_blocking(move || plan.run())
        .await
        .unwrap_or_else(|_| PackageFetchEnd::lost());
    let mut core = state.core.lock().await;
    let finished = core.finish_package_fetch(&project_id, &run_id, end);
    drop(core);
    if let Err(error) = finished {
        tracing::warn!(%error, "the end of a package fetch could not be recorded");
    }
    is_over(&state).await;
}

async fn is_over(state: &AppState) {
    invalidate(state, vec![ProjectionTopic::Project]).await;
    remove_ended_containers(state).await;
    state.environment_setup_wake.notify_one();
    state.tracker_runtime_wake.notify_one();
}
