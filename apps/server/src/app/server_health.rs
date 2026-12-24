//! Looks at what this server uses and leaves behind while it serves the
//! dashboard, whose Health page is the only place that shows it. Any other
//! daemon looks at nothing and writes nothing.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use termloop_contract::current as protocol;
use termloop_core::{CoreError, ServerActivity, ServerHealth, ServerHealthSpan};
use termloop_platform::current_epoch_ms;

use super::AppState;

/// Often enough to see the processes of a short run. A sample is taken once a
/// minute.
const PROCESSES_EVERY: Duration = Duration::from_secs(15);
/// The container engine is asked no more often than this.
const CHECKOUTS_AND_CONTAINERS_EVERY: Duration = Duration::from_secs(5 * 60);
/// A walk through every file of the server.
const STATE_DIRECTORY_EVERY: Duration = Duration::from_secs(15 * 60);

pub(super) fn watch(state: &AppState) {
    look_every(state, PROCESSES_EVERY, ServerHealth::look);
    look_every(
        state,
        CHECKOUTS_AND_CONTAINERS_EVERY,
        ServerHealth::look_at_checkouts_and_containers,
    );
    look_every(
        state,
        STATE_DIRECTORY_EVERY,
        ServerHealth::measure_state_directory,
    );
}

type Look = fn(&ServerHealth, &ServerActivity, u64);

fn look_every(state: &AppState, interval: Duration, look: Look) {
    let state = state.clone();
    tokio::spawn(async move {
        loop {
            look_once(
                &state.server_health,
                // It can be turned on and off while the daemon runs.
                state.access_plane.serves_dashboard(),
                async || state.core.lock().await.server_activity(),
                look,
            )
            .await;
            tokio::time::sleep(interval).await;
        }
    });
}

async fn look_once(
    health: &Arc<ServerHealth>,
    serves_dashboard: bool,
    activity: impl AsyncFnOnce() -> ServerActivity,
    look: Look,
) {
    if !serves_dashboard {
        return;
    }
    let activity = activity().await;
    let health = health.clone();
    let looked = tokio::task::spawn_blocking(move || look(&health, &activity, current_epoch_ms()));
    if let Err(error) = looked.await {
        tracing::warn!(%error, "a look at the server's own health failed");
    }
}

pub(super) async fn get(params: Value, state: &AppState) -> Result<Value, CoreError> {
    let params = serde_json::from_value::<protocol::ServerHealthGetParams>(params)
        .expect("validated server health params");
    let span = match params.span.as_str() {
        "week" => ServerHealthSpan::Week,
        _ => ServerHealthSpan::Day,
    };
    let health = state.server_health.clone();
    let folders = state.core.lock().await.work_folders();
    tokio::task::spawn_blocking(move || health.report(span, &folders, current_epoch_ms()))
        .await
        .map_err(|_| CoreError::Terminal("reading the server's health stopped".into()))
}

#[cfg(test)]
mod tests {
    use termloop_core::ProjectWorkFolders;

    use super::*;

    #[tokio::test]
    async fn only_a_server_with_a_dashboard_is_looked_at() {
        let root = std::env::temp_dir().join(format!(
            "termloop-health-watch-{}",
            termloop_platform::generate_opaque_id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let health = Arc::new(ServerHealth::new(&root, 1));
        let files = || std::fs::read_dir(&root).unwrap().count();
        let unasked = async || panic!("a desktop daemon asks for nothing");
        look_once(&health, false, unasked, ServerHealth::look).await;
        assert_eq!(files(), 0);
        let activity = async || ServerActivity::default();
        look_once(&health, true, activity, ServerHealth::look).await;
        assert_eq!(files(), 1);
        let folders = [ProjectWorkFolders {
            project_id: "payments".into(),
            busy: vec![],
            waiting: 0,
        }];
        let report = health.report(ServerHealthSpan::Day, &folders, current_epoch_ms());
        assert_eq!(report["points"].as_array().unwrap().len(), 1);
        // What is sent is what the contract says.
        serde_json::from_value::<protocol::ServerHealthGetResult>(report).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }
}
