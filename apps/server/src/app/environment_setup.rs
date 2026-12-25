//! Setting up Projects' run environments, by button and by itself. Reading the
//! repository and everything the container engine does block, so both run on
//! blocking workers and never under the core lock.

use serde_json::{Value, json};
use std::time::Duration;
use termloop_contract::current::{
    ProjectIdParams, ProjectRunEnvironmentSetUpParams, ProjectionTopic,
};

use termloop_core::{
    AutomaticStep, ContainerRuntime, CoreError, DetectedEnvironment, EnvironmentSetupEnd,
    EnvironmentSetupStep,
};

mod agent;

pub(super) use agent::{COMMAND_TOOL, SUBMIT_TOOL, command, submit};

use super::AppState;
use super::playbook_run_command::{invalidate, remove_ended_containers};

/// How soon a new Project, or a Docker that was started, is noticed.
const LOOK_EVERY: Duration = Duration::from_secs(20);

/// Prepares the environments of all Projects, one at a time, for as long as the
/// server runs.
pub(super) fn watch(state: &AppState) {
    let state = state.clone();
    let mut shutdown = state.resume_shutdown.clone();
    tokio::spawn(async move {
        state.core.lock().await.prepare_environments_automatically();
        while !*shutdown.borrow() {
            let worked = match prepare_next(&state).await {
                Ok(worked) => worked,
                Err(error) => {
                    tracing::warn!(%error, "an environment could not be prepared");
                    false
                }
            };
            if worked {
                continue;
            }
            super::background_work::begin_next(&state).await;
            tokio::select! {
                _ = tokio::time::sleep(LOOK_EVERY) => {}
                () = state.environment_setup_wake.notified() => {}
                _ = shutdown.wait_for(|stops| *stops) => return,
            }
        }
    });
}

/// Looks at the next Project that is due and does what follows. Whether
/// there was one.
async fn prepare_next(state: &AppState) -> Result<bool, CoreError> {
    let due = state
        .core
        .lock()
        .await
        .due_environment_look(termloop_platform::current_epoch_ms());
    let Some((project_id, detection)) = due else {
        return Ok(false);
    };
    let detected = tokio::task::spawn_blocking(move || detection.run())
        .await
        .unwrap_or_else(|_| DetectedEnvironment::lost());
    let step = state
        .core
        .lock()
        .await
        .begin_automatic_set_up(&project_id, detected);
    // Also when nothing begins: it is no longer looked at.
    invalidate(state, vec![ProjectionTopic::Project]).await;
    match step? {
        AutomaticStep::Nothing => {}
        AutomaticStep::SetUp(plan) => carry_out(*plan, state.clone()).await,
        AutomaticStep::WarmUp => {
            let started =
                super::playbook_run_command::warm_cache(json!({ "projectId": project_id }), state)
                    .await?;
            if started["started"] != true {
                tracing::info!(reason = %started["reason"], "a dependency cache was not refreshed");
            }
        }
    }
    Ok(true)
}

/// `project.runEnvironmentRetry`.
pub(super) async fn retry(params: Value, state: &AppState) -> Result<Value, CoreError> {
    let answered = state.core.lock().await.retry_environment(&params)?;
    state.environment_setup_wake.notify_one();
    invalidate(state, vec![ProjectionTopic::Project]).await;
    Ok(answered)
}

fn answer(refusal: Option<&str>) -> Value {
    match refusal {
        None => json!({ "accepted": true }),
        Some(refusal) => json!({ "accepted": false, "refusal": refusal }),
    }
}

/// `project.runEnvironmentDetect`: what the server would set up.
pub(super) async fn detect(params: Value, state: &AppState) -> Result<Value, CoreError> {
    Ok(look(&params, state).await?.to_json())
}

async fn look(params: &Value, state: &AppState) -> Result<DetectedEnvironment, CoreError> {
    let detection = state.core.lock().await.plan_environment_detection(params)?;
    Ok(tokio::task::spawn_blocking(move || detection.run())
        .await
        .unwrap_or_else(|_| DetectedEnvironment::lost()))
}

/// `project.runEnvironmentSetUp`: looks again, and starts in the background
/// when that is still what the admin was shown.
pub(super) async fn set_up(params: Value, state: &AppState) -> Result<Value, CoreError> {
    let ProjectRunEnvironmentSetUpParams {
        project_id,
        proposal_hash,
    } = serde_json::from_value(params)
        .map_err(|_| CoreError::InvalidParams("proposalHash".into()))?;
    let refusal = state
        .core
        .lock()
        .await
        .environment_set_up_refusal(&project_id);
    if refusal.is_some() {
        return Ok(answer(refusal));
    }
    let detected = look(&json!({ "projectId": project_id }), state).await?;
    let plan = match state.core.lock().await.begin_environment_set_up(
        &project_id,
        &proposal_hash,
        detected,
    )? {
        Ok(plan) => plan,
        Err(refusal) => return Ok(answer(Some(refusal))),
    };
    // At once: a caller that leaves must not leave it begun and never run.
    tokio::spawn(carry_out(plan, state.clone()));
    Ok(answer(None))
}

