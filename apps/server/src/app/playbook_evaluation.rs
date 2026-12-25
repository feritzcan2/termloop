use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use termloop_contract::current::{
    PlaybookEvaluationCompleteParams, PlaybookEvaluationCriterionInput, ProjectionTopic,
    RoutineAssignmentStatus,
};
use termloop_core::companion_integrations::playbook_watch::WATCH_COMMAND_TIMEOUT;
use termloop_core::companion_integrations::playbook_watch_admission::PlaybookWatchDryRun;
use termloop_core::companion_integrations::tracker_runtime::StewardRoutineClaim;
use termloop_core::session_launch::PlaybookEvaluationLaunch;
use termloop_core::{
    CoreError, EvaluationWorkspaceFailure, EvaluationWorkspaceStep, PlaybookCriterionCheck,
    PlaybookCriterionStatus,
};

use super::AppState;

const STEP_ROUTING_RETRY_MS: u64 = 30_000;
/// Two bounded watch reads and the pause between them; a dry run that
/// outlives this counts as failed.
const PROPOSED_WATCH_DRY_RUN_TIMEOUT: std::time::Duration = WATCH_COMMAND_TIMEOUT
    .saturating_mul(2)
    .saturating_add(std::time::Duration::from_secs(5));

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
    let outcome = plan_in_workspace(state, claim).await;
    super::playbook_run_command::remove_ended_containers(state).await;
    let outcome = outcome?;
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

/// Plans the claimed step's evaluator. An unattended one first gets a
/// workspace at the commit it judges; preparing that runs Git and the network,
/// so it happens between two holds of the core lock. A Desktop daemon has no
/// unattended ones.
async fn plan_in_workspace(
    state: &AppState,
    claim: &mut StewardRoutineClaim,
) -> Result<PlaybookEvaluationLaunch, CoreError> {
    if !state.product.is_teams() {
        return state.core.lock().await.plan_playbook_evaluation(claim);
    }
    // Before anything is leased: looking at the account may take seconds.
    let services = state.core.lock().await.outside_services_of_claim(claim);
    if !services.is_empty() {
        super::outside_action::note_services(state, &services, std::time::Instant::now()).await;
    }
    let preparation = {
        let mut core = state.core.lock().await;
        if !core.ask_change_comparison(claim)? {
            return Ok(PlaybookEvaluationLaunch::Skipped(claim.result.clone()));
        }
        match core.lease_evaluation_workspace(claim)? {
            EvaluationWorkspaceStep::NotNeeded => return core.plan_playbook_evaluation(claim),
            EvaluationWorkspaceStep::Answered(result) => {
                return Ok(PlaybookEvaluationLaunch::Skipped(result));
            }
            EvaluationWorkspaceStep::Prepare(preparation) => preparation,
        }
    };
    let prepared = tokio::task::spawn_blocking(move || preparation.prepare())
        .await
        .unwrap_or(Err(EvaluationWorkspaceFailure::Failed));
    match &prepared {
        Err(failure) => {
            tracing::warn!(?failure, "Playbook evaluation workspace not prepared");
        }
        Ok(prepared) if !prepared.ci_results_were_read() => {
            tracing::warn!("Playbook evaluation starts without CI results: they were not read");
        }
        Ok(_) => {}
    }
    let mut core = state.core.lock().await;
    match core.settle_evaluation_workspace(claim, prepared)? {
        Some(result) => Ok(PlaybookEvaluationLaunch::Skipped(result)),
        None => {
            let planned = core.plan_playbook_evaluation(claim);
            // Nothing started in it when the plan failed or took another way.
            core.release_ended_evaluation_workspaces();
            planned
        }
    }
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
    let check_id = params.check_id.clone();
    let criteria = criterion_checks(params.criteria.unwrap_or_default())?;
    let proposed_watch = params
        .proposed_watch
        .map(|watch| serde_json::to_value(watch).unwrap_or(Value::Null));
    // A proposed watch is read twice on its sample reference before anyone
    // sees it, outside the core lock.
    let dry_run_plan = match (&verdict, &proposed_watch) {
        (Some(_), Some(watch)) => {
            state
                .core
                .lock()
                .await
                .plan_proposed_watch_dry_run(token, &params.check_id, watch)
        }
        _ => None,
    };
    let dry_run = match dry_run_plan {
        Some(plan) => tokio::time::timeout(
            PROPOSED_WATCH_DRY_RUN_TIMEOUT,
            tokio::task::spawn_blocking(move || plan.run()),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .or(Some(PlaybookWatchDryRun::Failed)),
        None => None,
    };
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
                proposed_watch,
                dry_run,
            ),
            None => core.complete_playbook_evaluation_rewind(
                token,
                &params.check_id,
                params.evidence,
                criteria,
            ),
        }
    };
    if let Err(error) = &completion {
        // The evaluator only learns a short reason; the daemon keeps the
        // whole one. Evidence is never logged.
        tracing::warn!(check_id = %check_id, %error, "Playbook evaluation verdict refused");
    }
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

