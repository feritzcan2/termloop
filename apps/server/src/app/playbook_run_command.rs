//! Commands of an unattended evaluator, run in its own container. Every call
//! of the container program blocks, so all of them run on blocking workers
//! and never under the core lock.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use termloop_contract::current::{PlaybookRunCommandParams, ProjectionTopic};
use termloop_core::{
    AllowListState, CacheWarmUpEnd, CacheWarmUpPlan, CommandUser, ContainerEngineWatch,
    ContainerProgram, ContainerRuntime, ContainerRuntimeState, CoreError, RUN_COMMAND_MAX_BYTES,
    RunCommandOutput, RunCommandRefusal,
};

use super::AppState;

pub(super) const TOOL: &str = "playbook_run_command";
/// Names the container program this server uses: `docker` or `podman`.
const PROGRAM_SETTING: &str = "TERMLOOP_CONTAINER_RUNTIME";
/// Names the image of the proxy that holds runs to an allow-list.
const PROXY_IMAGE_SETTING: &str = "TERMLOOP_RUN_PROXY_IMAGE";
/// How often a waiting agent hears that its command still runs.
const KEEP_ALIVE: Duration = Duration::from_secs(15);
/// The pause before a container that could not be removed is tried again.
const REMOVAL_RETRY: Duration = Duration::from_secs(30);

/// This server's container engine, as its environment sets it.
pub(super) fn container_runtime(
    engine: &Arc<ContainerEngineWatch>,
    state_directory: &std::path::Path,
) -> Arc<ContainerRuntime> {
    let engine = engine.clone();
    let program = match std::env::var(PROGRAM_SETTING) {
        Err(std::env::VarError::NotPresent) => ContainerProgram::default(),
        value => value
            .ok()
            .and_then(|value| ContainerProgram::parse(&value))
            .unwrap_or_else(|| {
                tracing::warn!("{PROGRAM_SETTING} must be docker or podman; using docker");
                ContainerProgram::default()
            }),
    };
    let runtime = ContainerRuntime::new(program, state_directory).with_warnings(move |reason| {
        tracing::warn!(reason, "the container engine failed");
        engine.keep_warning(reason, termloop_platform::current_epoch_ms());
    });
    Arc::new(match std::env::var(PROXY_IMAGE_SETTING) {
        Err(std::env::VarError::NotPresent) => runtime,
        Ok(image) if termloop_core::valid_image_reference(&image) => {
            runtime.with_proxy_image(image)
        }
        _ => {
            tracing::warn!("{PROXY_IMAGE_SETTING} must be an image reference; using the default");
            runtime
        }
    })
}

/// Removes, once and in the background, what an earlier daemon left behind.
/// A run needs that first, so a failure here is made up for before one starts.
pub(super) fn sweep_orphans(runtime: Arc<ContainerRuntime>) {
    tokio::task::spawn_blocking(move || {
        if !runtime.sweep_orphans() {
            tracing::warn!("run containers of an earlier daemon could not be removed yet");
        }
    });
}

pub(super) async fn run(
    token: &str,
    params: PlaybookRunCommandParams,
    state: &AppState,
) -> Result<Value, CoreError> {
    let command = params.command;
    if command.trim().is_empty() || command.len() > RUN_COMMAND_MAX_BYTES || command.contains('\0')
    {
        return Err(CoreError::InvalidParams("command".into()));
    }
    let container = state.core.lock().await.run_container_of(token)?;
    let timeout_seconds = params.timeout_seconds;
    let user = if params.as_root == Some(true) {
        // Installing is all it is for.
        CommandUser::Root
    } else if params.downloads == Some(true) {
        CommandUser::Own
    } else {
        CommandUser::OwnWithoutProxy
    };
    let running = container.clone();
    let output =
        tokio::task::spawn_blocking(move || running.run_command(&command, timeout_seconds, user))
            .await
            .unwrap_or(Err(RunCommandRefusal::ContainerGone));
    if output == Err(RunCommandRefusal::DiskLimit) {
        end_over_disk_limit(token, state).await;
    }
    let output = output.map_err(CoreError::RunCommandRefused)?;
    state
        .core
        .lock()
        .await
        .note_run_command(&container, &output);
    Ok(answered(&output))
}

