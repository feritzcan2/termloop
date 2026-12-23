//! Runs of the agents that change a pull request after a step's judge blocked
//! it. GitHub, Git, and the container are only waited for on blocking
//! workers, between holds of the core lock.

use std::sync::atomic::Ordering;

use serde_json::Value;
use termloop_contract::current::{PlaybookChangeSubmitParams, ProjectionTopic};
use termloop_core::{CoreError, FixerPreparation};

use super::AppState;

pub(super) const TOOL: &str = "playbook_change_submit";

/// Removes what submissions of an earlier daemon left behind. Called before
/// this one can start any.
pub(super) fn sweep_leftovers(state_directory: &std::path::Path) {
    termloop_core::sweep_fixer_commits(state_directory);
}

/// Ends the runs that are over and starts those that are due.
pub(super) async fn advance(state: &AppState) {
    let (ended, due) = {
        let mut core = state.core.lock().await;
        let now = termloop_platform::current_epoch_ms();
        let ended = core.end_finished_fixer_runs(now);
        let due = std::iter::from_fn(|| core.plan_next_fixer(now)).collect::<Vec<_>>();
        (ended, due)
    };
    if ended || !due.is_empty() {
        invalidate(state).await;
    }
    for preparation in due {
        tokio::spawn(start(state.clone(), preparation));
    }
}

async fn start(state: AppState, preparation: FixerPreparation) {
    let unprepared = preparation.unprepared();
    let prepared = tokio::task::spawn_blocking(move || preparation.prepare())
        .await
        .unwrap_or(unprepared);
    let settled = state.core.lock().await.settle_fixer(prepared);
    match settled {
        Ok(Some((run_id, plan))) => {
            if let Err(error) = super::agent_launch::execute_agent_launch(&state, *plan).await {
                tracing::warn!(%error, "Playbook fixer could not start");
                state.core.lock().await.fail_fixer_launch(&run_id);
            }
        }
        // It waits with a reason the clients show, or its step moved on.
        Ok(None) => {}
        Err(error) => tracing::warn!(%error, "Playbook fixer was not started"),
    }
    super::playbook_run_command::remove_ended_containers(&state).await;
    invalidate(&state).await;
    state.tracker_runtime_wake.notify_one();
}

/// Commits and pushes what the caller's own run changed. The whole work goes
/// on when the caller leaves, so its outcome is always recorded.
pub(super) async fn submit(
    token: &str,
    params: PlaybookChangeSubmitParams,
    state: &AppState,
) -> Result<Value, CoreError> {
    // This run was never asked for a cause, and a finding is no change.
    if params
        .outcome
        .as_deref()
        .is_some_and(|said| said != "change")
    {
        return Err(CoreError::ChangeSubmissionRefused(
            termloop_core::ChangeSubmissionRefusal::OutcomeNotAsked,
        ));
    }
    let submission = state
        .core
        .lock()
        .await
        .plan_change_submission(token, &params.summary)?;
    let state = state.clone();
    tokio::spawn(async move {
        let core = state.core.clone();
        let submission = std::sync::Arc::new(submission);
        let working = submission.clone();
        let runtime = tokio::runtime::Handle::current();
        let outcome = tokio::task::spawn_blocking(move || {
            working.execute(|branch| {
                runtime
                    .block_on(async { core.lock().await.fixer_may_push(working.run_id(), branch) })
            })
        })
        .await
        .unwrap_or_else(|_| Err(termloop_core::SubmissionFailure::unknown()));
        match &outcome {
            Ok(pushed) => tracing::info!(files = pushed.files, "Playbook fixer pushed a commit"),
            Err(_) => tracing::info!("Playbook fixer submission refused"),
        }
        let answer = state
            .core
            .lock()
            .await
            .settle_change_submission(&submission, outcome);
        invalidate(&state).await;
        state.tracker_runtime_wake.notify_one();
        answer
    })
    .await
    .map_err(|_| CoreError::Store("the submission ended unexpectedly".into()))
}

pub(super) async fn invalidate(state: &AppState) {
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