async fn carry_out(plan: termloop_core::EnvironmentSetupPlan, state: AppState) {
    let run_id = plan.run_id().to_owned();
    let cancellation = plan.cancellation();
    let mut shutdown = state.resume_shutdown.clone();
    let worker = {
        let (state, run_id) = (state.clone(), run_id.clone());
        let handle = tokio::runtime::Handle::current();
        tokio::task::spawn_blocking(move || {
            plan.run(|step| {
                handle.block_on(async {
                    let reached = state
                        .core
                        .lock()
                        .await
                        .environment_set_up_reached(&run_id, step);
                    if let Err(error) = reached {
                        tracing::warn!(%error, "a step of an environment setup was not recorded");
                    }
                    invalidate(&state, vec![ProjectionTopic::Project]).await;
                });
                if step == EnvironmentSetupStep::Agent {
                    handle.spawn(agent::start(state.clone(), run_id.clone()));
                }
            })
        })
    };
    invalidate(&state, vec![ProjectionTopic::Project]).await;
    let end = tokio::select! {
        end = worker => end.unwrap_or_else(|_| EnvironmentSetupEnd::lost()),
        // It stays recorded as under way, so the next start of the server
        // finds that it was interrupted.
        _ = shutdown.wait_for(|stops| *stops) => {
            cancellation.cancel();
            return;
        }
    };
    let finished = state
        .core
        .lock()
        .await
        .finish_environment_set_up(&run_id, end);
    if let Err(error) = finished {
        tracing::warn!(%error, "the end of an environment setup could not be recorded");
    }
    state.environment_setup_wake.notify_one();
    invalidate(
        &state,
        vec![
            ProjectionTopic::Project,
            ProjectionTopic::Routine,
            ProjectionTopic::Playbook,
        ],
    )
    .await;
    // Its agent, if it had one.
    super::playbook_evaluation::reap_obsolete_evaluators(&state).await;
    remove_ended_containers(&state).await;
    state.tracker_runtime_wake.notify_one();
    // One that did not work may have left an image, too.
    remove_unneeded_images(&state).await;
}

/// Removes the images of earlier setups that no Project names any more.
/// Whether none is left: one a container still uses stays until the next time.
pub(super) async fn remove_unneeded_images(state: &AppState) -> bool {
    let Some(runtime) = state.core.lock().await.run_containers() else {
        return true;
    };
    let listing = runtime.clone();
    let listed = tokio::task::spawn_blocking(move || listing.environment_images()).await;
    let Ok(Some(listed)) = listed else {
        return false;
    };
    // Asked after the listing, so an image made meanwhile is not in it.
    let unneeded = state.core.lock().await.unneeded_environment_images(listed);
    tokio::task::spawn_blocking(move || remove_images(&runtime, &unneeded))
        .await
        .unwrap_or(false)
}

fn remove_images(runtime: &ContainerRuntime, unneeded: &[String]) -> bool {
    unneeded.iter().fold(true, |gone, image| {
        let removed = runtime.remove_environment_image(image);
        if !removed {
            tracing::warn!("an unneeded environment image could not be removed yet");
        }
        removed && gone
    })
}

/// `project.runEnvironmentSetUpCancel`.
pub(super) async fn cancel(params: Value, state: &AppState) -> Result<Value, CoreError> {
    let ProjectIdParams { project_id } =
        serde_json::from_value(params).map_err(|_| CoreError::InvalidParams("projectId".into()))?;
    let cancelled = state
        .core
        .lock()
        .await
        .cancel_environment_set_up(&project_id);
    Ok(answer(cancelled.err()))
}

/// `project.agentDockerSet`. The image is downloaded meanwhile; a job that
/// starts before it is there goes on without a Docker and is told so.
pub(super) async fn set_docker(params: Value, state: &AppState) -> Result<Value, CoreError> {
    let (answer, runtime) = state.core.lock().await.set_agent_docker(&params)?;
    if let Some(runtime) = runtime {
        tokio::task::spawn_blocking(move || runtime.ensure_docker_image());
    }
    state.environment_setup_wake.notify_one();
    invalidate(state, vec![ProjectionTopic::Project]).await;
    Ok(answer)
}

/// What a Project's own commands printed is for admins only.
pub(super) fn without_output(environment: &mut Value) {
    if let Some(set_up) = environment.get_mut("setUp").and_then(Value::as_object_mut) {
        set_up.remove("output");
        if let Some(build) = set_up.get_mut("build").and_then(Value::as_object_mut) {
            build.remove("output");
        }
    }
    let attempts = environment
        .pointer_mut("/automation/attempts")
        .and_then(Value::as_array_mut);
    for attempt in attempts.into_iter().flatten() {
        if let Some(attempt) = attempt.as_object_mut() {
            attempt.remove("output");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_viewer_sees_how_a_setup_went_but_not_what_was_printed() {
        let mut environment = json!({"setUp": {
            "state": "succeeded",
            "output": "secret",
            "build": {"command": "npm run build", "outcome": "failed", "output": "secret"},
        }, "automation": {"attempts": [{"failure": "cacheFailed", "output": "secret"}]}});
        without_output(&mut environment);
        assert_eq!(
            environment["setUp"],
            json!({"state": "succeeded", "build": {"command": "npm run build", "outcome": "failed"}})
        );
        assert_eq!(
            environment["automation"]["attempts"],
            json!([{"failure": "cacheFailed"}])
        );
        let mut never = json!({"cache": {"output": "kept"}});
        without_output(&mut never);
        assert_eq!(never, json!({"cache": {"output": "kept"}}));
    }
}