/// As the contract has the answer to a command.
pub(super) fn answered(output: &RunCommandOutput) -> Value {
    json!({
        "exitCode": output.exit_code,
        "timedOut": output.timed_out,
        "output": output.output,
        "outputBytesLeftOut": output.output_bytes_left_out,
        "commandsLeft": output.commands_left,
        "secondsLeft": output.seconds_left,
    })
}

/// Records that the caller's run ended for its disk use, then stops its agent
/// and lets clients see why the step waits.
async fn end_over_disk_limit(token: &str, state: &AppState) {
    state.core.lock().await.end_run_over_disk_limit(token);
    tracing::warn!("a run used more disk than its Project allows and was stopped");
    invalidate(
        state,
        vec![ProjectionTopic::Routine, ProjectionTopic::Playbook],
    )
    .await;
    let state = state.clone();
    tokio::spawn(async move {
        super::playbook_evaluation::reap_obsolete_evaluators(&state).await;
        state.tracker_runtime_wake.notify_one();
    });
}

pub(super) async fn invalidate(state: &AppState, topics: Vec<ProjectionTopic>) {
    let state_revision = state.core.lock().await.state_revision();
    super::invalidation::queue_invalidation(
        &state.invalidation_requests,
        super::invalidation::InvalidationRequest {
            topics,
            state_revision,
            observation_sequence: state.observation_sequence.load(Ordering::Relaxed),
        },
    )
    .await;
}

/// `project.runCacheWarm`: starts filling the Project's dependency cache in
/// the background, or says why not.
pub(super) async fn warm_cache(params: Value, state: &AppState) -> Result<Value, CoreError> {
    let plan = match state.core.lock().await.begin_cache_warm_up(&params)? {
        Ok(plan) => plan,
        Err(reason) => return Ok(json!({ "started": false, "reason": reason })),
    };
    run_warm_up(plan, state).await;
    Ok(json!({ "started": true }))
}

/// Fills the cache in the background and records how that ended.
pub(super) async fn run_warm_up(plan: CacheWarmUpPlan, state: &AppState) {
    let project_id = plan.project_id().to_owned();
    let run_id = plan.run_id().to_owned();
    invalidate(state, vec![ProjectionTopic::Project]).await;
    let state = state.clone();
    tokio::spawn(async move {
        let end = tokio::task::spawn_blocking(move || plan.run())
            .await
            .unwrap_or_else(|_| CacheWarmUpEnd::lost());
        let finished = state
            .core
            .lock()
            .await
            .finish_cache_warm_up(&project_id, &run_id, end);
        if let Err(error) = finished {
            tracing::warn!(%error, "the end of a cache warm-up could not be recorded");
        }
        invalidate(
            &state,
            vec![
                ProjectionTopic::Project,
                ProjectionTopic::Routine,
                ProjectionTopic::Playbook,
            ],
        )
        .await;
        remove_ended_containers(&state).await;
        state.tracker_runtime_wake.notify_one();
    });
}

/// Removes the cache volumes nobody reads any more, in the background.
async fn collect_caches(state: &AppState) {
    if state.core.lock().await.cache_collection_is_due() {
        let state = state.clone();
        tokio::spawn(async move { remove_unneeded_caches(&state).await });
    }
}

/// Whether none is left. One a container still uses is.
pub(super) async fn remove_unneeded_caches(state: &AppState) -> bool {
    let Some(runtime) = state.core.lock().await.run_containers() else {
        return true;
    };
    let listing = runtime.clone();
    let Ok(Some(listed)) = tokio::task::spawn_blocking(move || listing.cache_volumes()).await
    else {
        return false;
    };
    // Asked after the listing, so a volume made meanwhile is not in it.
    let unneeded = state.core.lock().await.unneeded_cache_volumes(listed);
    let removed = tokio::task::spawn_blocking(move || {
        unneeded.iter().fold(true, |gone, volume| {
            runtime.remove_cache_volume(volume) && gone
        })
    })
    .await
    .unwrap_or(false);
    if removed {
        state.core.lock().await.cache_collection_succeeded();
    } else {
        tracing::warn!("a dependency cache nobody reads could not be removed yet");
    }
    removed
}

