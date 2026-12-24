//! Work people and workflows ask Team agents for. GitHub, Git, and the container are only
//! waited for on blocking workers, between holds of the core lock.

use std::sync::atomic::Ordering;

use serde_json::Value;
use termloop_contract::current::{PlaybookChangeSubmitParams, ProjectionTopic};
use termloop_core::{AgentWorkPreparation, CoreError, PlaybookDecisionActor};

use super::AppState;

/// `agentWork.start`, for every caller: `requested_by` is who the connection
/// it came in on belongs to.
pub(super) async fn start(
    params: Value,
    requested_by: PlaybookDecisionActor,
    state: &AppState,
) -> Result<Value, CoreError> {
    let answer = state
        .core
        .lock()
        .await
        .start_agent_work(params, requested_by)?;
    if answer["accepted"] == true {
        invalidate(state).await;
        state.tracker_runtime_wake.notify_one();
    }
    Ok(answer)
}

/// `agentWork.cancel`. The agent and its container are gone, or on their way,
/// when this answers.
pub(super) async fn cancel(params: Value, state: &AppState) -> Result<Value, CoreError> {
    let answer = state.core.lock().await.cancel_agent_work(params)?;
    if answer["cancelled"] == true {
        super::playbook_evaluation::reap_obsolete_evaluators(state).await;
        invalidate(state).await;
        state.tracker_runtime_wake.notify_one();
    }
    Ok(answer)
}

/// Ends the runs that are over and starts the requests whose turn it is.
pub(super) async fn advance(state: &AppState) {
    let (changed, due) = {
        let mut core = state.core.lock().await;
        let now = termloop_platform::current_epoch_ms();
        let ended = core.end_finished_agent_work(now);
        let workflow = core.advance_workflow_pull_requests(now);
        let started = core.advance_request_builds(now);
        let (due, changed) = core.plan_due_agent_work(now);
        // Why one waits is only known now.
        let requests = core.advance_request_builds(now) || started;
        (ended || workflow || changed || requests, due)
    };
    if changed {
        // Also what a request's thread is told.
        super::request::invalidate(state).await;
    }
    for preparation in due {
        tokio::spawn(launch(state.clone(), preparation));
    }
}

async fn launch(state: AppState, preparation: AgentWorkPreparation) {
    let unprepared = preparation.unprepared();
    let prepared = tokio::task::spawn_blocking(move || preparation.prepare())
        .await
        .unwrap_or(unprepared);
    let settled = state.core.lock().await.settle_agent_work(prepared);
    // Otherwise it waits with a reason the clients show, failed, or was
    // cancelled.
    if let Some((run_id, plan)) = settled
        && let Err(error) = super::agent_launch::execute_agent_launch(&state, *plan).await
    {
        tracing::warn!(%error, "the agent for requested work could not start");
        state.core.lock().await.fail_agent_work_launch(&run_id);
    }
    super::playbook_run_command::remove_ended_containers(&state).await;
    invalidate(&state).await;
    state.tracker_runtime_wake.notify_one();
}

/// Commits and pushes what the caller's own run changed, and opens its pull
/// request. The whole work goes on when the caller leaves, so its outcome is
/// always recorded.
pub(super) async fn submit(
    token: &str,
    params: PlaybookChangeSubmitParams,
    state: &AppState,
) -> Result<Value, CoreError> {
    let mut core = state.core.lock().await;
    let noted = core.settle_work_cause(token, params.outcome.as_deref(), &params.summary)?;
    if let Some(answer) = noted {
        drop(core);
        tracing::info!("an agent found a cause outside the change and submitted nothing");
        invalidate(state).await;
        state.tracker_runtime_wake.notify_one();
        return Ok(answer);
    }
    let submission = core.plan_work_submission(token, &params.summary)?;
    drop(core);
    let state = state.clone();
    tokio::spawn(async move {
        let core = state.core.clone();
        let submission = std::sync::Arc::new(submission);
        let working = submission.clone();
        let runtime = tokio::runtime::Handle::current();
        let outcome = tokio::task::spawn_blocking(move || {
            working.execute(|| {
                runtime.block_on(async { core.lock().await.agent_work_may_push(working.run_id()) })
            })
        })
        .await
        .unwrap_or_else(|_| Err(termloop_core::WorkRefusal::unknown()));
        match &outcome {
            Ok(done) => tracing::info!(files = done.pushed.files, "requested work was pushed"),
            Err(_) => tracing::info!("requested work was not pushed"),
        }
        let answer = state
            .core
            .lock()
            .await
            .settle_work_submission(&submission, outcome);
        invalidate(&state).await;
        state.tracker_runtime_wake.notify_one();
        answer
    })
    .await
    .map_err(|_| CoreError::Store("the submission ended unexpectedly".into()))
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
