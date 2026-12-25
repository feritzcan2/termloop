//! Follows the agents at work, so that somebody who looks at a run sees what
//! it says and does.

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use termloop_contract::current::ProjectionTopic;
use termloop_core::RunWatch;

use super::AppState;
use super::playbook_run_command::invalidate;

/// Clients hear of what is new at most this often, for all runs together.
const LOOK_EVERY: Duration = Duration::from_secs(2);

pub(super) fn watch(state: &AppState) {
    let state = state.clone();
    let mut shutdown = state.resume_shutdown.clone();
    tokio::spawn(async move {
        let mut watch = RunWatch::default();
        while !*shutdown.borrow() {
            watch = look(watch, &state).await;
            tokio::select! {
                _ = tokio::time::sleep(LOOK_EVERY) => {}
                _ = shutdown.wait_for(|stops| *stops) => return,
            }
        }
    });
}

async fn look(mut watch: RunWatch, state: &AppState) -> RunWatch {
    let at_work = state.core.lock().await.runs_at_work();
    if watch.is_idle(&at_work) {
        return watch;
    }
    // It reads the providers' files.
    let looked = tokio::task::spawn_blocking(move || {
        let looked = watch.look(at_work, &AtomicBool::new(false));
        (watch, looked)
    })
    .await;
    let Ok((watch, looked)) = looked else {
        tracing::warn!("the agents at work could not be followed");
        return RunWatch::default();
    };
    let mut topics = Vec::new();
    if looked.changed || !looked.ended.is_empty() {
        topics.push(ProjectionTopic::Project);
    }
    if !looked.ended.is_empty() {
        let mut core = state.core.lock().await;
        if core.keep_ended_run_activities(looked.ended) {
            // The workflow shows why its agent did nothing.
            topics.push(ProjectionTopic::Playbook);
        }
    }
    if !topics.is_empty() {
        invalidate(state, topics).await;
    }
    watch
}
