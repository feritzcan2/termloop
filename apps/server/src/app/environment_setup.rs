//! Setting up a Project's run environment with one button. Reading the
//! repository and everything the container engine does block, so both run on
//! blocking workers and never under the core lock.

use serde_json::{Value, json};
use termloop_contract::current::{
    ProjectIdParams, ProjectRunEnvironmentSetUpParams, ProjectionTopic,
};
use termloop_core::{ContainerRuntime, CoreError, DetectedEnvironment, EnvironmentSetupEnd};

use super::AppState;
use super::playbook_run_command::{invalidate, remove_ended_containers};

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
    let is_on = finished.unwrap_or_else(|error| {
        tracing::warn!(%error, "the end of an environment setup could not be recorded");
        false
    });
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
    if is_on {
        remove_unneeded_images(&state).await;
    }
}

/// Removes the images of earlier setups that no Project names any more.
async fn remove_unneeded_images(state: &AppState) {
    let Some(runtime) = state.core.lock().await.run_containers() else {
        return;
    };
    let listing = runtime.clone();
    let listed = tokio::task::spawn_blocking(move || listing.environment_images()).await;
    let Ok(Some(listed)) = listed else {
        return;
    };
    // Asked after the listing, so an image made meanwhile is not in it.
    let unneeded = state.core.lock().await.unneeded_environment_images(listed);
    let _ = tokio::task::spawn_blocking(move || remove_images(&runtime, &unneeded)).await;
}

/// One a container still uses stays until the next setup.
fn remove_images(runtime: &ContainerRuntime, unneeded: &[String]) {
    for image in unneeded {
        if !runtime.remove_environment_image(image) {
            tracing::warn!("an unneeded environment image could not be removed yet");
        }
    }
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

/// What a Project's own commands printed is for admins only.
pub(super) fn without_output(environment: &mut Value) {
    if let Some(set_up) = environment.get_mut("setUp").and_then(Value::as_object_mut) {
        set_up.remove("output");
        if let Some(build) = set_up.get_mut("build").and_then(Value::as_object_mut) {
            build.remove("output");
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
        }});
        without_output(&mut environment);
        assert_eq!(
            environment["setUp"],
            json!({"state": "succeeded", "build": {"command": "npm run build", "outcome": "failed"}})
        );
        let mut never = json!({"cache": {"output": "kept"}});
        without_output(&mut never);
        assert_eq!(never, json!({"cache": {"output": "kept"}}));
    }
}
