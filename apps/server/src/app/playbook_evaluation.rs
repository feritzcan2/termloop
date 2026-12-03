use serde_json::{Value, json};
use std::sync::atomic::Ordering;
use termloop_contract::current::{
    PlaybookEvaluationCompleteParams, PlaybookEvaluationCriterionInput, ProjectionTopic,
    RoutineAssignmentStatus,
};
use termloop_core::companion_integrations::tracker_runtime::StewardRoutineClaim;
use termloop_core::session_launch::PlaybookEvaluationLaunch;
use termloop_core::{CoreError, PlaybookCriterionCheck, PlaybookCriterionStatus};

use super::AppState;

const STEP_ROUTING_RETRY_MS: u64 = 30_000;

pub(super) fn invalid_report_message(arguments: &Value) -> String {
    let evidence_size = arguments["evidence"]
        .as_str()
        .map(|evidence| format!(" Received {} bytes.", evidence.len()))
        .unwrap_or_default();
    format!(
        "Expected checkId, status, evidence (1-600 UTF-8 bytes), and optional criteria (at most 12).{evidence_size} Nothing was recorded; correct the arguments and retry the same check."
    )
}

fn criterion_checks(
    criteria: Vec<PlaybookEvaluationCriterionInput>,
) -> Result<Vec<PlaybookCriterionCheck>, CoreError> {
    criteria
        .into_iter()
        .map(|input| {
            let status = match input.status.as_str() {
                "met" => PlaybookCriterionStatus::Met,
                "unmet" => PlaybookCriterionStatus::Unmet,
                "unknown" => PlaybookCriterionStatus::Unknown,
                _ => return Err(CoreError::InvalidParams("criteria".into())),
            };
            Ok(PlaybookCriterionCheck {
                criterion: input.criterion,
                status,
                evidence: input.evidence,
            })
        })
        .collect()
}

