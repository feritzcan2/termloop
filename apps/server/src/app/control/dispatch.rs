use std::sync::{Arc, atomic::Ordering};

use serde_json::{Value, json};
use termloop_contract::current as protocol;
use termloop_contract::current::{
    AgentObserveParams, CONTRACT_IDENTITY, ControlRequest, ControlResponse, ControlSubscribeParams,
    ControlSubscribeResult, ErrorCode, ProjectDeleteBlocker, ProjectionInvalidatedPayload,
    ProjectionTopic, ProtocolErrorDetails,
};
use termloop_core::companion_integrations::assistant_session::StewardWakeAdmission;
use tokio::time::{Duration, Instant};

use super::super::core_lock::{in_operation, record_operation_duration};
use super::super::health::refresh_all_health_demands;
use super::super::invalidation::{
    CommitImpact, InvalidationRequest, fallback_mutation_impact,
    invalidate_automatic_git_host_task, queue_changed_commit_invalidation,
    queue_durable_commit_invalidation, refresh_task_presence_for_cwd,
};
use super::super::{AppState, current_epoch_ms};
use super::errors::{
    git_observation_error_response, playbook_exit_error_response, response_conflict,
    response_error, source_control_refusal,
};
use super::handlers::{
    bind_task_branch, cleanup_task_worktree, close_session, close_task, create_skill_definition,
    create_skill_package, delete_project, delete_steward_configuration,
    dismiss_task_worktree_provisioning, dismiss_task_worktree_repair, fork_agent_session,
    get_context_bank_catalog, get_context_bank_file, get_skill_catalog, get_skill_definition,
    get_skill_package, git_host_pull_request_change_list, git_host_pull_request_diff,
    git_host_pull_request_list, inspect_task_worktree_cleanup, inspect_task_worktree_repair,
    launch_agent_session, launch_assistant_prompt_improver, launch_project_run,
    launch_quick_action, launch_run_configuration_improver, launch_settings_improver,
    launch_task_run, launch_task_session, list_deleted_sessions, list_session_history,
    paste_agent_image, preview_agent_session, preview_assistant_prompt_improver,
    preview_project_workflow_session, preview_quick_action, preview_relocate_agent_session,
    preview_relocate_agent_to_project, preview_resume_agent_session,
    preview_run_configuration_improver, preview_session_history_resume, preview_settings_improver,
    preview_task_agent_session, preview_task_workflow_session, project_list_local_branches,
    project_worktree_change_list, project_worktree_diff, project_worktree_pre_image,
    project_worktree_summary, provision_task_worktree, read_session_conversation,
    recreate_reopened_task_worktree, relocate_agent_session, repair_provider_history,
    repair_task_worktree, resolve_context_bank_sibling_conflict, resolve_stale_task_worktree,
    restart_agent_session, restart_agents_for_client_launch, restore_deleted_session,
    resume_agent_session, save_context_bank_file, save_skill_definition, session_history_preview,
    set_skill_deployment, set_steward_configuration, switch_agent_session_account,
    task_branch_commit_change_list, task_branch_commit_diff, task_branch_commit_list,
    task_branch_commit_pre_image, task_branch_commit_summary_list, task_worktree_change_list,
    task_worktree_diff, task_worktree_pre_image, terminate_session,
};
use super::{
    ClientScope, ConnectionOrigin, constant_time_equal, origin_allows_method, scope_allows_method,
};

pub(super) fn companion_transcript_author(scope: ClientScope) -> &'static str {
    match scope {
        ClientScope::Companion => "steward",
        ClientScope::Full => "user",
        ClientScope::ReadOnly | ClientScope::Hook => "",
    }
}

/// Wire trigger mode to the domain value. A scheduled Routine keeps its own
/// cadence; an on-demand one runs only when a pipeline step asks it to check
/// one Task.
fn routine_trigger_mode(value: protocol::RoutineTriggerMode) -> termloop_core::RoutineTriggerMode {
    match value {
        protocol::RoutineTriggerMode::Schedule => termloop_core::RoutineTriggerMode::Schedule,
        protocol::RoutineTriggerMode::OnDemand => termloop_core::RoutineTriggerMode::OnDemand,
    }
}

fn routine_action_handling(
    value: protocol::RoutineActionHandling,
) -> termloop_core::RoutineActionHandling {
    match value {
        protocol::RoutineActionHandling::Off => termloop_core::RoutineActionHandling::Off,
        protocol::RoutineActionHandling::Ask => termloop_core::RoutineActionHandling::Ask,
        protocol::RoutineActionHandling::Auto => termloop_core::RoutineActionHandling::Auto,
    }
}

fn publish_tracker_mutation(
    result: Result<serde_json::Value, termloop_core::CoreError>,
    state: &AppState,
    core: &termloop_core::CoreRuntime,
) -> Result<serde_json::Value, termloop_core::CoreError> {
    if result.is_ok() {
        state.tracker_runtime_wake.notify_one();
        // A step Routine's question is part of the Playbook document.
        let _ = state.invalidation_requests.try_send(InvalidationRequest {
            topics: vec![ProjectionTopic::Routine, ProjectionTopic::Playbook],
            state_revision: core.state_revision(),
            observation_sequence: state.observation_sequence.load(Ordering::Relaxed),
        });
    }
    result
}

async fn restore_configuration_version(
    params: Value,
    state: &AppState,
) -> Result<Value, termloop_core::CoreError> {
    let plan = state
        .core
        .lock()
        .await
        .prepare_configuration_version_restore(params)?;
    apply_configuration_plan(plan, state).await
}

pub(in crate::app) async fn apply_configuration_plan(
    plan: termloop_core::ConfigurationApplicationPlan,
    state: &AppState,
) -> Result<Value, termloop_core::CoreError> {
    let applied_at_epoch_ms = current_epoch_ms();
    let (external, owned) = {
        let mut core = state.core.lock().await;
        if matches!(
            plan.target.target_kind,
            termloop_core::ImproverSessionTargetKind::SettingsSkill
                | termloop_core::ImproverSessionTargetKind::SettingsPrompt
        ) {
            let skill_catalog = (plan.target.target_kind
                == termloop_core::ImproverSessionTargetKind::SettingsSkill)
                .then(|| core.plan_skill_catalog(Some(&plan.project_id)))
                .transpose()?;
            (Some((plan, skill_catalog)), None)
        } else {
            let availability =
                configuration_agent_id(&plan.content)
                    .map(|agent_id| {
                        if state.agent_capabilities.lock().unwrap().clone().iter().any(
                            |capability| capability.agent_id == agent_id && capability.available,
                        ) {
                            termloop_core::AssistantAvailability::Proven
                        } else {
                            termloop_core::AssistantAvailability::Unavailable
                        }
                    })
                    .unwrap_or(termloop_core::AssistantAvailability::Proven);
            let commit = core.apply_owned_configuration_application(
                plan,
                availability,
                applied_at_epoch_ms,
            )?;
            let state_revision = core.state_revision();
            (None, Some((commit.result, commit.effects, state_revision)))
        }
    };

    let (result, effects, state_revision) = if let Some((plan, skill_catalog)) = external {
        apply_external_configuration(&plan, skill_catalog, state).await?;
        let activated_target = plan.target.clone();
        let activated_content = plan.content.clone();
        let mut core = state.core.lock().await;
        let result = core.finish_configuration_application(
            plan,
            activated_target,
            activated_content,
            applied_at_epoch_ms,
        )?;
        (
            Ok(result),
            termloop_core::ConfigurationApplicationEffects::default(),
            core.state_revision(),
        )
    } else {
        owned.expect("owned configuration application result")
    };

    if let Some(change) = effects.steward_change {
        super::super::steward_change::finish_steward_change(state, change).await;
    }
    if effects.tracker_runtime_changed {
        state.tracker_runtime_wake.notify_one();
    }
    let _ = state.invalidation_requests.try_send(InvalidationRequest {
        topics: vec![
            ProjectionTopic::Steward,
            ProjectionTopic::Routine,
            ProjectionTopic::Playbook,
            ProjectionTopic::Run,
            ProjectionTopic::Session,
            ProjectionTopic::AgentStatus,
        ],
        state_revision,
        observation_sequence: state.observation_sequence.load(Ordering::Relaxed),
    });
    result
}

fn configuration_agent_id(content: &str) -> Option<String> {
    let content = content.parse::<Value>().ok()?;
    content
        .get("agentId")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
}

async fn apply_external_configuration(
    plan: &termloop_core::ConfigurationApplicationPlan,
    skill_catalog: Option<termloop_core::SkillCatalogPlan>,
    state: &AppState,
) -> Result<(), termloop_core::CoreError> {
    let target_id = plan
        .target
        .target_id
        .as_deref()
        .ok_or_else(|| termloop_core::CoreError::InvalidParams("targetId".into()))?;
    let expected_content = plan
        .expected_current_content
        .as_deref()
        .ok_or(termloop_core::CoreError::RevisionConflict)?;
    match plan.target.target_kind {
        termloop_core::ImproverSessionTargetKind::SettingsSkill => {
            let catalog = skill_catalog
                .ok_or_else(|| termloop_core::CoreError::InvalidParams("target".into()))?;
            let manager = state.skill_manager.clone();
            let skill_id = target_id.to_owned();
            let next_content = plan.content.clone();
            let expected_content = expected_content.to_owned();
            tokio::task::spawn_blocking(move || {
                let scope = super::handlers::platform_scope(&catalog);
                let current = manager
                    .read_definition(scope.clone(), &skill_id)
                    .map_err(skill_application_error)?;
                if current.content != expected_content {
                    return Err(termloop_core::CoreError::RevisionConflict);
                }
                manager
                    .write_definition(scope, &skill_id, &current.content_sha256, &next_content)
                    .map_err(skill_application_error)?;
                Ok(())
            })
            .await
            .map_err(|_| {
                termloop_core::CoreError::Terminal(
                    "skill definition worker stopped unexpectedly".into(),
                )
            })?
        }
        termloop_core::ImproverSessionTargetKind::SettingsPrompt => {
            let path = std::path::PathBuf::from(target_id);
            if !path.is_absolute()
                || prompt_identity(expected_content) != prompt_identity(&plan.content)
            {
                return Err(termloop_core::CoreError::InvalidParams("content".into()));
            }
            let expected_content = expected_content.to_owned();
            let next_content = plan.content.clone();
            tokio::task::spawn_blocking(move || {
                let current = termloop_platform::read_bounded_file_if_present(&path, 512 * 1024)
                    .map_err(|error| termloop_core::CoreError::Terminal(error.to_string()))?;
                if current
                    .as_deref()
                    .is_some_and(|bytes| bytes != expected_content.as_bytes())
                {
                    return Err(termloop_core::CoreError::RevisionConflict);
                }
                termloop_platform::atomic_replace_private_file(&path, next_content.as_bytes())
                    .map_err(|error| termloop_core::CoreError::Terminal(error.to_string()))
            })
            .await
            .map_err(|_| {
                termloop_core::CoreError::Terminal(
                    "prompt override worker stopped unexpectedly".into(),
                )
            })?
        }
        _ => Err(termloop_core::CoreError::InvalidParams("target".into())),
    }
}

fn prompt_identity(content: &str) -> Option<&str> {
    content.lines().find_map(|line| {
        let value = line.trim().strip_prefix("- id: `")?.strip_suffix('`')?;
        (!value.is_empty()).then_some(value)
    })
}

fn skill_application_error(
    error: termloop_platform::SkillManagerError,
) -> termloop_core::CoreError {
    match error {
        termloop_platform::SkillManagerError::SkillNotFound => termloop_core::CoreError::NotFound,
        termloop_platform::SkillManagerError::StaleDefinition => {
            termloop_core::CoreError::RevisionConflict
        }
        other => termloop_core::CoreError::Terminal(other.to_string()),
    }
}

