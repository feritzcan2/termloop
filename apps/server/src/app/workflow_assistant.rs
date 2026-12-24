//! The workflow assistant. Admins talk to it over the control connection;
//! its agent answers over MCP, where nothing it can call changes a workflow.

use std::sync::atomic::Ordering;

use serde_json::Value;
use termloop_contract::current::ProjectionTopic;
use termloop_core::session_launch::AgentLaunchPlan;
use termloop_core::{ChangeHistoryCount, ChangeHistoryFailure, CoreError, PlaybookDecisionActor};

use super::AppState;

/// The only two tools of its agent.
pub(super) const READ_TOOL: &str = "workflow_assistant_read";
/// How long the assistant answers from one look at the agent's account.
const SERVICES_KEPT: std::time::Duration = std::time::Duration::from_secs(5 * 60);
pub(super) const REPLY_TOOL: &str = "workflow_assistant_reply";

/// `workflowAssistant.*` except `get`, which only reads. `actor` is who the
/// connection belongs to.
pub(super) async fn change(
    method: &str,
    params: Value,
    actor: PlaybookDecisionActor,
    state: &AppState,
) -> Result<Value, CoreError> {
    // The server's own conversation has methods of its own.
    if params["projectId"] == termloop_core::CONTAINER_ASSISTANT_CONVERSATION_ID {
        return Err(CoreError::NotFound);
    }
    let now = termloop_platform::current_epoch_ms();
    let mut core = state.core.lock().await;
    let mut steward_change = None;
    let answer = match method {
        "workflowAssistant.send" => core.send_to_workflow_assistant(params, actor, now)?,
        "workflowAssistant.findChangePath" => core.find_change_path(params, actor, now)?,
        "workflowAssistant.cancel" => core.cancel_workflow_assistant(params)?,
        "workflowAssistant.clear" => core.clear_workflow_assistant(params)?,
        "workflowAssistant.discard" => core.discard_workflow_proposal(params)?,
        "workflowAssistant.apply" => {
            let (answer, effects) = core.apply_workflow_proposal(params, actor, now)?;
            steward_change = effects.steward_change;
            answer
        }
        _ => return Err(CoreError::MethodNotFound),
    };
    drop(core);
    if answer["accepted"] != true {
        return Ok(answer);
    }
    match method {
        "workflowAssistant.cancel" => {
            // Its agent is gone, or on its way, when this answers.
            super::playbook_evaluation::reap_obsolete_evaluators(state).await;
        }
        "workflowAssistant.apply" => {
            // What a step's check may report ended with the old question.
            let core = state.core.lock().await;
            if let Ok(mut capabilities) = state.tracker_report_capabilities.lock() {
                capabilities.retain_current(&core, now);
            }
        }
        _ => {}
    }
    invalidate(
        state,
        vec![ProjectionTopic::Playbook, ProjectionTopic::Routine],
    )
    .await;
    if let Some(change) = steward_change {
        super::steward_change::finish_steward_change(state, change).await;
    }
    state.tracker_runtime_wake.notify_one();
    Ok(answer)
}

/// Ends the answers that are over and starts the ones whose turn it is.
pub(super) async fn advance(state: &AppState) {
    // A process that was let go may still write the conversation the next
    // message goes on with.
    let waits = state.core.lock().await.waits_for_an_ending_assistant_run();
    if waits {
        super::playbook_evaluation::reap_obsolete_evaluators(state).await;
    }
    let (changed, due, counts) = {
        let mut core = state.core.lock().await;
        let now = termloop_platform::current_epoch_ms();
        let ended = core.end_finished_workflow_assistant(now);
        let (due, changed) = core.plan_due_workflow_assistant(now);
        (ended || changed, due, core.plan_due_change_counts())
    };
    if changed {
        invalidate(state, answered_topics()).await;
    }
    for (turn_id, plan) in due {
        tokio::spawn(launch(state.clone(), turn_id, plan));
    }
    for (turn_id, count) in counts {
        tokio::spawn(count_changes(state.clone(), turn_id, count));
    }
}

/// Reads the repository's history for minutes at most, without the core
/// lock. Its answer always comes back, so the turn never waits for good.
async fn count_changes(state: AppState, turn_id: String, count: ChangeHistoryCount) {
    let counted = tokio::task::spawn_blocking(move || count.count())
        .await
        .unwrap_or(Err(ChangeHistoryFailure::Failed));
    if let Err(error) = state
        .core
        .lock()
        .await
        .finish_change_count(&turn_id, counted)
    {
        tracing::warn!(%error, "what was counted about changes could not be kept");
    }
    invalidate(&state, vec![ProjectionTopic::Playbook]).await;
    state.tracker_runtime_wake.notify_one();
}

async fn look_at_services(state: &AppState) {
    if let Some(since) = std::time::Instant::now().checked_sub(SERVICES_KEPT) {
        super::outside_action::note_services(state, &[], since).await;
    }
}

/// What the assistant answers from, with what the agent's account has. That
/// is looked at from the moment its agent starts, so this waits for the rest
/// of it at most.
pub(super) async fn read(token: &str, state: &AppState) -> Result<Value, CoreError> {
    // Whoever may not read does not start anything either.
    state.core.lock().await.read_workflow_assistant(token)?;
    look_at_services(state).await;
    state.core.lock().await.read_workflow_assistant(token)
}

async fn launch(state: AppState, turn_id: String, plan: Box<AgentLaunchPlan>) {
    if !plan.is_container_assistant() {
        let looking = state.clone();
        tokio::spawn(async move { look_at_services(&looking).await });
    }
    if let Err(error) = super::agent_launch::execute_agent_launch(&state, *plan).await {
        tracing::warn!(%error, "the workflow assistant could not start");
        state
            .core
            .lock()
            .await
            .fail_workflow_assistant_launch(&turn_id);
        invalidate(&state, answered_topics()).await;
    }
    state.tracker_runtime_wake.notify_one();
}

/// Takes its agent's answer as sent. Core reads it itself, so an answer of
/// the wrong shape counts as a correction and is told what is wrong with it.
pub(super) async fn reply(
    token: &str,
    answer: Value,
    state: &AppState,
) -> Result<Value, CoreError> {
    let result = state.core.lock().await.answer_workflow_assistant(
        token,
        answer,
        termloop_platform::current_epoch_ms(),
    )?;
    invalidate(state, answered_topics()).await;
    state.tracker_runtime_wake.notify_one();
    Ok(result)
}

/// Of an answer about a workflow, and of one about the container engine,
/// which clients read with what they show of Projects.
fn answered_topics() -> Vec<ProjectionTopic> {
    vec![ProjectionTopic::Playbook, ProjectionTopic::Project]
}

async fn invalidate(state: &AppState, topics: Vec<ProjectionTopic>) {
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
