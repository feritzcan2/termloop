//! First runs of a workflow's steps, and the helpers that learn from them. The
//! container is only waited for on blocking workers, between holds of the core
//! lock.

use std::sync::atomic::Ordering;

use serde_json::{Value, json};
use termloop_contract::current::ProjectionTopic;
use termloop_core::{CoreError, StepHelpPreparation, StepWayCall, StepWayOutcome};

use super::AppState;

pub(super) const TOOL: &str = "step_way_submit";

/// Reads what the runs of the steps came to and starts the helpers whose turn
/// it is.
pub(super) async fn advance(state: &AppState) {
    let (changed, due) = {
        let mut core = state.core.lock().await;
        let now = termloop_platform::current_epoch_ms();
        let ended = core.end_finished_step_helps(now);
        let advanced = core.advance_step_trials(now);
        let (due, changed) = core.plan_due_step_helps(now);
        (ended || advanced || changed, due)
    };
    if changed {
        invalidate(state).await;
    }
    for preparation in due {
        tokio::spawn(launch(state.clone(), preparation));
    }
}

async fn launch(state: AppState, preparation: StepHelpPreparation) {
    let unprepared = preparation.unprepared();
    let prepared = tokio::task::spawn_blocking(move || preparation.prepare())
        .await
        .unwrap_or(unprepared);
    let settled = state
        .core
        .lock()
        .await
        .settle_step_help(prepared, termloop_platform::current_epoch_ms());
    if let Some((run_id, plan)) = settled
        && let Err(error) = super::agent_launch::execute_agent_launch(&state, *plan).await
    {
        tracing::warn!(%error, "the helper of a step could not start");
        state
            .core
            .lock()
            .await
            .fail_step_help_launch(&run_id, termloop_platform::current_epoch_ms());
    }
    super::playbook_run_command::remove_ended_containers(&state).await;
    invalidate(&state).await;
    state.tracker_runtime_wake.notify_one();
}

/// Tries what a helper found in a clean container and saves it on the step.
/// The whole work goes on when the caller leaves, so its outcome is always
/// recorded.
pub(super) async fn submit(
    token: &str,
    arguments: Value,
    state: &AppState,
) -> Result<Value, CoreError> {
    let call = state.core.lock().await.plan_step_way(token, arguments)?;
    let answer = match call {
        StepWayCall::Answered(answer) => {
            settled(state).await;
            answer
        }
        StepWayCall::Proves(proof) => {
            let state = state.clone();
            tokio::spawn(async move {
                let proof = std::sync::Arc::new(*proof);
                let working = proof.clone();
                let outcome = tokio::task::spawn_blocking(move || working.execute())
                    .await
                    .unwrap_or_else(|_| StepWayOutcome::unknown());
                let answer = state.core.lock().await.settle_step_way(&proof, outcome);
                settled(&state).await;
                answer
            })
            .await
            .map_err(|_| CoreError::Store("the submission ended unexpectedly".into()))?
        }
    };
    Ok(json!({ "content": answer.to_string() }))
}

async fn settled(state: &AppState) {
    invalidate(state).await;
    state.tracker_runtime_wake.notify_one();
}

async fn invalidate(state: &AppState) {
    let state_revision = state.core.lock().await.state_revision();
    super::invalidation::queue_invalidation(
        &state.invalidation_requests,
        super::invalidation::InvalidationRequest {
            topics: vec![ProjectionTopic::Playbook],
            state_revision,
            observation_sequence: state.observation_sequence.load(Ordering::Relaxed),
        },
    )
    .await;
}