pub(super) async fn archive_task(
    params: Value,
    state: &AppState,
) -> Result<Value, termloop_core::CoreError> {
    let (plan, runtimes, prepared_revision) = {
        let mut core = state.core.lock().await;
        let plan = core.prepare_task_archive(params)?;
        let runtimes = core.detach_task_archive_runtimes(&plan);
        (plan, runtimes, core.state_revision())
    };
    queue_durable_commit_invalidation(state, CommitImpact::TaskSessionAgent, prepared_revision)
        .await;
    let terminal = state.terminal.clone();
    let session_ids = plan.session_ids().to_vec();
    let retirement =
        tokio::task::spawn_blocking(move || -> Result<(), termloop_core::CoreError> {
            drop(runtimes);
            for session_id in session_ids {
                if terminal
                    .contains_session(&session_id)
                    .map_err(|error| termloop_core::CoreError::Terminal(error.to_string()))?
                {
                    terminal
                        .terminate(&session_id)
                        .map_err(|error| termloop_core::CoreError::Terminal(error.to_string()))?;
                }
            }
            Ok(())
        })
        .await
        .map_err(|error| termloop_core::CoreError::Terminal(error.to_string()))
        .and_then(std::convert::identity);
    if let Err(error) = retirement {
        tracing::warn!(
            %error,
            task_id = plan.task_id(),
            "Task archive retirement needs recovery attention"
        );
        let (recovery, recovery_revision) = {
            let mut core = state.core.lock().await;
            let recovery = core.mark_task_archive_recovery_attention(&plan);
            (recovery, core.state_revision())
        };
        queue_changed_commit_invalidation(
            state,
            CommitImpact::TaskSessionAgent,
            prepared_revision,
            recovery_revision,
        )
        .await;
        recovery?;
        return Err(termloop_core::CoreError::ArchiveRecoveryAttention {
            task_id: plan.task_id().to_owned(),
            operation_id: plan.operation_id().to_owned(),
        });
    }
    let (result, completed_revision) = {
        let mut core = state.core.lock().await;
        let result = core.complete_task_archive(plan);
        (result, core.state_revision())
    };
    queue_changed_commit_invalidation(
        state,
        CommitImpact::TaskSessionAgent,
        prepared_revision,
        completed_revision,
    )
    .await;
    result
}

async fn archive_session(
    params: Value,
    state: &AppState,
) -> Result<Value, termloop_core::CoreError> {
    let (plan, runtime, prepared_revision) = {
        let mut core = state.core.lock().await;
        let plan = core.prepare_session_archive(params)?;
        let runtime = core.detach_session_archive_runtime(&plan);
        (plan, runtime, core.state_revision())
    };
    queue_durable_commit_invalidation(state, CommitImpact::SessionAgent, prepared_revision).await;
    let terminal = state.terminal.clone();
    let session_id = plan.session_id().to_owned();
    let retirement = tokio::task::spawn_blocking(move || {
        drop(runtime);
        if terminal
            .contains_session(&session_id)
            .map_err(|error| termloop_core::CoreError::Terminal(error.to_string()))?
        {
            terminal
                .terminate(&session_id)
                .map_err(|error| termloop_core::CoreError::Terminal(error.to_string()))?;
        }
        Ok::<(), termloop_core::CoreError>(())
    })
    .await
    .map_err(|error| termloop_core::CoreError::Terminal(error.to_string()))
    .and_then(std::convert::identity);
    if let Err(error) = retirement {
        tracing::warn!(
            %error,
            session_id = plan.session_id(),
            "Session archive retirement needs recovery attention"
        );
        let (recovery, recovery_revision) = {
            let mut core = state.core.lock().await;
            let recovery = core.mark_session_archive_recovery_attention(&plan);
            (recovery, core.state_revision())
        };
        queue_changed_commit_invalidation(
            state,
            CommitImpact::SessionAgent,
            prepared_revision,
            recovery_revision,
        )
        .await;
        recovery?;
        return Err(termloop_core::CoreError::InvalidParams(
            "sessionArchiveRecoveryAttention".into(),
        ));
    }
    let (result, completed_revision) = {
        let mut core = state.core.lock().await;
        let result = core.complete_session_archive(plan);
        (result, core.state_revision())
    };
    queue_changed_commit_invalidation(
        state,
        CommitImpact::SessionAgent,
        prepared_revision,
        completed_revision,
    )
    .await;
    result
}

async fn restore_task(params: Value, state: &AppState) -> Result<Value, termloop_core::CoreError> {
    // An archive cleanup killed mid-removal leaves a half-deleted checkout.
    // Finish that journaled removal first, so the settle below sees a removed
    // checkout and restore recreates it instead of reviving the broken folder.
    let interrupted_cleanup = state
        .core
        .lock()
        .await
        .plan_restore_interrupted_cleanup(&params);
    if let Some(cleanup) = interrupted_cleanup
        && let Err(error) = cleanup_task_worktree(cleanup, state).await
    {
        tracing::warn!(%error, "Interrupted archive cleanup could not be finished before restore");
    }
    let (settled, previous_revision, state_revision) = {
        let mut core = state.core.lock().await;
        let previous_revision = core.state_revision();
        let settled = core.settle_archived_task_without_worktree(&params);
        (settled, previous_revision, core.state_revision())
    };
    queue_changed_commit_invalidation(
        state,
        CommitImpact::TaskSessionAgent,
        previous_revision,
        state_revision,
    )
    .await;
    if settled? {
        // The close already removed the checkout, so restore continues as
        // reopen: the checkout comes back and the parked Agents resume in it.
        let (task, session_ids) = reopen_task_and_resume(params, state).await?;
        return Ok(json!({
            "task": task,
            "restored_session_count": session_ids.len(),
            "resume_session_ids": session_ids,
        }));
    }
    let (result, was_archived, previous_revision, state_revision) = {
        let mut core = state.core.lock().await;
        let previous_revision = core.state_revision();
        let was_archived = params
            .get("taskId")
            .and_then(Value::as_str)
            .and_then(|task_id| core.task_current_projection(task_id).ok())
            .is_some_and(|task| !task["archived_at_epoch_ms"].is_null());
        let result = core.handle("task.restore", params.clone());
        (
            result,
            was_archived,
            previous_revision,
            core.state_revision(),
        )
    };
    queue_changed_commit_invalidation(
        state,
        CommitImpact::TaskSessionAgent,
        previous_revision,
        state_revision,
    )
    .await;
    let mut result = result?;
    let mut session_ids = result
        .get("resume_session_ids")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect::<Vec<_>>();
    resume_task_sessions(&session_ids, state).await;
    // Archive closes the Task, so restore always brings it back open. Reopen
    // also takes back any Agents an earlier close parked.
    if was_archived && result["task"]["status"].as_str() == Some("closed") {
        let (task, reopened_session_ids) = reopen_task_and_resume(params, state).await?;
        session_ids.extend(reopened_session_ids);
        result["task"] = task;
        result["restored_session_count"] = json!(session_ids.len());
        result["resume_session_ids"] = json!(session_ids);
    }
    Ok(result)
}

pub(in crate::app) async fn reopen_task(
    params: Value,
    state: &AppState,
) -> Result<Value, termloop_core::CoreError> {
    reopen_task_and_resume(params, state)
        .await
        .map(|(task, _)| task)
}

async fn reopen_task_and_resume(
    params: Value,
    state: &AppState,
) -> Result<(Value, Vec<String>), termloop_core::CoreError> {
    recreate_reopened_task_worktree(&params, state).await;
    let (result, previous_revision, state_revision) = {
        let mut core = state.core.lock().await;
        let previous_revision = core.state_revision();
        let result = core.reopen_task_with_resume_plan(params);
        (result, previous_revision, core.state_revision())
    };
    queue_changed_commit_invalidation(
        state,
        CommitImpact::TaskSessionAgent,
        previous_revision,
        state_revision,
    )
    .await;
    let (result, session_ids) = result?;
    resume_task_sessions(&session_ids, state).await;
    Ok((result, session_ids))
}

/// Resumes one stopped Agent so a message can reach it. Returns whether the
/// resume was started.
pub(in crate::app) async fn resume_agent_for_delivery(session_id: &str, state: &AppState) -> bool {
    let Ok(preview) = preview_resume_agent_session(json!({ "sessionId": session_id }), state).await
    else {
        return false;
    };
    let Some(launch_ticket) = preview.get("launch_ticket").and_then(Value::as_str) else {
        return false;
    };
    resume_agent_session(
        json!({ "sessionId": session_id, "launchTicket": launch_ticket }),
        state,
    )
    .await
    .is_ok()
}

async fn resume_task_sessions(session_ids: &[String], state: &AppState) {
    for session_id in session_ids {
        let preview =
            match preview_resume_agent_session(json!({ "sessionId": session_id }), state).await {
                Ok(preview) => preview,
                Err(_) => continue,
            };
        let Some(launch_ticket) = preview
            .get("launch_ticket")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            continue;
        };
        let _ = resume_agent_session(
            json!({ "sessionId": session_id, "launchTicket": launch_ticket }),
            state,
        )
        .await;
    }
}

async fn restore_archived_session(
    params: Value,
    state: &AppState,
) -> Result<Value, termloop_core::CoreError> {
    let session_id = params
        .get("sessionId")
        .and_then(Value::as_str)
        .ok_or_else(|| termloop_core::CoreError::InvalidParams("sessionId".into()))?
        .to_owned();
    let (restored, previous_revision, restored_revision) = {
        let mut core = state.core.lock().await;
        let previous_revision = core.state_revision();
        let restored = core.handle("session.restoreArchived", params);
        (restored, previous_revision, core.state_revision())
    };
    queue_changed_commit_invalidation(
        state,
        CommitImpact::SessionAgent,
        previous_revision,
        restored_revision,
    )
    .await;
    let restored = restored?;
    let preview = preview_resume_agent_session(json!({ "sessionId": session_id }), state).await?;
    let launch_ticket = preview
        .get("launch_ticket")
        .and_then(Value::as_str)
        .ok_or_else(|| termloop_core::CoreError::InvalidParams("launchTicket".into()))?
        .to_owned();
    let _ = resume_agent_session(
        json!({ "sessionId": session_id, "launchTicket": launch_ticket }),
        state,
    )
    .await?;
    Ok(restored)
}

fn agent_plan_step_status(
    status: termloop_contract::current::AgentPlanStepStatus,
) -> termloop_core::AgentPlanStepStatus {
    match status {
        termloop_contract::current::AgentPlanStepStatus::Pending => {
            termloop_core::AgentPlanStepStatus::Pending
        }
        termloop_contract::current::AgentPlanStepStatus::InProgress => {
            termloop_core::AgentPlanStepStatus::InProgress
        }
        termloop_contract::current::AgentPlanStepStatus::Completed => {
            termloop_core::AgentPlanStepStatus::Completed
        }
    }
}

fn agent_plan_update(
    plan: termloop_contract::current::AgentPlanObservation,
) -> termloop_core::AgentPlanUpdate {
    use termloop_contract::current::AgentPlanObservation;
    match plan {
        AgentPlanObservation::Replace { explanation, steps } => {
            termloop_core::AgentPlanUpdate::Replace(termloop_core::AgentPlan {
                source: termloop_core::AgentPlanSource::LaunchScopedHook,
                explanation,
                steps: steps
                    .into_iter()
                    .map(|step| termloop_core::AgentPlanStep {
                        text: step.text,
                        status: agent_plan_step_status(step.status),
                    })
                    .collect(),
            })
        }
        AgentPlanObservation::UpsertTask {
            task_id,
            text,
            status,
        } => termloop_core::AgentPlanUpdate::UpsertTask {
            task_id,
            text,
            status: agent_plan_step_status(status),
        },
        AgentPlanObservation::SetTaskStatus { task_id, status } => {
            termloop_core::AgentPlanUpdate::SetTaskStatus {
                task_id,
                status: agent_plan_step_status(status),
            }
        }
        AgentPlanObservation::RemoveTask { task_id } => {
            termloop_core::AgentPlanUpdate::RemoveTask { task_id }
        }
    }
}

fn agent_pending_wake(
    wake: termloop_contract::current::AgentPendingWakeDto,
) -> termloop_core::AgentPendingWake {
    use termloop_contract::current::AgentPendingWakeKind as Wire;
    use termloop_core::AgentPendingWakeKind as Kind;
    termloop_core::AgentPendingWake {
        kind: match wake.kind {
            Wire::Shell => Kind::Shell,
            Wire::Subagent => Kind::Subagent,
            Wire::Monitor => Kind::Monitor,
            Wire::Workflow => Kind::Workflow,
            Wire::Task => Kind::Task,
            Wire::Scheduled => Kind::Scheduled,
        },
        label: wake.label,
    }
}

fn agent_subagent_update(
    subagent: termloop_contract::current::AgentSubagentObservation,
) -> termloop_core::AgentSubagentUpdate {
    use termloop_contract::current::AgentSubagentObservation;
    use termloop_core::AgentSubagentUpdate;
    match subagent {
        AgentSubagentObservation::Launching {
            agent_type,
            description,
        } => AgentSubagentUpdate::Launching {
            agent_type,
            description,
        },
        AgentSubagentObservation::Started { key, agent_type } => {
            AgentSubagentUpdate::Started { key, agent_type }
        }
        AgentSubagentObservation::Active {
            key,
            agent_type,
            activity,
        } => AgentSubagentUpdate::Active {
            key,
            agent_type,
            activity,
        },
        AgentSubagentObservation::Described { key, description } => {
            AgentSubagentUpdate::Described { key, description }
        }
        AgentSubagentObservation::Stopped { key } => AgentSubagentUpdate::Stopped { key },
        AgentSubagentObservation::Inventory { children } => AgentSubagentUpdate::Inventory(
            children
                .into_iter()
                .map(|child| termloop_core::AgentSubagentListing {
                    key: child.key,
                    agent_type: child.agent_type,
                    description: child.description,
                })
                .collect(),
        ),
    }
}

