//! Requests from a chat. Admins decide over the control connection and the
//! Product Owner answers over MCP. A chat's own connection reports messages
//! to Core, and posts what Core says is due.

use std::sync::atomic::Ordering;

use serde_json::Value;
use termloop_contract::current::ProjectionTopic;
use termloop_core::{
    CoreError, PlaybookDecisionActor, RequestChange, RequestPerson, RequestPersonKind,
    RequestPreparation,
};

use super::AppState;

/// The only two tools of its agent.
pub(super) const REPLY_TOOL: &str = "request_reply";
pub(super) const DEFINE_TOOL: &str = "request_define";

fn admin(actor: PlaybookDecisionActor) -> RequestPerson {
    let (id, name) = match actor {
        PlaybookDecisionActor::Local => ("local".to_owned(), "Admin".to_owned()),
        PlaybookDecisionActor::Device {
            device_id,
            device_name,
        } => (device_id, device_name),
    };
    RequestPerson {
        kind: RequestPersonKind::Admin,
        id,
        name,
    }
}

/// `request.decide`, `request.cancel` and `request.retry`. `actor` is who
/// the connection belongs to.
pub(super) async fn change(
    method: &str,
    params: Value,
    actor: PlaybookDecisionActor,
    state: &AppState,
) -> Result<Value, CoreError> {
    let (answer, change) = state.core.lock().await.change_request(
        method,
        params,
        admin(actor),
        termloop_platform::current_epoch_ms(),
    )?;
    if change == RequestChange::Made {
        if method == "request.cancel" {
            // Its agent is gone, or on its way, when this answers.
            super::playbook_evaluation::reap_obsolete_evaluators(state).await;
        }
        announce(state).await;
    }
    Ok(answer)
}

/// Ends the turns that are over and starts the ones whose time it is.
pub(super) async fn advance(state: &AppState) {
    let (changed, due) = {
        let mut core = state.core.lock().await;
        let now = termloop_platform::current_epoch_ms();
        if let Err(error) = core.forget_old_request_conversations(now) {
            tracing::warn!(%error, "old conversations about requests could not be forgotten");
        }
        let ended = core.end_finished_requests(now);
        let (due, started) = core.plan_due_requests(now);
        (ended || started, due)
    };
    if changed {
        invalidate(state).await;
    }
    for preparation in due {
        tokio::spawn(run_turn(state.clone(), preparation));
    }
}

/// Prepares the checkout without the core lock and starts the agent there.
async fn run_turn(state: AppState, preparation: RequestPreparation) {
    let turn_id = preparation.turn_id().to_owned();
    let prepared = tokio::task::spawn_blocking(move || preparation.prepare())
        .await
        .unwrap_or(Err(termloop_core::EvaluationWorkspaceFailure::Failed));
    let plan = state.core.lock().await.settle_request_preparation(
        &turn_id,
        prepared,
        termloop_platform::current_epoch_ms(),
    );
    if let Some(plan) = plan
        && let Err(error) = super::agent_launch::execute_agent_launch(&state, *plan).await
    {
        tracing::warn!(%error, "the Product Owner could not start");
        state
            .core
            .lock()
            .await
            .fail_request_launch(&turn_id, termloop_platform::current_epoch_ms());
    }
    announce(&state).await;
}

/// Takes its agent's answer as sent. Core reads it itself, so an answer of
/// the wrong shape counts as a correction and is told what is wrong with it.
pub(super) async fn answer(
    token: &str,
    tool: &str,
    answer: Value,
    state: &AppState,
) -> Result<Value, CoreError> {
    let result = state.core.lock().await.answer_request(
        token,
        tool,
        answer,
        termloop_platform::current_epoch_ms(),
    )?;
    announce(state).await;
    Ok(result)
}

/// Tells clients that a request changed and has its next turn looked at. A
/// chat's connection calls it too, after Core recorded a message.
pub(super) async fn announce(state: &AppState) {
    invalidate(state).await;
    state.tracker_runtime_wake.notify_one();
}

pub(super) async fn invalidate(state: &AppState) {
    // Whatever changed may have left something to say in a thread.
    state.request_posts.notify_one();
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