/// How long an agent whose run is over stays. Mostly the run ended with the
/// very call the agent is still waiting on, and it should hear that its work
/// was taken instead of losing the connection.
const HEARS_ITS_ANSWER: Duration = Duration::from_secs(5);

/// When each Session was first seen without a run.
pub(super) type RunIsOver = Arc<std::sync::Mutex<HashMap<String, Instant>>>;

/// Those of `sessions` that had their time. For each of the others another
/// look follows.
fn had_their_time(state: &AppState, sessions: Vec<(String, bool)>) -> Vec<String> {
    let now = Instant::now();
    let mut over = state
        .run_is_over
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    over.retain(|known, _| sessions.iter().any(|(id, _)| id == known));
    let (go, stay): (Vec<_>, Vec<_>) = sessions.into_iter().partition(|(id, is_running)| {
        !is_running
            || over
                .get(id)
                .is_some_and(|since| now.duration_since(*since) >= HEARS_ITS_ANSWER)
    });
    let mut is_new = false;
    for (id, _) in stay {
        over.entry(id).or_insert_with(|| {
            is_new = true;
            now
        });
    }
    if is_new {
        let state = state.clone();
        tokio::spawn(async move {
            tokio::time::sleep(HEARS_ITS_ANSWER).await;
            // Boxed, as this look may ask for the next one.
            Box::pin(reap_obsolete_evaluators(&state)).await;
            state.tracker_runtime_wake.notify_one();
        });
    }
    go.into_iter().map(|(id, _)| id).collect()
}

pub(super) async fn reap_obsolete_evaluators(state: &AppState) {
    let (sessions, changed_revision, blocked) = {
        let mut core = state.core.lock().await;
        let before = core.state_revision();
        let sessions = core.obsolete_playbook_evaluator_sessions().map(|sessions| {
            sessions
                .into_iter()
                .map(|id| {
                    let is_running = core.session_is_running(&id);
                    (id, is_running)
                })
                .collect::<Vec<_>>()
        });
        (
            sessions,
            (before != core.state_revision()).then_some(core.state_revision()),
            core.take_unattended_evaluation_verdicts(),
        )
    };
    // A stuck unattended evaluator's step was recorded as blocked; the
    // Steward hears about it exactly as about a reported verdict.
    for (project_id, result) in blocked {
        super::mcp::finish_routine_report_for(
            &project_id,
            state,
            super::mcp::step_verdict_wake(&result),
            vec![
                ProjectionTopic::Routine,
                ProjectionTopic::Playbook,
                ProjectionTopic::Task,
            ],
        )
        .await;
    }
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
    for session_id in had_their_time(state, sessions) {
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
    // An evaluator that ended or was just stopped leaves its workspace to
    // whoever waits for one.
    if state.product.is_teams()
        && state
            .core
            .lock()
            .await
            .release_ended_evaluation_workspaces()
    {
        state.tracker_runtime_wake.notify_one();
    }
    super::playbook_run_command::remove_ended_containers(state).await;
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