pub(in crate::app) struct DispatchOutcome {
    pub(in crate::app) response: String,
    pub(in crate::app) subscription: Option<Vec<ProjectionTopic>>,
    pub(in crate::app) project_demands: Option<Vec<String>>,
    pub(in crate::app) post_response: Option<PostResponseAction>,
}

pub(in crate::app) enum PostResponseAction {
    DeliverGeneratedInitialInput { session_id: String },
}

pub(in crate::app) async fn dispatch(
    request: ControlRequest,
    state: &AppState,
    origin: ConnectionOrigin,
    remote_credential: Option<&super::RemoteControlCredential>,
) -> DispatchOutcome {
    let operation = Arc::<str>::from(request.method.as_str());
    let scope = request_scope(&request, state, remote_credential);
    let account_owner = remote_credential
        .map(|remote| format!("device:{}", remote.device_id))
        .unwrap_or_else(|| request.token.clone());
    let role = scope_name(scope);
    let started = Instant::now();
    let outcome = in_operation(
        "control",
        role,
        operation.clone(),
        // Every handler's state lives in this one future. Boxed, each caller
        // that polls or moves it copies a pointer instead of the whole future;
        // unoptimized builds otherwise overflow a worker's default stack.
        Box::pin(dispatch_inner(
            request,
            state,
            scope,
            origin,
            &account_owner,
            remote_credential.map(|remote| remote.device_id.as_str()),
        )),
    )
    .await;
    record_operation_duration("control", role, &operation, started.elapsed());
    outcome
}

pub(super) fn request_scope(
    request: &ControlRequest,
    state: &AppState,
    remote_credential: Option<&super::RemoteControlCredential>,
) -> Option<ClientScope> {
    if let Some(remote) = remote_credential {
        return constant_time_equal(request.token.as_bytes(), remote.token.as_bytes())
            .then_some(remote.scope);
    }
    if constant_time_equal(request.token.as_bytes(), state.control_token.as_bytes()) {
        Some(ClientScope::Full)
    } else if constant_time_equal(request.token.as_bytes(), state.read_only_token.as_bytes()) {
        Some(ClientScope::ReadOnly)
    } else if state.companion_credentials.matches(&request.token) {
        Some(ClientScope::Companion)
    } else if request.method == "agent.observe" {
        Some(ClientScope::Hook)
    } else {
        None
    }
}

/// Who is deciding, as core records it: the server's own connection, or the
/// paired device by its id and its name at this moment. Core never sees the
/// connection itself.
fn playbook_hand_decision(
    state: &AppState,
    remote_device_id: Option<&str>,
    reason: Option<String>,
) -> termloop_core::PlaybookHandDecision {
    termloop_core::PlaybookHandDecision {
        actor: connection_actor(state, remote_device_id),
        reason,
    }
}

fn connection_actor(
    state: &AppState,
    remote_device_id: Option<&str>,
) -> termloop_core::PlaybookDecisionActor {
    match remote_device_id {
        None => termloop_core::PlaybookDecisionActor::Local,
        Some(device_id) => termloop_core::PlaybookDecisionActor::Device {
            device_id: device_id.to_owned(),
            device_name: state
                .access_plane
                .device_name(device_id)
                .unwrap_or_else(|| device_id.to_owned()),
        },
    }
}

fn scope_name(scope: Option<ClientScope>) -> &'static str {
    match scope {
        Some(ClientScope::Full) => "full",
        Some(ClientScope::ReadOnly) => "readOnly",
        Some(ClientScope::Companion) => "companion",
        Some(ClientScope::Hook) => "hook",
        None => "unauthenticated",
    }
}

/// A runtime-only Agent presentation command: an attention acknowledgement or
/// a pending-wake mute. It never moves the durable revision, so publish the
/// Agent status topic directly whenever the result's `changed_key` says the
/// projection changed; every attached client then re-reads it.
async fn agent_presentation_command(
    method: &str,
    changed_key: &str,
    params: Value,
    state: &AppState,
) -> Result<Value, termloop_core::CoreError> {
    let (result, state_revision) = {
        let mut core = state.core.lock().await;
        let result = core.handle(method, params)?;
        (result, core.state_revision())
    };
    if result[changed_key] == true {
        queue_durable_commit_invalidation(state, CommitImpact::AgentStatus, state_revision).await;
    }
    Ok(result)
}