/// Both scheduled wakes and explicit next-assignment calls use this path.
pub(super) async fn route_assignment(
    state: &AppState,
    claim: &mut StewardRoutineClaim,
) -> Result<bool, CoreError> {
    let outcome = state.core.lock().await.plan_playbook_evaluation(claim)?;
    let delegated = match outcome {
        PlaybookEvaluationLaunch::Steward(result) => {
            claim.result = result;
            Ok(false)
        }
        PlaybookEvaluationLaunch::Delegated(result) | PlaybookEvaluationLaunch::Skipped(result) => {
            claim.result = result;
            Ok(true)
        }
        PlaybookEvaluationLaunch::Fork {
            plan,
            check_id,
            result,
        } => {
            let launched = super::control::launch_playbook_evaluation_fork(*plan, state).await;
            settle_evaluator_launch(state, claim, launched, check_id, result).await
        }
        PlaybookEvaluationLaunch::Fresh {
            plan,
            check_id,
            result,
        } => {
            let launched = super::agent_launch::execute_agent_launch(state, *plan).await;
            settle_evaluator_launch(state, claim, launched, check_id, result).await
        }
    }?;
    if delegated || claim.result.get("step").is_some_and(Value::is_object) {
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
    Ok(delegated)
}

async fn settle_evaluator_launch(
    state: &AppState,
    claim: &mut StewardRoutineClaim,
    launched: Result<Value, CoreError>,
    check_id: String,
    result: Value,
) -> Result<bool, CoreError> {
    match launched {
        Ok(_) => {
            claim.result = result;
        }
        Err(error) => {
            tracing::warn!(%error, "Task Playbook evaluator unavailable; leaving the step waiting");
            claim.result = state
                .core
                .lock()
                .await
                .fail_playbook_evaluation_launch(&check_id)?;
            reap_obsolete_evaluators(state).await;
        }
    }
    Ok(true)
}

/// Routes one admitted step claim to its evaluator. A claim that cannot be
/// routed is handed back with a short floor so it is retried, not spun. A
/// step with a deterministic check is first answered from a live Git-host
/// read; only an undecided or fallen-back read reaches its Routine.
pub(super) async fn route_playbook_step(state: AppState, mut claim: StewardRoutineClaim) {
    if super::playbook_deterministic::try_record(&state, &claim).await {
        state.tracker_runtime_wake.notify_one();
        return;
    }
    if let Err(error) = route_assignment(&state, &mut claim).await {
        tracing::warn!(%error, "Playbook step routing failed");
        if let Some(capability) = claim.capability.as_ref() {
            let retry_at =
                termloop_platform::current_epoch_ms().saturating_add(STEP_ROUTING_RETRY_MS);
            state
                .core
                .lock()
                .await
                .postpone_playbook_step(capability, retry_at);
        }
    }
    state.tracker_runtime_wake.notify_one();
}

pub(super) async fn complete(
    token: &str,
    params: PlaybookEvaluationCompleteParams,
    state: &AppState,
) -> Result<Value, CoreError> {
    let verdict = match params.status {
        RoutineAssignmentStatus::Satisfied => Some(
            termloop_core::companion_integrations::playbook_runtime::PlaybookStepVerdict::Passed,
        ),
        RoutineAssignmentStatus::Pending => Some(
            termloop_core::companion_integrations::playbook_runtime::PlaybookStepVerdict::Waiting,
        ),
        RoutineAssignmentStatus::Blocked => Some(
            termloop_core::companion_integrations::playbook_runtime::PlaybookStepVerdict::Blocked,
        ),
        RoutineAssignmentStatus::Rewind => None,
    };
    let criteria = criterion_checks(params.criteria.unwrap_or_default())?;
    let completion = {
        let mut core = state.core.lock().await;
        match verdict {
            Some(verdict) => core.complete_playbook_evaluation(
                token,
                &params.check_id,
                verdict,
                params.evidence,
                criteria,
                params.due_in_seconds,
                params
                    .waiting_on
                    .map(|waiting_on| serde_json::to_value(waiting_on).unwrap_or(Value::Null)),
                params
                    .proposed_watch
                    .map(|watch| serde_json::to_value(watch).unwrap_or(Value::Null)),
            ),
            None => core.complete_playbook_evaluation_rewind(
                token,
                &params.check_id,
                params.evidence,
                criteria,
            ),
        }
    };
    let completion = match completion {
        Err(CoreError::TrackerReportStale) => {
            // The fork stops on a stale answer. Retire it and re-queue the
            // step now instead of leaving the Task shown as checking until
            // the claim deadline.
            let cleanup_state = state.clone();
            tokio::spawn(async move {
                reap_obsolete_evaluators(&cleanup_state).await;
                cleanup_state.tracker_runtime_wake.notify_one();
            });
            return Err(CoreError::TrackerReportStale);
        }
        completion => completion?,
    };
    let project_id = completion["projectId"]
        .as_str()
        .expect("Core completion project");
    let result = &completion["result"];
    if result.get("watchProposal").is_some() {
        let state_revision = state.core.lock().await.state_revision();
        super::invalidation::queue_invalidation(
            &state.invalidation_requests,
            super::invalidation::InvalidationRequest {
                topics: vec![ProjectionTopic::Companion],
                state_revision,
                observation_sequence: state.observation_sequence.load(Ordering::Relaxed),
            },
        )
        .await;
        // An approval the user gave once for every watch needs the Steward
        // to add this one now.
        if result["watchProposal"]["autoApproved"] == true {
            super::companion_supervisor::enqueue_current_steward_wake(
                state,
                project_id,
                termloop_contract::current::CompanionWakeReason::UserMessage,
            )
            .await;
        }
    }
    super::mcp::finish_routine_report_for(
        project_id,
        state,
        super::mcp::step_verdict_wake(result),
        vec![
            ProjectionTopic::Routine,
            ProjectionTopic::Playbook,
            ProjectionTopic::Task,
        ],
    )
    .await;
    state.tracker_runtime_wake.notify_one();
    let cleanup_state = state.clone();
    tokio::spawn(async move {
        reap_obsolete_evaluators(&cleanup_state).await;
    });
    Ok(json!({"status": "completed", "stewardReviewRequired": result["stewardReviewRequired"]}))
}

pub(super) async fn reap_obsolete_evaluators(state: &AppState) {
    let (sessions, changed_revision) = {
        let mut core = state.core.lock().await;
        let before = core.state_revision();
        let sessions = core.obsolete_playbook_evaluator_sessions();
        (
            sessions,
            (before != core.state_revision()).then_some(core.state_revision()),
        )
    };
    if let Some(state_revision) = changed_revision {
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
    let sessions = match sessions {
        Ok(sessions) => sessions,
        Err(error) => {
            tracing::warn!(%error, "Playbook evaluator cleanup deferred");
            return;
        }
    };
    for session_id in sessions {
        match super::control::terminate_session(json!({"sessionId": session_id}), state).await {
            Ok(_) | Err(CoreError::NotFound) => {}
            Err(error) => {
                tracing::warn!(%error, "Playbook evaluator termination deferred");
                continue;
            }
        }
        let retired = {
            state
                .core
                .lock()
                .await
                .retire_playbook_evaluator_descriptor(&session_id)
        };
        match retired {
            Ok(()) => {
                let state_revision = state.core.lock().await.state_revision();
                super::invalidation::queue_durable_commit_invalidation(
                    state,
                    super::invalidation::CommitImpact::SessionAgent,
                    state_revision,
                )
                .await;
            }
            Err(CoreError::NotFound) => {}
            Err(error) => {
                tracing::warn!(%error, "Playbook evaluator descriptor retirement deferred");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_report_explains_the_advertised_byte_limit_without_echoing_evidence() {
        let tools: Value =
            serde_json::from_str(termloop_contract::current::MCP_TOOL_DEFINITIONS_JSON).unwrap();
        let schema = &tools
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "playbook_evaluation_complete")
            .unwrap()["inputSchema"];
        let limit = schema["properties"]["evidence"]["x-utf8-max-bytes"]
            .as_u64()
            .unwrap();
        let message = invalid_report_message(&json!({"evidence": "ş".repeat(620)}));
        assert!(message.contains(&format!("1-{limit} UTF-8 bytes")));
        assert!(message.contains("Received 1240 bytes"));
        assert!(message.contains("Nothing was recorded"));
        assert!(message.contains("retry the same check"));
        assert!(!message.contains('ş'));
        assert!(message.len() <= 256);
        assert!(!invalid_report_message(&json!({})).contains("Received"));
    }
}