/// Answers as an event stream that starts at once. An agent's HTTP client
/// gives up on an answer without headers long before a build ends. The work
/// goes on when the client leaves, so its container is never left busy with
/// a command nobody accounts for.
pub(super) fn streamed(work: impl Future<Output = Response> + Send + 'static) -> Response {
    let work = tokio::spawn(async move {
        axum::body::to_bytes(work.await.into_body(), usize::MAX)
            .await
            .ok()
            .and_then(|body| String::from_utf8(body.to_vec()).ok())
    });
    let events = futures_util::stream::once(async move {
        let message = work.await.ok().flatten().unwrap_or_default();
        Ok::<_, std::convert::Infallible>(Event::default().event("message").data(message))
    });
    Sse::new(events)
        .keep_alive(KeepAlive::new().interval(KEEP_ALIVE))
        .into_response()
}

/// Removes the containers of runs that ended, then frees their workspaces.
/// Also the regular look for dependency caches nobody reads any more.
pub(super) async fn remove_ended_containers(state: &AppState) {
    if !state.product.is_teams() {
        return;
    }
    collect_caches(state).await;
    let ended = state.core.lock().await.take_ended_run_containers();
    for ended in ended {
        let state = state.clone();
        tokio::spawn(async move {
            let Ok((ended, removed)) = tokio::task::spawn_blocking(move || {
                let removed = ended.remove();
                (ended, removed)
            })
            .await
            else {
                return;
            };
            state
                .core
                .lock()
                .await
                .settle_ended_run_container(ended, removed);
            if !removed {
                tracing::warn!("a run container could not be removed; trying again");
                tokio::time::sleep(REMOVAL_RETRY).await;
            }
            state.tracker_runtime_wake.notify_one();
        });
    }
}

/// `project.runEnvironmentGet`: the saved configuration, and whether this
/// server could run commands now.
pub(super) async fn get_environment(
    params: Value,
    is_admin: bool,
    state: &AppState,
) -> Result<Value, CoreError> {
    let (mut result, runtime) = {
        let mut core = state.core.lock().await;
        let result = core.handle("project.runEnvironmentGet", params)?;
        (result, core.run_containers())
    };
    let (program, availability, allow_list) = match runtime {
        None => (
            ContainerProgram::default(),
            ContainerRuntimeState::ProgramMissing,
            None,
        ),
        Some(runtime) => {
            let program = runtime.program();
            let (availability, allow_list) = tokio::task::spawn_blocking(move || {
                let availability = runtime.availability();
                let allow_list = (availability == ContainerRuntimeState::Available).then(|| {
                    json!({
                        "proxyImage": runtime.proxy_image(),
                        "state": match runtime.allow_list_state() {
                            AllowListState::Available => "available",
                            AllowListState::ProxyImageMissing => "proxyImageMissing",
                            AllowListState::Unsupported => "unsupported",
                        },
                    })
                });
                (availability, allow_list)
            })
            .await
            .unwrap_or((ContainerRuntimeState::EngineNotAnswering, None));
            (program, availability, allow_list)
        }
    };
    result["runtime"] = json!({
        "program": program.name(),
        "state": availability.code(),
    });
    if !is_admin {
        super::environment_setup::without_output(&mut result);
    }
    if let Some(allow_list) = allow_list {
        result["runtime"]["allowList"] = allow_list;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_streamed_answer_starts_at_once_and_carries_the_whole_response() {
        let (finish, finished) = tokio::sync::oneshot::channel::<()>();
        let response = streamed(async move {
            finished.await.unwrap();
            axum::Json(json!({ "id": 1, "result": { "text": "a\nb" } })).into_response()
        });
        assert_eq!(
            response.headers()[axum::http::header::CONTENT_TYPE],
            "text/event-stream"
        );
        finish.send(()).unwrap();
        let body = axum::body::to_bytes(response.into_body(), 4_096)
            .await
            .unwrap();
        let body = String::from_utf8(body.to_vec()).unwrap();
        let data = body
            .lines()
            .find_map(|line| line.strip_prefix("data: "))
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(data).unwrap()["result"]["text"],
            "a\nb"
        );
    }

    #[tokio::test]
    async fn a_command_goes_on_when_its_client_leaves() {
        let (started, starting) = tokio::sync::oneshot::channel::<()>();
        let (done, finished) = tokio::sync::oneshot::channel::<()>();
        drop(streamed(async move {
            starting.await.unwrap();
            done.send(()).unwrap();
            "".into_response()
        }));
        started.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(5), finished)
            .await
            .unwrap()
            .unwrap();
    }
}