async fn dispatch_inner(
    request: ControlRequest,
    state: &AppState,
    scope: Option<ClientScope>,
    origin: ConnectionOrigin,
    account_owner: &str,
    remote_device_id: Option<&str>,
) -> DispatchOutcome {
    let requested_method = request.method.clone();
    let request_token = request.token.clone();
    let requested_project_demands = (request.method == "control.subscribe").then(|| {
        request
            .params
            .get("projectIds")
            .and_then(serde_json::Value::as_array)
            .map(|projects| {
                projects
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    });
    let mut post_response = None;
    if scope == Some(ClientScope::Companion) {
        super::super::companion_supervisor::observe_request(state).await;
    }
    let response = if request.id.is_empty() || request.id.len() > 128 {
        response_error(request.id, ErrorCode::InvalidMessage, "invalid request id")
    } else if request.token.len() < 32 || request.token.len() > 256 || scope.is_none() {
        response_error(request.id, ErrorCode::Unauthenticated, "invalid credential")
    } else if !request.params.is_object() {
        response_error(
            request.id,
            ErrorCode::InvalidMessage,
            "params must be an object",
        )
    } else if !protocol::METHODS.contains(&request.method.as_str()) {
        response_error(request.id, ErrorCode::MethodNotFound, "method not found")
    } else if !super::super::product::answers(state.product, &request.method) {
        // The one place a Desktop daemon refuses what only Teams does. Its
        // answer is that of a daemon which never knew the method.
        response_error(
            request.id,
            ErrorCode::MethodNotFound,
            &termloop_core::CoreError::NeedsTeams.to_string(),
        )
    } else if !protocol::validate_method_params(&request.method, &request.params) {
        response_error(
            request.id,
            ErrorCode::InvalidMessage,
            "params do not match the method schema",
        )
    } else if !scope.is_some_and(|scope| scope_allows_method(scope, &request.method)) {
        response_error(
            request.id,
            ErrorCode::CapabilityDenied,
            "credential does not allow this method",
        )
    } else if !origin_allows_method(origin, &request.method) {
        response_error(
            request.id,
            ErrorCode::CapabilityDenied,
            "connection origin does not allow this method",
        )
    } else {
        let cleanup_expected_proof = request
            .params
            .get("expectedManagedWorktreeOperationId")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let cleanup_expected_generation = request
            .params
            .get("expectedWorktreeGeneration")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or_default();
        let requested_task_id = request
            .params
            .get("taskId")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        let requested_project_id = request
            .params
            .get("projectId")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        let task_launch_deadline = Instant::now() + Duration::from_secs(5);
        let agent_fork_deadline = Instant::now() + Duration::from_secs(10);
        let result = match request.method.as_str() {
            "system.version" => Ok(
                json!({ "product": "TermLoop", "version": env!("CARGO_PKG_VERSION"), "protocolVersion": CONTRACT_IDENTITY, "serverMode": state.product.as_str() }),
            ),
            "system.capabilities" => Ok(
                json!({ "methods": super::super::product::answered_methods(state.product), "events": protocol::EVENTS, "terminalDataPlane": "binary-websocket" }),
            ),
            "system.ping" => Ok(json!({ "pong": true })),
            "system.connectionIdentity" => super::connection_identity::connection_identity(
                origin,
                scope.expect("an authenticated request has a scope"),
                remote_device_id,
                |device_id| state.access_plane.device_name(device_id),
            )
            .and_then(|identity| serde_json::to_value(identity).map_err(|error| error.to_string()))
            .map_err(termloop_core::CoreError::Terminal),
            "system.defaultProjectsRoot" => {
                match tokio::task::spawn_blocking(termloop_platform::default_projects_root).await {
                    Ok(result) => result
                        .map(|path| json!({ "path": path }))
                        .map_err(|error| termloop_core::CoreError::Terminal(error.to_string())),
                    Err(error) => Err(termloop_core::CoreError::Terminal(error.to_string())),
                }
            }
            "system.browseDirectory" => {
                let params =
                    serde_json::from_value::<protocol::DirectoryBrowseParams>(request.params)
                        .expect("validated directory browse params");
                match tokio::task::spawn_blocking(move || {
                    termloop_platform::browse_directory(std::path::Path::new(&params.path))
                })
                .await
                {
                    Ok(result) => result
                        .map(|directory| json!({
                            "path": directory.path,
                            "parentPath": directory.parent_path,
                            "entries": directory.entries.into_iter().map(|entry| json!({
                                "name": entry.name,
                                "path": entry.path,
                                "kind": match entry.kind {
                                    termloop_platform::BrowsedDirectoryKind::Directory => "directory",
                                    termloop_platform::BrowsedDirectoryKind::SymlinkDirectory => "symlinkDirectory",
                                },
                            })).collect::<Vec<_>>(),
                        }))
                        .map_err(|error| termloop_core::CoreError::Terminal(error.to_string())),
                    Err(error) => Err(termloop_core::CoreError::Terminal(error.to_string())),
                }
            }
            "attachment.beginUpload" => {
                let params =
                    serde_json::from_value::<protocol::AttachmentBeginUploadParams>(request.params)
                        .expect("validated attachment upload params");
                state
                    .attachments
                    .begin_upload(params)
                    .and_then(|result| {
                        serde_json::to_value(result).map_err(|error| error.to_string())
                    })
                    .map_err(termloop_core::CoreError::Terminal)
            }
            "system.keepAwake.get" => {
                let status = super::super::keep_awake::reconcile(state).await;
                serde_json::to_value(status)
                    .map_err(|error| termloop_core::CoreError::Terminal(error.to_string()))
            }
            "system.keepAwake.set" => {
                let params = serde_json::from_value::<protocol::KeepAwakeSetParams>(request.params)
                    .expect("validated keep-awake params");
                let expires_at_epoch_ms = (params.mode != protocol::KeepAwakeMode::Off)
                    .then_some(params.duration_seconds)
                    .flatten()
                    .map(|duration| {
                        super::super::current_epoch_ms()
                            .saturating_add(duration.saturating_mul(1_000))
                    });
                let preference = termloop_core::KeepAwakePreference {
                    mode: super::super::keep_awake::core_mode(&params.mode),
                    keep_display_awake: params.keep_display_awake,
                    expires_at_epoch_ms,
                };
                let written = {
                    let mut core = state.core.lock().await;
                    core.set_keep_awake_preference(preference)
                        .map(|()| core.state_revision())
                };
                match written {
                    Err(error) => Err(error),
                    Ok(state_revision) => {
                        // Applies the new preference before replying, so the
                        // returned status describes the hold the caller
                        // actually gets rather than the one just requested.
                        let status = super::super::keep_awake::reconcile(state).await;
                        super::super::keep_awake::publish_invalidation(state, state_revision).await;
                        serde_json::to_value(status)
                            .map_err(|error| termloop_core::CoreError::Terminal(error.to_string()))
                    }
                }
            }
            "serverHealth.get" => super::super::server_health::get(request.params, state).await,
            "containerEngine.capacity" | "containerEngine.get" => {
                super::super::container_engine::read(&request.method, request.params, state).await
            }
            "containerEngine.resize" | "containerEngine.resizeCancel" => {
                let actor = connection_actor(state, remote_device_id);
                super::super::engine_resize::change(&request.method, request.params, actor, state)
                    .await
            }
            "containerEngine.setLimits" => {
                super::super::container_engine::set_limits(request.params, state).await
            }
            "containerAssistant.get"
            | "containerAssistant.send"
            | "containerAssistant.cancel"
            | "containerAssistant.apply"
            | "containerAssistant.discard"
            | "containerAssistant.clear" => {
                let actor = connection_actor(state, remote_device_id);
                super::super::container_engine::assistant(
                    &request.method,
                    request.params,
                    actor,
                    state,
                )
                .await
            }
            "outsideTool.list" => super::super::outside_action::list(request.params, state).await,
            "skill.catalogGet" => get_skill_catalog(request.params, state).await,
            "skill.deploymentSet" => set_skill_deployment(request.params, state).await,
            "skill.definitionGet" => get_skill_definition(request.params, state).await,
            "skill.definitionSave" => save_skill_definition(request.params, state).await,
            "skill.definitionCreate" => create_skill_definition(request.params, state).await,
            "skill.packageGet" => get_skill_package(request.params, state).await,
            "skill.packageCreate" => create_skill_package(request.params, state).await,
            "contextBank.catalogGet" => get_context_bank_catalog(request.params, state).await,
            "contextBank.fileGet" => get_context_bank_file(request.params, state).await,
            "contextBank.fileSave" => save_context_bank_file(request.params, state).await,
            "contextBank.siblingConflictResolve" => {
                resolve_context_bank_sibling_conflict(request.params, state).await
            }
            "system.shutdown" => {
                // Reply success first: the notifier is scheduled behind a
                // short grace delay so the response reaches the requesting
                // client before axum begins its graceful shutdown. The Full
                // scope requirement is enforced by scope_allows_method above.
                super::super::schedule_control_shutdown(state.shutdown_requests.clone());
                Ok(json!({ "accepted": true }))
            }
            "access.status" => serde_json::to_value(state.access_plane.status())
                .map_err(|error| termloop_core::CoreError::Terminal(error.to_string())),
            "access.enable" => {
                let params = serde_json::from_value::<protocol::AccessEnableParams>(request.params)
                    .expect("validated access enable params");
                state
                    .access_plane
                    .enable(state.clone(), params.port)
                    .await
                    .and_then(|status| {
                        serde_json::to_value(status).map_err(|error| error.to_string())
                    })
                    .map_err(termloop_core::CoreError::Terminal)
            }
            "access.disable" => state
                .access_plane
                .disable()
                .await
                .and_then(|status| serde_json::to_value(status).map_err(|error| error.to_string()))
                .map_err(termloop_core::CoreError::Terminal),
            "access.pairCreate" => {
                let params =
                    serde_json::from_value::<protocol::AccessPairCreateParams>(request.params)
                        .expect("validated access pairing params");
                // The device name becomes a stored device record and the
                // name on its decisions; it must be plain text.
                match termloop_core::display_name("name", &params.name) {
                    Err(error) => Err(error),
                    Ok(name) => state
                        .access_plane
                        .create_pairing(name, params.scope)
                        .await
                        .and_then(|invitation| {
                            serde_json::to_value(invitation).map_err(|error| error.to_string())
                        })
                        .map_err(termloop_core::CoreError::Terminal),
                }
            }
            "access.browserSet" => {
                // Absent keeps a value and null clears the web root, a
                // difference the typed params cannot carry.
                let web_root = request.params.get("webRoot").map(|value| {
                    value.as_str().map(str::to_owned)
                });
                let params =
                    serde_json::from_value::<protocol::AccessBrowserSetParams>(request.params)
                        .expect("validated access browser params");
                state
                    .access_plane
                    .set_browser_access(web_root, params.allowed_origins)
                    .await
                    .and_then(|status| {
                        serde_json::to_value(status).map_err(|error| error.to_string())
                    })
                    .map_err(termloop_core::CoreError::Terminal)
            }
            "access.deviceList" => serde_json::to_value(state.access_plane.devices())
                .map_err(|error| termloop_core::CoreError::Terminal(error.to_string())),
            "access.deviceRevoke" => {
                let params =
                    serde_json::from_value::<protocol::AccessDeviceRevokeParams>(request.params)
                        .expect("validated access revoke params");
                state
                    .access_plane
                    .revoke(&params.device_id)
                    .map(|revoked| json!({ "revoked": revoked }))
                    .map_err(termloop_core::CoreError::Terminal)
            }
            "companion.wakeNext" => {
                let params =
                    serde_json::from_value::<protocol::CompanionWakeNextParams>(request.params)
                        .expect("validated Companion wake params");
                serde_json::to_value(state.companion_wakes.next(params.wait_milliseconds).await)
                    .map_err(|error| termloop_core::CoreError::Terminal(error.to_string()))
            }
            "companion.stewardWake" => {
                let params =
                    serde_json::from_value::<protocol::CompanionStewardWakeParams>(request.params)
                        .expect("validated Companion Steward wake params");
                let wake = state
                    .companion_wakes
                    .in_flight_wake(&params.project_id, params.generation)
                    .ok_or(termloop_core::CoreError::RevisionConflict);
                let admission = {
                    let core = state.core.lock().await;
                    core.current_enabled_steward_wake(&params.project_id)
                        .filter(|wake| wake.generation == params.generation)
                        .map(|wake| wake.agent_id)
                        .ok_or(termloop_core::CoreError::RevisionConflict)
                };
                match (admission, wake) {
                    (Err(error), _) | (_, Err(error)) => Err(error),
                    (Ok(agent_id), Ok(wake)) => {
                        let proven = state
                            .agent_capabilities
                            .lock()
                            .unwrap()
                            .clone()
                            .iter()
                            .find(|capability| capability.agent_id == agent_id)
                            .is_some_and(|capability| capability.available);
                        if !proven {
                            Err(termloop_core::CoreError::AgentCapabilityUnproven)
                        } else {
                            let result = super::handlers::schedule_current_steward(
                                params.project_id.clone(),
                                params.generation,
                                wake.wake_id,
                                wake.reason,
                                state.clone(),
                            )
                            .await;
                            if let Err(error) = &result
                                && state
                                    .companion_wakes
                                    .first_refusal(&params.project_id, wake.wake_id)
                            {
                                tracing::warn!(
                                    %error,
                                    project_id = %params.project_id,
                                    generation = params.generation,
                                    "Steward wake refused; it stays in flight and is retried without blocking other Projects"
                                );
                            }
                            result.map(|admission| match admission {
                                StewardWakeAdmission::Admitted => {
                                    json!({"admitted":true,"coalesced":false})
                                }
                                StewardWakeAdmission::Coalesced => {
                                    json!({"admitted":false,"coalesced":true})
                                }
                            })
                        }
                    }
                }
            }
            "control.subscribe" => {
                let params = serde_json::from_value::<ControlSubscribeParams>(request.params)
                    .expect("validated subscribe params");
                Ok(serde_json::to_value(ControlSubscribeResult {
                    topics: params.topics,
                    state_revision: state.core_projection.state_revision(),
                    observation_sequence: state.core_projection.observation_sequence(),
                    runtime_epoch: state.runtime_epoch,
                })
                .expect("subscribe result is serializable"))
            }
            "control.cancel" => Ok(json!({ "cancelled": false })),
            "agent.observe" => {
                let params = serde_json::from_value::<AgentObserveParams>(request.params)
                    .expect("validated observation params");
                let session_id = params.session_id.clone();
                let input = termloop_core::ProviderHookObservationInput {
                    event_name: params.event_name,
                    notification_type: params.notification_type,
                    native_session_id: params.native_session_id,
                    provider_model_id: params.provider_model_id,
                    permission_mode: params.permission_mode,
                    reasoning_level: params.effort_level,
                    transcript_path: params.transcript_path,
                    prompt_id: params.prompt_id,
                    plan: params.plan.map(agent_plan_update),
                    subagent: params.subagent.map(agent_subagent_update),
                    pending_wakes: params.pending_wakes.map(|pending| {
                        termloop_core::AgentPendingWakes {
                            background_tasks: pending.background_tasks,
                            scheduled_wakes: pending.scheduled_wakes,
                            waiting_on: pending
                                .waiting_on
                                .unwrap_or_default()
                                .into_iter()
                                .map(agent_pending_wake)
                                .collect(),
                        }
                    }),
                };
                let mut core = state.core.lock().await;
                match core.next_observation_sequence() {
                    Err(error) => Err(error),
                    Ok(observation_sequence) => {
                        let outcome = core.record_provider_hook_observation(
                            &request_token,
                            &session_id,
                            input,
                            observation_sequence,
                            current_epoch_ms(),
                        );
                        match outcome {
                            Err(error) => Err(error),
                            Ok(outcome) => {
                                super::super::reconcile_steward_wake_runtime_events(
                                    &mut core,
                                    &state.companion_wakes,
                                );
                                if outcome.session_started
                                    && !outcome.provider_session_replaced
                                    && core.pending_generated_input_after_hook_response(&session_id)
                                {
                                    post_response =
                                        Some(PostResponseAction::DeliverGeneratedInitialInput {
                                            session_id: session_id.clone(),
                                        });
                                }
                                let replacement_runtime = if outcome.provider_session_replaced {
                                    core.terminate_session(json!({ "sessionId": session_id }))
                                        .ok()
                                        .and_then(|(_, runtime)| runtime)
                                } else {
                                    None
                                };
                                let state_revision = core.state_revision();
                                drop(core);
                                if let Some(runtime) = replacement_runtime {
                                    tokio::task::spawn_blocking(move || drop(runtime));
                                }
                                state
                                    .observation_sequence
                                    .fetch_max(observation_sequence, Ordering::Relaxed);
                                if outcome.provider_session_replaced {
                                    let _ =
                                        state.invalidation_requests.try_send(InvalidationRequest {
                                            topics: vec![
                                                ProjectionTopic::AgentStatus,
                                                ProjectionTopic::Session,
                                            ],
                                            state_revision,
                                            observation_sequence,
                                        });
                                    Err(termloop_core::CoreError::ResumeRefReplacement)
                                } else {
                                    let status_changed = outcome.status_changed;
                                    let session_changed = outcome.session_changed;
                                    if status_changed || session_changed {
                                        let mut topics = Vec::new();
                                        if status_changed {
                                            topics.push(ProjectionTopic::AgentStatus);
                                            // A Worker's turn ending is what
                                            // makes it wakeable again, and the
                                            // Routine loop is asleep until
                                            // told that something moved.
                                            state.tracker_runtime_wake.notify_one();
                                        }
                                        if session_changed {
                                            topics.push(ProjectionTopic::Session);
                                        }
                                        topics.push(ProjectionTopic::Workflow);
                                        let _ = state.invalidation_requests.try_send(
                                            InvalidationRequest {
                                                topics,
                                                state_revision,
                                                observation_sequence,
                                            },
                                        );
                                    }
                                    Ok(json!({ "accepted": true }))
                                }
                            }
                        }
                    }
                }
            }
            "agent.accountDelete" => {
                super::super::agent_connections::delete_account(request.params, state).await
            }
            "agent.accountUsageList" => {
                super::super::agent_connections::usage_list(request.params, state).await
            }
            "agent.authStatusList"
            | "agent.install"
            | "agent.authStart"
            | "agent.authLogout"
            | "agent.authGet"
            | "agent.authCancel"
            | "agent.authSubmitCode" => {
                super::super::agent_connections::handle(
                    &request.method,
                    request.params,
                    account_owner,
                    state,
                )
                .await
            }
            "agent.capabilityList" => Ok(serde_json::Value::Array(
                state
                    .agent_capabilities
                    .lock()
                    .unwrap()
                    .clone()
                    .iter()
                    .map(|capability| {
                        json!({
                            "agent_id": capability.agent_id,
                            "label": capability.label,
                            "available": capability.available,
                            "version": capability.version,
                            "integration_level": capability.integration_level,
                            "degraded_reason": capability.degraded_reason,
                            "models": capability.models,
                            "permissions": capability.permissions,
                            "reasoning": capability.reasoning,
                            "model_reasoning": capability.model_reasoning.iter().map(|(model, reasoning)| json!({"model": model, "reasoning": reasoning})).collect::<Vec<_>>(),
                            "observation_supported": capability.observation_supported,
                            "quick_action_supported": capability.quick_action_supported,
                            "tracked_helpers_supported": capability.tracked_helpers_supported,
                            "resume_supported": capability.resume_supported,
                            "native_fork_supported": capability.native_fork_supported,
                        })
                    })
                    .collect(),
            )),
            "agent.profileList" => {
                let core = state.core.lock().await;
                Ok(core.agent_profile_list())
            }
            "steward.configurationGet" => {
                let mut core = state.core.lock().await;
                let project_id = request
                    .params
                    .get("projectId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                core.handle("steward.configurationGet", request.params)
                    .map(|mut result| {
                        let executor_session_id = result["configuration"]["executorSessionId"]
                            .as_str()
                            .map(str::to_owned);
                        result["supervisorAvailability"] =
                            json!(state.companion_status.availability().wire_name());
                        result["presence"] = json!({
                            "lastActivityAtEpochMs": executor_session_id.as_deref().and_then(|session_id| {
                                state.steward_presence.last_activity(session_id, state.runtime_epoch)
                            }),
                            "activeCommandLabel": state.steward_presence.active_command(&project_id),
                            "pendingProposal": core.companion_has_pending_proposal(&project_id),
                        });
                        result
                    })
            }
            "steward.configurationSet" => set_steward_configuration(request.params, state).await,
            "steward.configurationDelete" => {
                delete_steward_configuration(request.params, state).await
            }
            "routine.runNow" => {
                let params =
                    serde_json::from_value::<protocol::RoutineRunNowParams>(request.params)
                        .expect("validated Routine run-now params");
                let mut core = state.core.lock().await;
                let now_epoch_ms = current_epoch_ms();
                let result = match params.task_id.as_deref() {
                    Some(task_id) => {
                        core.run_task_routine_now(&params.routine_id, task_id, now_epoch_ms)
                    }
                    None => core.run_routine_now(&params.routine_id, now_epoch_ms),
                };
                match result {
                    Ok(_) => {
                        state.tracker_runtime_wake.notify_one();
                        Ok(json!({ "accepted": true }))
                    }
                    Err(error) => Err(error),
                }
            }
            "taskSource.list" => super::task_source::list(request.params, state).await,
            "taskSource.boardList" => super::task_source::board_list(request.params, state).await,
            "taskSource.boardListStored" => {
                super::task_source::board_list_stored(request.params, state).await
            }
            "taskSource.statusList" => super::task_source::status_list(request.params, state).await,
            "taskSource.statusListStored" => {
                super::task_source::status_list_stored(request.params, state).await
            }
            "taskSource.create" => super::task_source::create(request.params, state).await,
            "taskSource.update" => super::task_source::update(request.params, state).await,
            "taskSource.pullRequestCreate" => {
                super::task_source_pull_request::create(request.params, state).await
            }
            "taskSource.pullRequestUpdate" => {
                super::task_source_pull_request::update(request.params, state).await
            }
            "taskSource.credentialsSet" => {
                super::task_source::credentials_set(request.params, state).await
            }
            "taskSource.delete" => super::task_source::delete(request.params, state).await,
            "taskSource.refresh" => super::task_source::refresh(request.params, state).await,
            "taskSource.candidateList" => {
                super::task_source::candidate_list(request.params, state).await
            }
            "taskSource.candidateImport" => {
                super::task_source::candidate_import(request.params, state).await
            }
            "taskSource.candidateIgnore" => {
                super::task_source::candidate_ignore(request.params, state, true).await
            }
            "taskSource.candidateUnignore" => {
                super::task_source::candidate_ignore(request.params, state, false).await
            }
            "routine.configurationCreate" => {
                let params = serde_json::from_value::<protocol::RoutineConfigurationCreateParams>(
                    request.params,
                )
                .expect("validated Routine create params");
                let mut core = state.core.lock().await;
                let result = core.create_tracker_configuration(
                    termloop_platform::generate_opaque_id(),
                    &params.project_id,
                    routine_trigger_mode(params.trigger_mode),
                    params.name,
                    params.schedule_interval_seconds,
                    routine_action_handling(params.while_waiting.mode),
                    params.instructions,
                    Some(params.while_waiting.instructions),
                    params.expected_revision,
                    current_epoch_ms(),
                );
                publish_tracker_mutation(result, state, &core)
            }
            "routine.configurationUpdate" => {
                let params = serde_json::from_value::<protocol::RoutineConfigurationUpdateParams>(
                    request.params,
                )
                .expect("validated Routine update params");
                let mut core = state.core.lock().await;
                let result = core.update_tracker_configuration(
                    &params.routine_id,
                    routine_trigger_mode(params.trigger_mode),
                    params.name,
                    params.instructions,
                    params.while_waiting.instructions,
                    params.enabled,
                    params.schedule_interval_seconds,
                    routine_action_handling(params.while_waiting.mode),
                    params.expected_revision,
                    current_epoch_ms(),
                );
                publish_tracker_mutation(result, state, &core)
            }
            "routine.contextUpdate" => {
                let params =
                    serde_json::from_value::<protocol::RoutineContextUpdateParams>(request.params)
                        .expect("validated Routine context update params");
                let mut core = state.core.lock().await;
                let result = core.update_routine_context(
                    &params.routine_id,
                    params.context_markdown,
                    params.expected_context_revision,
                    params.expected_revision,
                    current_epoch_ms(),
                );
                publish_tracker_mutation(result, state, &core)
            }
            "playbook.taskPositionSet" => {
                let params = serde_json::from_value::<protocol::PlaybookTaskPositionSetParams>(
                    request.params,
                )
                .expect("validated Playbook Task position params");
                let decision = playbook_hand_decision(state, remote_device_id, params.reason);
                let mut core = state.core.lock().await;
                let result = core.set_task_playbook_position_by(
                    &params.project_id,
                    &params.task_id,
                    params.passed_milestone_count,
                    params.expected_playbook_revision,
                    params.expected_revision,
                    decision,
                    current_epoch_ms(),
                );
                let state_revision = core.state_revision();
                drop(core);
                if result.is_ok() {
                    let _ = state.invalidation_requests.try_send(InvalidationRequest {
                        topics: vec![ProjectionTopic::Playbook],
                        state_revision,
                        observation_sequence: state.observation_sequence.load(Ordering::Relaxed),
                    });
                    state.tracker_runtime_wake.notify_one();
                }
                result
            }
            "playbook.update" => {
                // Core reads the validated request as sent: an absent
                // `activeHours` keeps the window while `null` clears it, a
                // difference the typed value would lose.
                let raw_params = request.params;
                let params =
                    serde_json::from_value::<protocol::PlaybookUpdateParams>(raw_params.clone())
                        .expect("validated Playbook update params");
                let project_id = params.project_id.clone();
                let routine_capacity = params.milestones.len()
                    + params
                        .saved_pipelines
                        .iter()
                        .map(|pipeline| pipeline.milestones.len())
                        .sum::<usize>();
                let new_routine_ids = (0..routine_capacity)
                    .map(|_| termloop_platform::generate_opaque_id())
                    .collect::<Vec<_>>();
                let mut core = state.core.lock().await;
                let previous_revision = core.state_revision();
                let steward_was_enabled = core.current_enabled_steward_wake(&project_id).is_some();
                let result = core.update_playbook(
                    raw_params,
                    new_routine_ids,
                    current_epoch_ms(),
                );
                let state_revision = core.state_revision();
                let steward_enabled = !steward_was_enabled
                    && result.is_ok()
                    && core.current_enabled_steward_wake(&project_id).is_some();
                drop(core);
                if result.is_ok() && state_revision != previous_revision {
                    let mut topics = vec![ProjectionTopic::Playbook, ProjectionTopic::Routine];
                    if steward_enabled {
                        topics.push(ProjectionTopic::Steward);
                    }
                    let _ = state.invalidation_requests.try_send(InvalidationRequest {
                        topics,
                        state_revision,
                        observation_sequence: state.observation_sequence.load(Ordering::Relaxed),
                    });
                    state.tracker_runtime_wake.notify_one();
                    if steward_enabled {
                        super::super::companion_supervisor::enqueue_current_steward_wake(
                            state,
                            &project_id,
                            protocol::CompanionWakeReason::ConfigurationChanged,
                        )
                        .await;
                    }
                }
                result
            }
            "routine.configurationDelete" => {
                let params = serde_json::from_value::<protocol::RoutineConfigurationDeleteParams>(
                    request.params,
                )
                .expect("validated Routine delete params");
                let mut core = state.core.lock().await;
                let result =
                    core.delete_tracker_configuration(&params.routine_id, params.expected_revision);
                publish_tracker_mutation(result, state, &core)
            }
            "companion.transcriptAppend" => {
                let params = serde_json::from_value::<protocol::CompanionTranscriptAppendParams>(
                    request.params,
                )
                .expect("validated Companion transcript append params");
                let author = companion_transcript_author(scope.expect("authenticated scope"));
                let input_mode = match params
                    .input_mode
                    .unwrap_or(protocol::CompanionMessageInputMode::Text)
                {
                    protocol::CompanionMessageInputMode::Text => "text",
                    protocol::CompanionMessageInputMode::Voice => "voice",
                };
                let mut core = state.core.lock().await;
                let result = core.append_companion_message_input(
                    &params.project_id,
                    termloop_core::companion_integrations::transcript::CompanionMessageAppendInput {
                        author: author.into(),
                        kind: "reply".into(),
                        input_mode: input_mode.into(),
                        refs: termloop_core::companion_integrations::transcript::CompanionMessageRefsInput::default(),
                        action: None,
                        content: params.content,
                    },
                    current_epoch_ms(),
                );
                let state_revision = core.state_revision();
                drop(core);
                if result.is_ok() {
                    let _ = state.invalidation_requests.try_send(InvalidationRequest {
                        topics: vec![ProjectionTopic::Companion],
                        state_revision,
                        observation_sequence: state.observation_sequence.load(Ordering::Relaxed),
                    });
                    if scope == Some(ClientScope::Full) {
                        super::super::companion_supervisor::enqueue_current_steward_wake(
                            state,
                            &params.project_id,
                            protocol::CompanionWakeReason::UserMessage,
                        )
                        .await;
                    }
                }
                result
            }
            "voice.settingsGet" => super::super::voice::settings_get(request.params, state).await,
            "voice.credentialsSet" => {
                super::super::voice::credentials_set(request.params, state).await
            }
            "companion.proposalRespond" => {
                let params = serde_json::from_value::<protocol::CompanionProposalRespondParams>(
                    request.params,
                )
                .expect("validated Companion proposal response params");
                let decision = match params.decision {
                    protocol::CompanionProposalDecision::Approve => "approve",
                    protocol::CompanionProposalDecision::ApproveAlways => "approveAlways",
                    protocol::CompanionProposalDecision::Decline => "decline",
                };
                let mut core = state.core.lock().await;
                let result = core.respond_to_companion_proposal(
                    &params.project_id,
                    &params.proposal_message_id,
                    decision,
                    current_epoch_ms(),
                );
                let state_revision = core.state_revision();
                drop(core);
                if result.is_ok() {
                    let _ = state.invalidation_requests.try_send(InvalidationRequest {
                        topics: vec![ProjectionTopic::Companion],
                        state_revision,
                        observation_sequence: state.observation_sequence.load(Ordering::Relaxed),
                    });
                    super::super::companion_supervisor::enqueue_current_steward_wake(
                        state,
                        &params.project_id,
                        protocol::CompanionWakeReason::UserMessage,
                    )
                    .await;
                }
                result
            }
            "companion.suggestionAccept" => {
                let params = serde_json::from_value::<protocol::CompanionSuggestionAcceptParams>(
                    request.params,
                )
                .expect("validated Companion suggestion accept params");
                let mut core = state.core.lock().await;
                let result = core.accept_companion_suggestion(
                    &params.project_id,
                    &params.suggestion_message_id,
                    current_epoch_ms(),
                );
                let state_revision = core.state_revision();
                drop(core);
                if result.is_ok() {
                    let _ = state.invalidation_requests.try_send(InvalidationRequest {
                        topics: vec![ProjectionTopic::Companion],
                        state_revision,
                        observation_sequence: state.observation_sequence.load(Ordering::Relaxed),
                    });
                    super::super::companion_supervisor::enqueue_current_steward_wake(
                        state,
                        &params.project_id,
                        protocol::CompanionWakeReason::UserMessage,
                    )
                    .await;
                }
                result
            }
            "session.previewAgent" => preview_agent_session(request.params, state).await,
            "session.launchAgent" => launch_agent_session(request.params, state).await,
            "session.forkAgent" => {
                fork_agent_session(request.params, agent_fork_deadline, state).await
            }
            "session.repairProviderHistory" => repair_provider_history(request.params, state).await,
            "session.historyList" => list_session_history(request.params, state).await,
            "session.conversationRead" => read_session_conversation(request.params, state).await,
            "session.historyPreview" => session_history_preview(request.params, state).await,
            "session.previewHistoryResumeAgent" => {
                preview_session_history_resume(request.params, state).await
            }
            "session.resumeHistoryAgent" => launch_agent_session(request.params, state).await,
            "session.requestAskTo" => {
                let params =
                    serde_json::from_value::<protocol::SessionAgentAskToParams>(request.params)
                        .expect("validated Agent Ask-To request params");
                state
                    .core
                    .lock()
                    .await
                    .request_agent_ask_to(&params.session_id, &params.target_agent_id)
            }
            "session.requestHandoverTo" => {
                let params = serde_json::from_value::<protocol::SessionAgentHandoverToParams>(
                    request.params,
                )
                .expect("validated Agent handover request params");
                state
                    .core
                    .lock()
                    .await
                    .request_agent_handover_to(&params.session_id, &params.target_session_id)
            }
            "session.pasteImage" => paste_agent_image(request.params, state).await,
            "session.archive" => archive_session(request.params, state).await,
            "project.delete" => delete_project(request.params, state).await,
            "project.cloneGitHubRepository" => {
                super::handlers::clone_github_project(request.params, state).await
            }
            "quickAction.preview" => preview_quick_action(request.params, state).await,
            "quickAction.launch" => launch_quick_action(request.params, state).await,
            "agent.creatorPreview" => {
                super::handlers::preview_agent_creator(request.params, state).await
            }
            "workflow.creatorPreview" => {
                super::handlers::preview_workflow_creator(request.params, state).await
            }
            "workflow.creatorLaunch" => {
                super::handlers::launch_workflow_creator(request.params, state).await
            }
            "workflow.creatorDraftGet" => state
                .core
                .lock()
                .await
                .get_workflow_creator_draft(request.params),
            "agent.creatorLaunch" => {
                super::handlers::launch_agent_creator(request.params, state).await
            }
            "runConfiguration.improvePreview" => {
                preview_run_configuration_improver(request.params, state).await
            }
            "runConfiguration.improveLaunch" => {
                launch_run_configuration_improver(request.params, state).await
            }
            "assistantPrompt.improvePreview" => {
                preview_assistant_prompt_improver(request.params, state).await
            }
            "assistantPrompt.improveLaunch" => {
                launch_assistant_prompt_improver(request.params, state).await
            }
            "settings.improvePreview" => preview_settings_improver(request.params, state).await,
            "settings.improveLaunch" => launch_settings_improver(request.params, state).await,
            "configuration.versionRestore" => {
                restore_configuration_version(request.params, state).await
            }
            "task.launchTerminal" => {
                launch_task_session(request.params, false, task_launch_deadline, state).await
            }
            "task.previewAgent" => {
                preview_task_agent_session(request.params, task_launch_deadline, state).await
            }
            "task.launchAgent" => {
                launch_task_session(request.params, true, task_launch_deadline, state).await
            }
            "task.previewWorkflow" => {
                preview_task_workflow_session(request.params, task_launch_deadline, state).await
            }
            "task.launchWorkflow" => launch_agent_session(request.params, state).await,
            "project.previewWorkflow" => {
                preview_project_workflow_session(request.params, state).await
            }
            "project.launchWorkflow" => launch_agent_session(request.params, state).await,
            "task.startRun" => {
                launch_task_run(request.params, false, task_launch_deadline, state).await
            }
            "task.restartRun" => {
                launch_task_run(request.params, true, task_launch_deadline, state).await
            }
            "project.startRun" => launch_project_run(request.params, false, state).await,
            "project.restartRun" => launch_project_run(request.params, true, state).await,
            "task.close" => close_task(request.params, state).await,
            "task.archive" => archive_task(request.params, state).await,
            "task.restore" => restore_task(request.params, state).await,
            "task.reopen" => reopen_task(request.params, state).await,
            "session.terminate" => terminate_session(request.params, state).await,
            "session.previewResumeAgent" => {
                preview_resume_agent_session(request.params, state).await
            }
            "session.resumeAgent" => resume_agent_session(request.params, state).await,
            "session.switchAgentAccount" => {
                switch_agent_session_account(request.params, state).await
            }
            "session.restartAgent" => restart_agent_session(request.params, state).await,
            "session.previewRelocateAgentToTask" => {
                preview_relocate_agent_session(request.params, task_launch_deadline, state).await
            }
            "session.relocateAgentToTask" => relocate_agent_session(request.params, state).await,
            "session.previewRelocateAgentToProject" => {
                preview_relocate_agent_to_project(request.params, state).await
            }
            "session.relocateAgentToProject" => relocate_agent_session(request.params, state).await,
            "session.jiraTaskProposalApprove" => {
                super::jira_task_proposal::approve(request.params, state).await
            }
            "session.jiraTaskProposalRespond" => {
                super::jira_task_proposal::respond(request.params, state).await
            }
            "session.restoreArchived" => restore_archived_session(request.params, state).await,
            "session.listDeleted" => list_deleted_sessions(request.params, state).await,
            "session.restoreDeleted" => restore_deleted_session(request.params, state).await,
            "session.restartAgentsForClientLaunch" => {
                restart_agents_for_client_launch(request.params, state).await
            }
            "session.close" => close_session(request.params, state).await,
            "task.bindBranch" => bind_task_branch(request.params, state).await,
            "task.provisionWorktree" => provision_task_worktree(request.params, state).await,
            "task.inspectWorktreeCleanup" => {
                inspect_task_worktree_cleanup(request.params, state).await
            }
            "task.worktreeChangeList" => task_worktree_change_list(request.params, state).await,
            "task.worktreeDiff" => task_worktree_diff(request.params, state).await,
            "task.worktreePreImage" => task_worktree_pre_image(request.params, state).await,
            "task.branchCommitSummaryList" => {
                task_branch_commit_summary_list(request.params, state).await
            }
            "task.branchCommitList" => task_branch_commit_list(request.params, state).await,
            "task.branchCommitChangeList" => {
                task_branch_commit_change_list(request.params, state).await
            }
            "task.branchCommitDiff" => task_branch_commit_diff(request.params, state).await,
            "task.branchCommitPreImage" => {
                task_branch_commit_pre_image(request.params, state).await
            }
            "task.inspectWorktreeRepair" => {
                inspect_task_worktree_repair(request.params, state).await
            }
            "task.cleanupWorktree" => cleanup_task_worktree(request.params, state).await,
            "task.forgetStaleWorktree" => {
                resolve_stale_task_worktree(request.params, false, state).await
            }
            "task.discardStaleWorktree" => {
                resolve_stale_task_worktree(request.params, true, state).await
            }
            "task.repairWorktree" => repair_task_worktree(request.params, state).await,
            "task.dismissWorktreeRepair" => {
                dismiss_task_worktree_repair(request.params, state).await
            }
            "task.dismissWorktreeProvisioning" => {
                dismiss_task_worktree_provisioning(request.params, state).await
            }
            "task.create" => {
                super::super::task_automation::create_task(request.params, state).await
            }
            "task.list" => {
                let core = state.core.lock().await;
                core.list_tasks_current(request.params)
            }
            "workspace.directoryList" => {
                super::handlers::observe_workspace_files(request.params, false, state).await
            }
            "workspace.fileRead" => {
                super::handlers::observe_workspace_files(request.params, true, state).await
            }
            "workspace.fileSearch" => {
                super::handlers::search_workspace_files(request.params, state).await
            }
            "workspace.fileWrite" => {
                super::handlers::write_workspace_file(request.params, state).await
            }
            "sourceControl.status" => {
                super::handlers::source_control_status(request.params, state).await
            }
            method @ ("sourceControl.stage"
            | "sourceControl.unstage"
            | "sourceControl.discard"
            | "sourceControl.commit"
            | "sourceControl.push"
            | "sourceControl.pull"
            | "sourceControl.fetch") => {
                use super::handlers::SourceControlRequest as Request;
                let source_control = match method {
                    "sourceControl.stage" => Request::Stage,
                    "sourceControl.unstage" => Request::Unstage,
                    "sourceControl.discard" => Request::Discard,
                    "sourceControl.commit" => Request::Commit,
                    "sourceControl.push" => Request::Sync(termloop_core::SourceControlSync::Push),
                    "sourceControl.pull" => Request::Sync(termloop_core::SourceControlSync::Pull),
                    _ => Request::Sync(termloop_core::SourceControlSync::Fetch),
                };
                super::handlers::source_control_mutation(request.params, source_control, state)
                    .await
            }
            "project.listLocalBranches" => project_list_local_branches(request.params, state).await,
            "project.runEnvironmentGet" => {
                let is_admin = scope == Some(ClientScope::Full);
                super::super::playbook_run_command::get_environment(request.params, is_admin, state)
                    .await
            }
            "project.runEnvironmentDetect" => {
                super::super::environment_setup::detect(request.params, state).await
            }
            "project.runEnvironmentSetUp" => {
                super::super::environment_setup::set_up(request.params, state).await
            }
            "project.runEnvironmentSetUpCancel" => {
                super::super::environment_setup::cancel(request.params, state).await
            }
            "project.runEnvironmentRetry" => {
                super::super::environment_setup::retry(request.params, state).await
            }
            "project.agentDockerSet" => {
                super::super::environment_setup::set_docker(request.params, state).await
            }
            "project.runCacheWarm" => {
                super::super::playbook_run_command::warm_cache(request.params, state).await
            }
            "agentRun.list" | "agentRun.get" => {
                let is_admin = scope == Some(ClientScope::Full);
                let mut core = state.core.lock().await;
                core.agent_runs(&request.method, request.params, is_admin)
            }
            "agentWork.start" => {
                let requested_by = connection_actor(state, remote_device_id);
                super::super::agent_work::start(request.params, requested_by, state).await
            }
            "workflowAssistant.send"
            | "workflowAssistant.findChangePath"
            | "workflowAssistant.cancel"
            | "workflowAssistant.apply"
            | "workflowAssistant.discard"
            | "workflowAssistant.clear" => {
                let actor = connection_actor(state, remote_device_id);
                super::super::workflow_assistant::change(
                    &request.method,
                    request.params,
                    actor,
                    state,
                )
                .await
            }
            "request.decide" | "request.cancel" | "request.retry" => {
                let actor = connection_actor(state, remote_device_id);
                super::super::request::change(&request.method, request.params, actor, state).await
            }
            "agentWork.cancel" => {
                super::super::agent_work::cancel(request.params, state).await
            }
            "project.worktreeSummary" => project_worktree_summary(request.params, state).await,
            "project.worktreeChangeList" => {
                project_worktree_change_list(request.params, state).await
            }
            "project.worktreeDiff" => project_worktree_diff(request.params, state).await,
            "project.worktreePreImage" => project_worktree_pre_image(request.params, state).await,
            "gitHost.pullRequestList" => git_host_pull_request_list(request.params, state).await,
            "gitHost.pullRequestChangeList" => {
                git_host_pull_request_change_list(request.params, state).await
            }
            "gitHost.pullRequestDiff" => git_host_pull_request_diff(request.params, state).await,
            "gitHost.repositoryPullRequestList" => {
                super::handlers::git_host_repository_pull_request_list(request.params, state).await
            }
            "gitHost.projectRepository" => {
                super::handlers::git_host_project_repository(request.params, state).await
            }
            method @ "agent.attentionAcknowledge" => {
                agent_presentation_command(method, "acknowledged", request.params, state).await
            }
            method @ "agent.pendingWakesMute" => {
                agent_presentation_command(method, "muted", request.params, state).await
            }
            "githubApp.status" | "githubApp.repositories" | "githubApp.begin" | "githubApp.complete" | "githubApp.remove" => {
                let full = scope == Some(ClientScope::Full);
                super::handlers::github_app(&request.method, request.params, full, state).await
            }
            "githubToken.set"
            | "githubToken.discover"
            | "githubToken.choose"
            | "githubToken.choiceCancel"
            | "githubToken.check"
            | "githubToken.remove" => {
                super::handlers::github_token(&request.method, request.params, state).await
            }
            "packageRegistry.list"
            | "packageRegistry.give"
            | "packageRegistry.replace"
            | "packageRegistry.remove" => {
                super::handlers::package_registry(&request.method, request.params, state).await
            }
            "slack.status"
            | "slack.connect"
            | "slack.disconnect"
            | "slack.channels"
            | "slack.people"
            | "slack.linkPut"
            | "slack.linkRemove" => {
                super::handlers::slack(&request.method, request.params, state).await
            }
            "integration.statusList" => {
                super::handlers::integration_status_list(request.params, state).await
            }
            "integration.azureDevOpsTokenSet" => {
                super::handlers::integration_azure_devops_token_set(request.params, state).await
            }
            _ => {
                let mut core = state.core.lock().await;
                let previous_revision = core.state_revision();
                let result = core.handle(&request.method, request.params);
                let current_revision = core.state_revision();
                drop(core);
                if let Some(impact) = fallback_mutation_impact(&request.method) {
                    queue_changed_commit_invalidation(
                        state,
                        impact,
                        previous_revision,
                        current_revision,
                    )
                    .await;
                }
                result
            }
        };
        if result.is_ok()
            && matches!(
                request.method.as_str(),
                "routine.configurationUpdate"
                    | "routine.contextUpdate"
                    | "routine.configurationDelete"
                    | "playbook.update"
                    | "project.delete"
            )
        {
            let core = state.core.lock().await;
            if let Ok(mut capabilities) = state.tracker_report_capabilities.lock() {
                capabilities.retain_current(&core, current_epoch_ms());
            }
        }
        if result.is_ok()
            && matches!(
                request.method.as_str(),
                "playbook.actionRunAgain"
                    | "playbook.checkAgain"
                    | "playbook.tryStep"
                    | "playbook.tryAction"
                    | "playbook.stepTrialSet"
            )
        {
            state.tracker_runtime_wake.notify_one();
        }
        // What an agent is told to do outside TermLoop is for admins.
        let result = if scope == Some(ClientScope::Full) {
            result
        } else {
            result.map(|value| termloop_core::without_outside_instructions(&request.method, value))
        };
        if result.is_ok()
            && request.method == "project.delete"
            && let Some(project_id) = requested_project_id.as_deref()
        {
            state.companion_wakes.discard(project_id);
        }
        if result.is_ok()
            && matches!(
                request.method.as_str(),
                "project.delete"
                    | "task.dismissWorktreeProvisioning"
                    | "task.cleanupWorktree"
                    | "task.forgetStaleWorktree"
                    | "task.discardStaleWorktree"
                    | "task.repairWorktree"
                    | "task.dismissWorktreeRepair"
                    | "task.delete"
                    | "task.deleteArchived"
            )
        {
            refresh_all_health_demands(state).await;
        }
        if let Ok(value) = &result
            && request.method == "session.launchTerminal"
            && let Some(cwd) = value
                .get("process")
                .and_then(|process| process.get("cwd"))
                .and_then(serde_json::Value::as_str)
        {
            refresh_task_presence_for_cwd(state, cwd).await;
        }
        if result.is_ok()
            && request.method == "task.provisionWorktree"
            && let Some(task_id) = requested_task_id.as_deref()
        {
            invalidate_automatic_git_host_task(state, task_id).await;
        } else if result.is_ok()
            && request.method == "task.reopen"
            && let Some(task_id) = requested_task_id.as_deref()
        {
            invalidate_automatic_git_host_task(state, task_id).await;
        } else if result.is_ok()
            && matches!(
                request.method.as_str(),
                "task.delete" | "task.deleteArchived"
            )
        {
            let state_revision = state.core_projection.state_revision();
            let _ = state.invalidations.send(ProjectionInvalidatedPayload {
                topics: vec![ProjectionTopic::GitHost],
                state_revision,
                observation_sequence: state.observation_sequence.load(Ordering::Relaxed),
                entity_scopes: None,
            });
        }
        // A missing CLI or an unusable worktree is refused by the preview, before
        // the launch owner that logs its own failures is ever reached.
        if let Err(error) = &result
            && matches!(
                request.method.as_str(),
                "session.previewAgent" | "quickAction.preview" | "task.previewAgent"
            )
        {
            tracing::warn!(
                %error,
                method = %request.method,
                task_id = requested_task_id.as_deref().unwrap_or_default(),
                "agent launch preview refused"
            );
        }
        match result {
            Ok(result) if protocol::validate_method_result(&request.method, &result) => {
                ControlResponse {
                    id: request.id,
                    ok: true,
                    result: Some(result),
                    error: None,
                }
            }
            Ok(_) => response_error(
                request.id,
                ErrorCode::Internal,
                "method result violated the protocol schema",
            ),
            Err(termloop_core::CoreError::MethodNotFound) => {
                response_error(request.id, ErrorCode::MethodNotFound, "method not found")
            }
            Err(error @ termloop_core::CoreError::NeedsTeams) => {
                response_error(request.id, ErrorCode::MethodNotFound, &error.to_string())
            }
            Err(termloop_core::CoreError::InvalidParams(message)) => {
                response_error(request.id, ErrorCode::InvalidMessage, &message)
            }
            Err(termloop_core::CoreError::PlaybookExitInvalid(problem)) => {
                playbook_exit_error_response(request.id, &problem)
            }
            Err(termloop_core::CoreError::NotFound) => {
                response_error(request.id, ErrorCode::NotFound, "record not found")
            }
            Err(error @ termloop_core::CoreError::DeveloperUnknown) => {
                response_error(request.id, ErrorCode::NotFound, &error.to_string())
            }
            Err(error @ termloop_core::CoreError::DeveloperIsOff) => {
                response_error(request.id, ErrorCode::Conflict, &error.to_string())
            }
            Err(termloop_core::CoreError::RevisionConflict) => response_error(
                request.id,
                ErrorCode::Conflict,
                "state revision changed; refresh and try again",
            ),
            Err(termloop_core::CoreError::BranchNotFound) => {
                response_error(request.id, ErrorCode::NotFound, "branch not found")
            }
            Err(termloop_core::CoreError::BranchHeldByTask { task_id }) => response_conflict(
                request.id,
                ProtocolErrorDetails::BranchHeldByTask { task_id },
                "branch is held by another Task",
            ),
            Err(termloop_core::CoreError::TaskBranchAlreadyBound { task_id }) => response_conflict(
                request.id,
                ProtocolErrorDetails::TaskBranchAlreadyBound { task_id },
                "Task already has a different branch binding",
            ),
            Err(termloop_core::CoreError::WorktreePathHeldByTask { task_id }) => response_conflict(
                request.id,
                ProtocolErrorDetails::WorktreePathHeldByTask { task_id },
                "worktree path is held by another Task",
            ),
            Err(termloop_core::CoreError::ProvisioningAlreadyInProgress { operation_id }) => {
                response_conflict(
                    request.id,
                    ProtocolErrorDetails::ProvisioningAlreadyInProgress { operation_id },
                    "another provisioning specification is already in progress",
                )
            }
            Err(termloop_core::CoreError::OperationIdReused { operation_id }) => response_conflict(
                request.id,
                ProtocolErrorDetails::OperationIdReused { operation_id },
                "operation ID was reused with another specification",
            ),
            Err(termloop_core::CoreError::BranchCheckedOutElsewhere { worktree_path }) => {
                response_conflict(
                    request.id,
                    ProtocolErrorDetails::BranchCheckedOutElsewhere { worktree_path },
                    "branch is already checked out in another worktree",
                )
            }
            Err(termloop_core::CoreError::WorktreeRecoveryAttention { operation_id }) => {
                response_conflict(
                    request.id,
                    ProtocolErrorDetails::WorktreeRecoveryAttention { operation_id },
                    "worktree recovery needs attention",
                )
            }
            Err(termloop_core::CoreError::TaskWorktreeCleanupRequired { task_id }) => {
                response_conflict(
                    request.id,
                    ProtocolErrorDetails::TaskWorktreeCleanupRequired { task_id },
                    "Task worktree must be cleaned up before deletion",
                )
            }
            Err(termloop_core::CoreError::TaskArchived { task_id }) => response_conflict(
                request.id,
                ProtocolErrorDetails::TaskArchived { task_id },
                "Task is archived; restore it before changing active workflow state",
            ),
            Err(termloop_core::CoreError::TaskNotArchived { task_id }) => response_conflict(
                request.id,
                ProtocolErrorDetails::TaskNotArchived { task_id },
                "Task is not archived",
            ),
            Err(termloop_core::CoreError::ArchivePreviewStale { task_id }) => response_conflict(
                request.id,
                ProtocolErrorDetails::ArchivePreviewStale { task_id },
                "Task archive preview is stale; inspect again",
            ),
            Err(termloop_core::CoreError::ArchiveRefused {
                task_id,
                blockers,
                session_ids,
            }) => response_conflict(
                request.id,
                ProtocolErrorDetails::ArchiveRefused {
                    task_id,
                    blockers,
                    session_ids,
                },
                "Task archive was refused by the current safety inspection",
            ),
            Err(termloop_core::CoreError::ArchiveInProgress {
                task_id,
                operation_id,
            }) => response_conflict(
                request.id,
                ProtocolErrorDetails::ArchiveInProgress {
                    task_id,
                    operation_id,
                },
                "Task archive is already in progress",
            ),
            Err(termloop_core::CoreError::ArchiveRecoveryAttention {
                task_id,
                operation_id,
            }) => response_conflict(
                request.id,
                ProtocolErrorDetails::ArchiveRecoveryAttention {
                    task_id,
                    operation_id,
                },
                "Task archive needs recovery attention",
            ),
            Err(termloop_core::CoreError::SessionSuspendedByTaskArchive { session_id }) => {
                response_conflict(
                    request.id,
                    ProtocolErrorDetails::SessionSuspendedByTaskArchive { session_id },
                    "Session is suspended by a Task archive",
                )
            }
            Err(termloop_core::CoreError::CleanupInProgress {
                task_id,
                operation_id,
            }) => response_conflict(
                request.id,
                ProtocolErrorDetails::CleanupInProgress {
                    task_id,
                    operation_id,
                },
                "worktree cleanup is already in progress",
            ),
            Err(termloop_core::CoreError::WorktreeCleanupRefused {
                task_id,
                expected_managed_worktree_operation_id,
                expected_worktree_generation,
                blockers,
            }) => response_conflict(
                request.id,
                ProtocolErrorDetails::WorktreeCleanupRefused {
                    task_id,
                    expected_managed_worktree_operation_id,
                    expected_worktree_generation,
                    blockers: blockers
                        .into_iter()
                        .map(|blocker| {
                            serde_json::from_value(json!(
                                termloop_core::task_worktree::cleanup_blocker_name(&blocker)
                            ))
                            .expect("core cleanup blocker matches the generated contract")
                        })
                        .collect(),
                },
                "worktree cleanup was refused",
            ),
            Err(termloop_core::CoreError::ManagedWorktreeProofChanged {
                task_id,
                current_managed_worktree_operation_id,
                current_worktree_generation,
            }) => {
                if requested_method == "task.inspectWorktreeCleanup"
                    || requested_method == "task.worktreeChangeList"
                    || requested_method == "task.worktreeDiff"
                    || requested_method == "task.worktreePreImage"
                {
                    response_error(
                        request.id,
                        ErrorCode::Conflict,
                        "worktree changed during inspection; inspect again",
                    )
                } else {
                    response_conflict(
                        request.id,
                        ProtocolErrorDetails::ManagedWorktreeProofChanged {
                            task_id,
                            expected_managed_worktree_operation_id: cleanup_expected_proof,
                            expected_worktree_generation: cleanup_expected_generation,
                            current_managed_worktree_operation_id,
                            current_worktree_generation,
                        },
                        "managed worktree proof changed",
                    )
                }
            }
            Err(termloop_core::CoreError::WorktreeCleanupRecoveryAttention { operation_id }) => {
                response_conflict(
                    request.id,
                    ProtocolErrorDetails::WorktreeCleanupRecoveryAttention { operation_id },
                    "worktree cleanup needs recovery attention",
                )
            }
            Err(termloop_core::CoreError::StaleDisposalInProgress {
                task_id,
                operation_id,
            }) => response_conflict(
                request.id,
                ProtocolErrorDetails::StaleDisposalInProgress {
                    task_id,
                    operation_id,
                },
                "stale worktree resolution is already in progress",
            ),
            Err(termloop_core::CoreError::WorktreeStaleResolutionRefused {
                task_id,
                expected_managed_worktree_operation_id,
                expected_worktree_generation,
                blockers,
            }) => response_conflict(
                request.id,
                ProtocolErrorDetails::WorktreeStaleResolutionRefused {
                    task_id,
                    expected_managed_worktree_operation_id,
                    expected_worktree_generation,
                    blockers: blockers
                        .into_iter()
                        .map(|blocker| {
                            serde_json::from_value(json!(
                                termloop_core::task_worktree::stale_resolution_blocker_name(
                                    &blocker
                                )
                            ))
                            .expect("core stale blocker matches the generated contract")
                        })
                        .collect(),
                },
                "stale worktree resolution was refused",
            ),
            Err(termloop_core::CoreError::WorktreeStaleDisposalRecoveryAttention {
                task_id,
                operation_id,
            }) => response_conflict(
                request.id,
                ProtocolErrorDetails::WorktreeStaleDisposalRecoveryAttention {
                    task_id,
                    operation_id,
                },
                "stale worktree disposal needs recovery attention",
            ),
            Err(termloop_core::CoreError::TaskWorktreeRequired { task_id }) => response_conflict(
                request.id,
                ProtocolErrorDetails::WorktreeRequired { task_id },
                "Task requires a managed worktree",
            ),
            Err(termloop_core::CoreError::TaskWorktreeUnavailable { task_id, reason }) => {
                let reason = match reason {
                    termloop_core::TaskWorktreeUnavailableReason::ManagedProofMissing => {
                        protocol::TaskWorktreeUnavailableReason::ManagedProofMissing
                    }
                    termloop_core::TaskWorktreeUnavailableReason::ManagedProofMismatch => {
                        protocol::TaskWorktreeUnavailableReason::ManagedProofMismatch
                    }
                    termloop_core::TaskWorktreeUnavailableReason::PathAbsent => {
                        protocol::TaskWorktreeUnavailableReason::PathAbsent
                    }
                    termloop_core::TaskWorktreeUnavailableReason::PathReplaced => {
                        protocol::TaskWorktreeUnavailableReason::PathReplaced
                    }
                    termloop_core::TaskWorktreeUnavailableReason::RegistrationAbsent => {
                        protocol::TaskWorktreeUnavailableReason::RegistrationAbsent
                    }
                    termloop_core::TaskWorktreeUnavailableReason::RegistrationMismatch => {
                        protocol::TaskWorktreeUnavailableReason::RegistrationMismatch
                    }
                    termloop_core::TaskWorktreeUnavailableReason::HeadMismatch => {
                        protocol::TaskWorktreeUnavailableReason::HeadMismatch
                    }
                    termloop_core::TaskWorktreeUnavailableReason::ObservationUnknown => {
                        protocol::TaskWorktreeUnavailableReason::ObservationUnknown
                    }
                    termloop_core::TaskWorktreeUnavailableReason::RepositoryUnavailable => {
                        protocol::TaskWorktreeUnavailableReason::RepositoryUnavailable
                    }
                    termloop_core::TaskWorktreeUnavailableReason::PermissionDenied => {
                        protocol::TaskWorktreeUnavailableReason::PermissionDenied
                    }
                    termloop_core::TaskWorktreeUnavailableReason::UnsupportedGit => {
                        protocol::TaskWorktreeUnavailableReason::UnsupportedGit
                    }
                    termloop_core::TaskWorktreeUnavailableReason::Timeout => {
                        protocol::TaskWorktreeUnavailableReason::Timeout
                    }
                    termloop_core::TaskWorktreeUnavailableReason::OutputLimit => {
                        protocol::TaskWorktreeUnavailableReason::OutputLimit
                    }
                    termloop_core::TaskWorktreeUnavailableReason::RepairRecoveryAttention => {
                        protocol::TaskWorktreeUnavailableReason::RepairRecoveryAttention
                    }
                };
                response_conflict(
                    request.id,
                    ProtocolErrorDetails::WorktreeUnavailable { task_id, reason },
                    "Task worktree is unavailable",
                )
            }
            Err(termloop_core::CoreError::RepairInProgress {
                task_id,
                operation_id,
            }) => response_conflict(
                request.id,
                ProtocolErrorDetails::RepairInProgress {
                    task_id,
                    operation_id,
                },
                "worktree repair is already in progress",
            ),
            Err(termloop_core::CoreError::WorktreeRepairRefused {
                task_id,
                expected_managed_worktree_operation_id,
                expected_worktree_generation,
                blockers,
            }) => response_conflict(
                request.id,
                ProtocolErrorDetails::WorktreeRepairRefused {
                    task_id,
                    expected_managed_worktree_operation_id,
                    expected_worktree_generation,
                    blockers: blockers
                        .into_iter()
                        .map(|blocker| {
                            serde_json::from_value(json!(
                                termloop_core::task_worktree::repair_blocker_name(&blocker)
                            ))
                            .expect("repair blocker matches contract")
                        })
                        .collect(),
                },
                "worktree repair was refused",
            ),
            Err(termloop_core::CoreError::WorktreeRepairRecoveryAttention {
                task_id,
                operation_id,
            }) => response_conflict(
                request.id,
                ProtocolErrorDetails::WorktreeRepairRecoveryAttention {
                    task_id,
                    operation_id,
                },
                "worktree repair needs recovery attention",
            ),
            Err(termloop_core::CoreError::WorktreePathConflict) => response_error(
                request.id,
                ErrorCode::Conflict,
                "worktree path conflicts with an existing path or registration",
            ),
            Err(termloop_core::CoreError::BranchMutationConflict) => response_error(
                request.id,
                ErrorCode::Conflict,
                "branch changed or became unavailable during provisioning",
            ),
            Err(termloop_core::CoreError::WorktreeLocked) => {
                response_error(request.id, ErrorCode::OperationFailed, "worktree is locked")
            }
            Err(
                error @ (termloop_core::CoreError::RepositoryUnavailable
                | termloop_core::CoreError::RemoteUnavailable
                | termloop_core::CoreError::GitUnavailable
                | termloop_core::CoreError::GitUnsupportedVersion
                | termloop_core::CoreError::RepositoryPermissionDenied
                | termloop_core::CoreError::GitObservationTimedOut
                | termloop_core::CoreError::GitObservationOutputBound
                | termloop_core::CoreError::CorruptRepository
                | termloop_core::CoreError::UnsupportedRepository),
            ) => git_observation_error_response(request.id, error),
            Err(termloop_core::CoreError::SourceControlRefused { reason }) => {
                let (code, message) = source_control_refusal(reason);
                response_error(request.id, code, message)
            }
            Err(termloop_core::CoreError::ProjectDeleteBlocked(blocker)) => {
                let (message, blocker) = match blocker {
                    termloop_core::ProjectDeleteBlocker::Worktrees => (
                        "clean up the Project's Task worktrees first",
                        ProjectDeleteBlocker::Worktrees,
                    ),
                };
                response_conflict(
                    request.id,
                    ProtocolErrorDetails::ProjectDeleteBlocked { blocker },
                    message,
                )
            }
            Err(termloop_core::CoreError::AgentUnsupported) => response_error(
                request.id,
                ErrorCode::AgentUnsupported,
                "agent is not supported",
            ),
            Err(termloop_core::CoreError::WorkflowExecutionActive { task_id }) => response_error(
                request.id,
                ErrorCode::Conflict,
                &format!(
                    "Task {task_id} already has an active workflow; cancel it before starting another"
                ),
            ),
            Err(termloop_core::CoreError::ProjectWorkflowExecutionActive { project_id }) => {
                response_error(
                    request.id,
                    ErrorCode::Conflict,
                    &format!(
                        "Project {project_id} already has an active workflow; finish or stop it before starting another"
                    ),
                )
            }
            Err(termloop_core::CoreError::AgentForkUnavailable { reason }) => {
                let reason = match reason {
                    termloop_core::AgentForkUnavailableReason::SourceNotRunning => {
                        protocol::AgentForkUnavailableReason::SourceNotRunning
                    }
                    termloop_core::AgentForkUnavailableReason::ResumeRefMissing => {
                        protocol::AgentForkUnavailableReason::ResumeRefMissing
                    }
                    termloop_core::AgentForkUnavailableReason::CapabilityUnavailable => {
                        protocol::AgentForkUnavailableReason::CapabilityUnavailable
                    }
                    termloop_core::AgentForkUnavailableReason::CwdUnavailable => {
                        protocol::AgentForkUnavailableReason::CwdUnavailable
                    }
                    termloop_core::AgentForkUnavailableReason::LaunchReserved => {
                        protocol::AgentForkUnavailableReason::LaunchReserved
                    }
                    termloop_core::AgentForkUnavailableReason::ProviderRejected => {
                        protocol::AgentForkUnavailableReason::ProviderRejected
                    }
                    termloop_core::AgentForkUnavailableReason::ProviderHistoryDamaged => {
                        protocol::AgentForkUnavailableReason::ProviderHistoryDamaged
                    }
                    termloop_core::AgentForkUnavailableReason::ConversationUnconfirmed => {
                        protocol::AgentForkUnavailableReason::ConversationUnconfirmed
                    }
                    termloop_core::AgentForkUnavailableReason::StartupExited => {
                        protocol::AgentForkUnavailableReason::StartupExited
                    }
                    termloop_core::AgentForkUnavailableReason::StartupTimedOut => {
                        protocol::AgentForkUnavailableReason::StartupTimedOut
                    }
                    termloop_core::AgentForkUnavailableReason::RuntimeConflict => {
                        protocol::AgentForkUnavailableReason::RuntimeConflict
                    }
                };
                response_conflict(
                    request.id,
                    ProtocolErrorDetails::AgentForkUnavailable { reason },
                    "agent conversation fork is unavailable",
                )
            }
            Err(termloop_core::CoreError::ProviderHistoryRepairUnavailable {
                session_id,
                reason,
            }) => {
                let reason = match reason {
                    termloop_core::ProviderHistoryRepairUnavailableReason::SessionRunning => {
                        protocol::ProviderHistoryRepairUnavailableReason::SessionRunning
                    }
                    termloop_core::ProviderHistoryRepairUnavailableReason::ProviderUnsupported => {
                        protocol::ProviderHistoryRepairUnavailableReason::ProviderUnsupported
                    }
                    termloop_core::ProviderHistoryRepairUnavailableReason::ResumeRefMissing => {
                        protocol::ProviderHistoryRepairUnavailableReason::ResumeRefMissing
                    }
                    termloop_core::ProviderHistoryRepairUnavailableReason::HistoryUnavailable => {
                        protocol::ProviderHistoryRepairUnavailableReason::HistoryUnavailable
                    }
                    termloop_core::ProviderHistoryRepairUnavailableReason::DamageUnrecognized => {
                        protocol::ProviderHistoryRepairUnavailableReason::DamageUnrecognized
                    }
                    termloop_core::ProviderHistoryRepairUnavailableReason::MutationFailed => {
                        protocol::ProviderHistoryRepairUnavailableReason::MutationFailed
                    }
                    termloop_core::ProviderHistoryRepairUnavailableReason::VerificationFailed => {
                        protocol::ProviderHistoryRepairUnavailableReason::VerificationFailed
                    }
                    termloop_core::ProviderHistoryRepairUnavailableReason::RecoveryAttention => {
                        protocol::ProviderHistoryRepairUnavailableReason::RecoveryAttention
                    }
                    termloop_core::ProviderHistoryRepairUnavailableReason::RuntimeConflict => {
                        protocol::ProviderHistoryRepairUnavailableReason::RuntimeConflict
                    }
                };
                response_conflict(
                    request.id,
                    ProtocolErrorDetails::ProviderHistoryRepairUnavailable { session_id, reason },
                    "provider history repair is unavailable",
                )
            }
            Err(termloop_core::CoreError::CapabilityDenied) => response_error(
                request.id,
                ErrorCode::CapabilityDenied,
                "credential does not allow this observation",
            ),
            Err(termloop_core::CoreError::CompanionTranscriptQuotaExceeded) => response_error(
                request.id,
                ErrorCode::QuotaExceeded,
                "Companion transcript quota exceeded; export and clear it before appending",
            ),
            Err(termloop_core::CoreError::AgentCapabilityUnproven) => response_error(
                request.id,
                ErrorCode::CapabilityUnproven,
                "selected assistant CLI is unavailable",
            ),
            Err(termloop_core::CoreError::TrackerRuntimeActive) => response_error(
                request.id,
                ErrorCode::Conflict,
                "disable and stop the Routine before deleting it",
            ),
            Err(error @ termloop_core::CoreError::PlaybookStepRoutineHeld { .. }) => {
                response_error(request.id, ErrorCode::Conflict, &error.to_string())
            }
            Err(termloop_core::CoreError::TrackerReportStale) => response_error(
                request.id,
                ErrorCode::Conflict,
                "Routine check expired or changed generation",
            ),
            Err(termloop_core::CoreError::TrackerReportInvalid) => response_error(
                request.id,
                ErrorCode::InvalidMessage,
                "Routine report is invalid",
            ),
            Err(error) => {
                response_error(request.id, ErrorCode::OperationFailed, &error.to_string())
            }
        }
    };
    let subscription = if response.ok && requested_method == "control.subscribe" {
        response
            .result
            .as_ref()
            .and_then(|value| serde_json::from_value::<ControlSubscribeResult>(value.clone()).ok())
            .map(|value| value.topics)
    } else {
        None
    };
    DispatchOutcome {
        response: serde_json::to_string(&response).expect("control response is serializable"),
        subscription,
        project_demands: response.ok.then_some(requested_project_demands).flatten(),
        post_response: response.ok.then_some(post_response).flatten(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Inspects the future's type without constructing AppState or polling it.
    fn future_size<F: Future>(_: impl FnOnce(ControlRequest, &'static AppState) -> F) -> usize {
        std::mem::size_of::<F>()
    }

    #[test]
    fn dispatch_future_leaves_room_on_the_default_worker_stack() {
        const MAX_DISPATCH_FUTURE_BYTES: usize = 4 * 1024;
        let size = future_size(|request, state| {
            dispatch(request, state, ConnectionOrigin::LocalEpoch, None)
        });
        assert!(
            size <= MAX_DISPATCH_FUTURE_BYTES,
            "dispatch future occupies {size} bytes; keep dispatch_inner boxed"
        );
    }
}
