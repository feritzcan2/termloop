use super::*;
use crate::companion_integrations::playbook_runtime::tests::pipeline_runtime;
use crate::session_launch::PlaybookEvaluationLaunch;
use termloop_domain::{
    PlaybookStepVerdict, ResumeProvider, ResumeRef, TaskBranchBinding, TaskWorktreeBinding,
};

fn observation(state: AgentState, sequence: u64, time: u64) -> AgentObservation {
    AgentObservation {
        state,
        source: termloop_agents::AgentSignalSource::Hook,
        sequence,
        observed_at_epoch_ms: time,
    }
}

pub(crate) fn attach_agents(runtime: &mut CoreRuntime, root: &std::path::Path, ids: &[&str]) {
    use termloop_domain::{
        ManagedWorktreeProof, NormalizedWorktreeSpec, ProvisioningBranchMode, ProvisioningStage,
        WorktreeProvisioningOperation,
    };
    let path = root.to_string_lossy().into_owned();
    let spec = NormalizedWorktreeSpec {
        version: 1,
        repository_root: path.clone(),
        repository_common_dir: format!("{path}/.git"),
        destination_path: path.clone(),
        branch_name: "task/evaluation".into(),
        branch_mode: ProvisioningBranchMode::Create,
        base_ref: Some("refs/heads/main".into()),
        base_oid: Some("a".repeat(40)),
    };
    runtime
        .store
        .begin_task_worktree_provisioning(
            &runtime.write_authority,
            WorktreeProvisioningOperation {
                operation_id: "provision-evaluation".into(),
                task_id: "task-1".into(),
                project_id: runtime
                    .store
                    .tasks()
                    .iter()
                    .find(|t| t.id == "task-1")
                    .unwrap()
                    .project_id
                    .clone(),
                spec: spec.clone(),
                stage: ProvisioningStage::Reserved,
                created_branch_ref: false,
                failure: None,
                started_at_epoch_ms: 2,
                updated_at_epoch_ms: 2,
            },
        )
        .unwrap();
    runtime
        .store
        .advance_task_worktree_provisioning(
            &runtime.write_authority,
            "task-1",
            "provision-evaluation",
            ProvisioningStage::WorktreeAdded,
            true,
            3,
        )
        .unwrap();
    runtime
        .store
        .commit_task_worktree_provisioning(
            &runtime.write_authority,
            "task-1",
            "provision-evaluation",
            termloop_store::ProvisioningCommit {
                branch: TaskBranchBinding {
                    repository_root: path.clone(),
                    name: "task/evaluation".into(),
                },
                worktree: TaskWorktreeBinding { path: path.clone() },
                proof: ManagedWorktreeProof {
                    task_id: "task-1".into(),
                    operation_id: "provision-evaluation".into(),
                    worktree_generation: 0,
                    normalized_spec_version: 1,
                    normalized_spec: spec,
                    repository_common_dir: format!("{path}/.git"),
                    registered_worktree_path: path,
                    branch_ref: "refs/heads/task/evaluation".into(),
                },
                updated_at_epoch_ms: 4,
            },
        )
        .unwrap();
    runtime
        .store
        .clear_task_worktree_provisioning(
            &runtime.write_authority,
            "task-1",
            "provision-evaluation",
        )
        .unwrap();
    for id in ids {
        let mut session = runtime
            .store
            .sessions()
            .iter()
            .find(|s| s.id == "steward-session")
            .unwrap()
            .clone();
        session.id = (*id).into();
        session.process.template_ref = Some("builtin.agent.interactive".into());
        session.launch_selection =
            termloop_domain::AgentLaunchSelection::new("gpt-6-astra", "bypassPermissions", "high");
        session.resume_ref =
            Some(ResumeRef::for_provider(ResumeProvider::Codex, format!("native-{id}")).unwrap());
        runtime
            .store
            .insert_session(&runtime.write_authority, session)
            .unwrap();
    }
    runtime
        .configure_agent_observations(crate::test_agent_observation_transport(root.to_path_buf()));
}

fn claim(runtime: &mut CoreRuntime, project: &str) -> StewardRoutineClaim {
    runtime
        .claim_next_playbook_step_or_idle(
            project,
            "evaluation-check".into(),
            termloop_platform::current_epoch_ms(),
        )
        .unwrap()
}

fn evaluator(runtime: &mut CoreRuntime, claim: &StewardRoutineClaim) {
    runtime
        .reserve_playbook_evaluation(claim, Some("source".into()), "reviewer".into(), 1)
        .unwrap();
    let capability = claim.capability.as_ref().unwrap();
    runtime
        .store
        .start_playbook_evaluation(
            &runtime.write_authority,
            termloop_domain::PlaybookEvaluationRecord {
                id: capability.check_id.clone(),
                project_id: capability.project_id.clone(),
                task_id: "task-1".into(),
                task_title: "Task snapshot".into(),
                milestone_id: claim.result["step"]["milestoneId"].as_str().unwrap().into(),
                milestone_title: "Step snapshot".into(),
                source_session_id: Some("source".into()),
                source_name: Some("Implementer".into()),
                session_id: "reviewer".into(),
                agent_id: "codex".into(),
                model: "gpt-6-luna".into(),
                permission: "plan".into(),
                started_at_epoch_ms: capability.claimed_at_epoch_ms,
                finished_at_epoch_ms: None,
                outcome: termloop_domain::PlaybookEvaluationOutcome::InProgress,
                evidence: String::new(),
                agent_report: None,
                criteria: vec![],
                pull_request_number: None,
                rewound_to: None,
                steward_wake: None,
                exit_taken: None,
                commands: None,
                reading_only: false,
                trial: false,
                team_agent_id: None,
            },
        )
        .unwrap();
    let mut session = runtime
        .store
        .sessions()
        .iter()
        .find(|s| s.id == "steward-session")
        .unwrap()
        .clone();
    session.id = "reviewer".into();
    session.process.template_ref = Some(EVALUATOR_TEMPLATE.into());
    session.launch_selection.permission = "plan".into();
    runtime
        .store
        .insert_session(&runtime.write_authority, session)
        .unwrap();
    runtime.mcp_authorizer.register(
        "reviewer".into(),
        1,
        AgentMcpRole::PlaybookEvaluator {
            check_id: "evaluation-check".into(),
        },
        "reviewer-token".into(),
    );
}

#[test]
fn activity_counts_work_and_ignores_duplicate_signals_and_idle_time() {
    let mut activity = TaskAgentActivity::default();
    activity.observe(observation(AgentState::Working, 1, 100));
    activity.observe(observation(AgentState::Idle, 2, 300));
    activity.observe(observation(AgentState::Working, 1, 500));
    assert_eq!(activity.score(10_000), (200, 300));
    activity.observe(observation(AgentState::Working, 3, 10_000));
    assert_eq!(activity.score(10_500), (700, 10_000));
}

#[test]
fn most_observed_task_work_wins_and_evaluators_never_become_candidates() {
    let (mut runtime, root, project) = pipeline_runtime();
    attach_agents(&mut runtime, &root, &["source", "second"]);
    // Unobserved peers still resolve to one deterministic Agent.
    assert_eq!(
        runtime
            .select_playbook_source(&project, "task-1", 1_000)
            .unwrap()
            .as_deref(),
        Some("second")
    );
    let working = observation(AgentState::Working, 1, 100);
    runtime.observe_task_agent_work("source", None, working);
    runtime.observe_task_agent_work(
        "source",
        Some(working),
        observation(AgentState::Idle, 2, 800),
    );
    runtime.observe_task_agent_work("second", None, working);
    runtime.observe_task_agent_work(
        "second",
        Some(working),
        observation(AgentState::Idle, 2, 200),
    );
    assert_eq!(
        runtime
            .select_playbook_source(&project, "task-1", 1_000)
            .unwrap()
            .as_deref(),
        Some("source")
    );
    let mut reviewer = runtime
        .store
        .sessions()
        .iter()
        .find(|s| s.id == "source")
        .unwrap()
        .clone();
    reviewer.id = "reviewer".into();
    reviewer.process.template_ref = Some(EVALUATOR_TEMPLATE.into());
    runtime
        .store
        .insert_session(&runtime.write_authority, reviewer)
        .unwrap();
    runtime.observe_task_agent_work("reviewer", None, working);
    assert!(
        !runtime
            .playbook_evaluation
            .activity
            .contains_key("reviewer")
    );
    let statuses = runtime
        .task_agent_status_projection_for_executor(&project, "task-1")
        .unwrap();
    assert!(
        !statuses
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["sessionId"] == "reviewer")
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn an_unmeasured_single_agent_is_usable_and_duplicate_claim_reuses_one_fork() {
    let (mut runtime, root, project) = pipeline_runtime();
    attach_agents(&mut runtime, &root, &["source"]);
    let claim = claim(&mut runtime, &project);
    let first = runtime.plan_playbook_evaluation(&claim).unwrap();
    let PlaybookEvaluationLaunch::Fork { plan, result, .. } = first else {
        panic!("expected fork");
    };
    assert_eq!(result["evaluation"]["sourceSessionId"], "source");
    let second = runtime.plan_playbook_evaluation(&claim).unwrap();
    assert!(
        matches!(second, PlaybookEvaluationLaunch::Delegated(value) if value["evaluation"]["sessionId"] == plan.session_id())
    );
    assert_eq!(runtime.playbook_evaluation.evaluations.len(), 1);
    let history = runtime
        .playbook_evaluation_history(json!({"projectId": project}))
        .unwrap();
    assert_eq!(history["entries"].as_array().unwrap().len(), 1);
    assert_eq!(history["entries"][0]["sessionId"], plan.session_id());
    assert_eq!(history["entries"][0]["sourceSessionId"], "source");
    assert_eq!(history["entries"][0]["model"], "gpt-6-astra");
    assert_eq!(history["entries"][0]["outcome"], "inProgress");
    let skipped = runtime
        .fail_playbook_evaluation_launch("evaluation-check")
        .unwrap();
    assert_eq!(skipped["status"], "idle");
    assert_eq!(skipped["evaluation"]["reason"], "forkUnavailable");
    assert!(runtime.playbook_evaluation.evaluations.is_empty());
    assert_eq!(
        runtime.store.playbook_evaluations()[0].outcome,
        termloop_domain::PlaybookEvaluationOutcome::Failed
    );
    assert!(matches!(
        runtime.report_steward_step_verdicts(
            claim.capability.as_ref().unwrap(),
            vec![StewardStepVerdict {
                task_id: "task-1".into(),
                verdict: PlaybookStepVerdict::Passed,
                evidence: "Unrequested fallback proof".into(),
                due_in_seconds: None,
                waiting_on: None,
            }],
            "fallback-report".into(),
            termloop_platform::current_epoch_ms()
        ),
        Err(CoreError::TrackerReportStale)
    ));
    assert!(runtime.store.playbook_step_progress().is_empty());

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn missing_task_agent_skips_without_verdict_wake_or_hot_retry() {
    {
        let (mut runtime, root, project) = pipeline_runtime();
        let claim = claim(&mut runtime, &project);
        let revision = runtime.state_revision();
        let PlaybookEvaluationLaunch::Skipped(result) =
            runtime.plan_playbook_evaluation(&claim).unwrap()
        else {
            panic!("must not delegate missing task context to Steward");
        };
        assert_eq!(result["status"], "idle");
        assert_eq!(result["evaluation"]["reason"], "noUnambiguousTaskAgent");
        assert!(result.get("step").is_none());
        assert_eq!(runtime.state_revision(), revision);
        assert!(runtime.store.playbook_evaluations().is_empty());
        assert!(runtime.store.playbook_step_progress().is_empty());
        let projection = runtime
            .playbook_runtime(json!({"projectId": project}))
            .unwrap();
        assert!(projection["processingTaskId"].is_null());
        assert_eq!(projection["evaluation"]["mode"], "waitingForTaskAgent");
        assert!(projection["evaluation"]["sessionId"].is_null());
        assert!(
            runtime
                .current_step_checks(&claim.capability.as_ref().unwrap().tracker_id)
                .is_empty()
        );
        // The skipped Task waits out its own retry. The other Task at the step
        // is independent and is claimed, and skipped, on its own.
        let other = runtime
            .claim_next_playbook_step_or_idle(
                &project,
                "other-task".into(),
                termloop_platform::current_epoch_ms(),
            )
            .unwrap();
        assert_eq!(other.result["step"]["tasks"][0]["taskId"], "task-2");
        assert!(matches!(
            runtime.plan_playbook_evaluation(&other).unwrap(),
            PlaybookEvaluationLaunch::Skipped(_)
        ));
        let next = runtime
            .claim_next_playbook_step_or_idle(
                &project,
                "no-retry".into(),
                termloop_platform::current_epoch_ms(),
            )
            .unwrap();
        assert_eq!(next.result["status"], "idle");
        assert!(next.capability.is_none());
        assert!(
            runtime
                .admit_due_steward_wakes(termloop_platform::current_epoch_ms())
                .is_empty()
        );
        attach_agents(&mut runtime, &root, &["new-source"]);
        let due = runtime.next_tracker_schedule_epoch_ms().unwrap();
        let retry = runtime
            .claim_next_playbook_step_or_idle(&project, "retry-with-agent".into(), due + 1)
            .unwrap();
        assert!(matches!(
            runtime.plan_playbook_evaluation(&retry).unwrap(),
            PlaybookEvaluationLaunch::Fork { .. }
        ));

        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn deferred_check_retries_soon_once_its_task_agent_comes_up() {
    let (mut runtime, root, project) = pipeline_runtime();
    let first = claim(&mut runtime, &project);
    assert!(matches!(
        runtime.plan_playbook_evaluation(&first).unwrap(),
        PlaybookEvaluationLaunch::Skipped(_)
    ));
    attach_agents(&mut runtime, &root, &["resumed-agent"]);
    let soon = termloop_platform::current_epoch_ms() + 20_000;
    let still_waiting = runtime
        .claim_next_playbook_step_or_idle(&project, "before-observation".into(), soon)
        .unwrap();
    assert!(still_waiting.result["step"]["tasks"][0]["taskId"] != "task-1");
    if let Some(capability) = still_waiting.capability.as_ref() {
        runtime.release_steward_routine_claim(capability);
    }
    // The resumed Agent's first observation brings the deferred check forward.
    runtime.observe_task_agent_work(
        "resumed-agent",
        None,
        observation(AgentState::Idle, 1, termloop_platform::current_epoch_ms()),
    );
    let retry = runtime
        .claim_next_playbook_step_or_idle(&project, "after-observation".into(), soon)
        .unwrap();
    assert_eq!(retry.result["step"]["tasks"][0]["taskId"], "task-1");
    assert!(matches!(
        runtime.plan_playbook_evaluation(&retry).unwrap(),
        PlaybookEvaluationLaunch::Fork { .. }
    ));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn evaluation_projection_tracks_startup_executor_and_waiting_after_failure() {
    let (mut runtime, root, project) = pipeline_runtime();
    assert!(
        runtime
            .playbook_runtime(json!({"projectId": project}))
            .unwrap()["evaluation"]
            .is_null()
    );
    let claim = claim(&mut runtime, &project);
    let read = |runtime: &CoreRuntime| {
        runtime
            .playbook_runtime(json!({"projectId": project}))
            .unwrap()["evaluation"]
            .clone()
    };
    assert_eq!(read(&runtime)["mode"], "starting");
    evaluator(&mut runtime, &claim);
    runtime.pending_agent_forks.insert("reviewer".into());
    let starting = read(&runtime);
    assert_eq!(starting["mode"], "starting");
    assert_eq!(starting["sourceSessionId"], "source");
    assert!(starting["sessionId"].is_null());
    runtime.pending_agent_forks.remove("reviewer");
    let active = read(&runtime);
    assert_eq!(active["mode"], "taskAgentFork");
    assert_eq!(active["sessionId"], "reviewer");
    assert_eq!(active["taskId"], "task-1");
    assert_eq!(
        active["routineId"],
        claim.capability.as_ref().unwrap().tracker_id
    );
    assert!(active["reason"].is_null());
    runtime
        .fail_playbook_evaluation_launch("evaluation-check")
        .unwrap();
    let waiting = read(&runtime);
    assert_eq!(waiting["mode"], "waitingForTaskAgent");
    assert_eq!(waiting["reason"], "forkUnavailable");
    assert!(waiting["sessionId"].is_null());
    assert!(waiting["sourceSessionId"].is_null());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn verdict_requires_exact_fork_read_and_advances_once_without_steward_overwrite() {
    let (mut runtime, root, project) = pipeline_runtime();
    let claim = claim(&mut runtime, &project);
    evaluator(&mut runtime, &claim);
    assert!(matches!(
        runtime.complete_playbook_evaluation(
            "reviewer-token",
            "evaluation-check",
            PlaybookStepVerdict::Passed,
            "PR 42 verified".into(),
            vec![],
            None,
            None,
            None,
            None,
        ),
        Err(CoreError::InvalidParams(reason)) if reason.contains("call playbook_evaluation_read first")
    ));
    assert!(matches!(
        runtime.read_playbook_evaluation("wrong-token"),
        Err(CoreError::CapabilityDenied)
    ));
    assert!(matches!(
        runtime.send_to_agent("reviewer-token", "steward-session", "Do something"),
        Err(CoreError::CapabilityDenied)
    ));
    let read = runtime.read_playbook_evaluation("reviewer-token").unwrap();
    assert_eq!(read["task"]["id"], "task-1");
    assert_eq!(
        read["assignment"]["step"]["finishWith"],
        "playbook_evaluation_complete"
    );
    assert_eq!(
        read["assignment"]["step"]["taskRead"]["tool"],
        "playbook_evaluation_read"
    );
    assert!(matches!(
        runtime.complete_playbook_evaluation(
            "reviewer-token",
            "other-check",
            PlaybookStepVerdict::Passed,
            "PR 42 verified".into(),
            vec![],
            None,
            None,
            None,
            None,
        ),
        Err(CoreError::InvalidParams(reason)) if reason.contains("checkId other-check is not this evaluation's check") && reason.contains("checkId evaluation-check exactly")
    ));
    assert!(matches!(
        runtime.report_steward_step_verdicts(
            claim.capability.as_ref().unwrap(),
            vec![StewardStepVerdict {
                task_id: "task-1".into(),
                verdict: PlaybookStepVerdict::Passed,
                evidence: "Unrequested Steward answer".into(),
                due_in_seconds: None,
                waiting_on: None,
            }],
            "steward-report".into(),
            termloop_platform::current_epoch_ms()
        ),
        Err(CoreError::CapabilityDenied)
    ));
    let before_completion = runtime.state_revision();
    let completed = runtime
        .complete_playbook_evaluation(
            "reviewer-token",
            "evaluation-check",
            PlaybookStepVerdict::Passed,
            "PR 42 verified".into(),
            vec![],
            None,
            None,
            None,
            None,
        )
        .unwrap();
    assert_eq!(completed["result"]["passedCount"], 1);
    assert_eq!(runtime.state_revision(), before_completion + 1);
    let history = runtime
        .playbook_evaluation_history(json!({"projectId": project}))
        .unwrap();
    assert_eq!(history["entries"][0]["outcome"], "passed");
    assert_eq!(history["entries"][0]["evidence"], "PR 42 verified");
    assert_eq!(history["entries"][0]["taskTitle"], "Task snapshot");
    assert_eq!(
        history["entries"][0]["stewardWake"],
        json!({"requested": true, "reason": "stepPassed"})
    );

    assert_eq!(runtime.store.playbook_step_progress().len(), 1);
    assert!(matches!(
        runtime.retire_playbook_evaluator_descriptor("steward-session"),
        Err(CoreError::CapabilityDenied)
    ));
    runtime
        .retire_playbook_evaluator_descriptor("reviewer")
        .unwrap();
    assert!(
        runtime
            .store
            .sessions()
            .iter()
            .any(|s| s.id == "steward-session")
    );
    assert!(matches!(
        runtime.complete_playbook_evaluation(
            "reviewer-token",
            "evaluation-check",
            PlaybookStepVerdict::Passed,
            "PR 42 verified".into(),
            vec![],
            None,
            None,
            None,
            None,
        ),
        Err(CoreError::CapabilityDenied)
    ));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn an_open_evaluation_is_reminded_once_after_a_finished_turn_only() {
    let (mut runtime, root, project) = pipeline_runtime();
    let claim = claim(&mut runtime, &project);
    evaluator(&mut runtime, &claim);
    let retried =
        |runtime: &CoreRuntime| runtime.playbook_evaluation.evaluations["evaluation-check"].retried;
    // Startup idle is not the end of a turn, and another epoch or Session is
    // never this evaluation.
    runtime.retry_open_playbook_evaluation("reviewer", 1, None);
    runtime.retry_open_playbook_evaluation(
        "reviewer",
        1,
        Some(observation(AgentState::Idle, 1, 1)),
    );
    runtime.retry_open_playbook_evaluation(
        "reviewer",
        2,
        Some(observation(AgentState::Working, 1, 1)),
    );
    runtime.retry_open_playbook_evaluation(
        "source",
        1,
        Some(observation(AgentState::Working, 1, 1)),
    );
    assert!(!retried(&runtime));

    runtime.retry_open_playbook_evaluation(
        "reviewer",
        1,
        Some(observation(AgentState::Working, 2, 2)),
    );
    assert!(retried(&runtime));
    // The evaluation stays open for its own report or expiry.
    runtime.read_playbook_evaluation("reviewer-token").unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn changing_policy_or_manually_moving_task_rejects_the_in_flight_answer() {
    for policy_change in [false, true] {
        let (mut runtime, root, project) = pipeline_runtime();
        let claim = claim(&mut runtime, &project);
        evaluator(&mut runtime, &claim);
        runtime.read_playbook_evaluation("reviewer-token").unwrap();
        if policy_change {
            // Editing the claimed step's own question retires its answer.
            edit_routine(&mut runtime, "routine-pr");
        } else {
            runtime
                .set_task_playbook_position(
                    &project,
                    "task-1",
                    2,
                    1,
                    runtime.state_revision(),
                    termloop_platform::current_epoch_ms(),
                )
                .unwrap();
        }
        assert!(matches!(
            runtime.complete_playbook_evaluation(
                "reviewer-token",
                "evaluation-check",
                PlaybookStepVerdict::Passed,
                "Old evidence".into(),
                vec![],
                None,
                None,
                None,
                None,
            ),
            Err(CoreError::TrackerReportStale)
        ));
        // The rejected fork is retired on the next sweep, not at claim expiry.
        assert_eq!(
            runtime.obsolete_playbook_evaluator_sessions().unwrap(),
            vec!["reviewer"]
        );
        assert_eq!(
            runtime.store.playbook_evaluations()[0].outcome,
            termloop_domain::PlaybookEvaluationOutcome::Interrupted
        );
        assert_eq!(
            runtime.store.playbook_evaluations()[0].evidence,
            "The check changed before its result was recorded, so the step will be checked again."
        );
        assert!(runtime.playbook_evaluation.evaluations.is_empty());
        assert!(runtime.playbook_evaluation.waiting.is_empty());
        assert!(
            runtime
                .mcp_authorizer
                .authenticate("reviewer-token")
                .is_err()
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}

fn edit_routine(runtime: &mut CoreRuntime, routine_id: &str) {
    let revision = runtime.state_revision();
    runtime
        .update_tracker_configuration(
            routine_id,
            termloop_domain::RoutineTriggerMode::OnDemand,
            routine_id.into(),
            "Answer the edited pipeline question for the focused Task.".into(),
            "Ask the reviewer.".into(),
            true,
            60,
            termloop_domain::RoutineActionHandling::Ask,
            revision,
            termloop_platform::current_epoch_ms(),
        )
        .unwrap();
}

#[test]
fn editing_another_step_advances_the_playbook_but_keeps_the_running_evaluation() {
    let (mut runtime, root, project) = pipeline_runtime();
    let claim = claim(&mut runtime, &project);
    evaluator(&mut runtime, &claim);
    runtime.read_playbook_evaluation("reviewer-token").unwrap();
    let playbook_revision = runtime
        .store
        .playbook_for_project(&project)
        .unwrap()
        .revision;

    edit_routine(&mut runtime, "routine-deploy");

    // The Playbook document shows every step's question, so a draft read
    // before the edit can no longer write the old question back.
    assert_eq!(
        runtime
            .store
            .playbook_for_project(&project)
            .unwrap()
            .revision,
        playbook_revision + 1
    );
    assert!(matches!(
        runtime.update_playbook(
            json!({
                "projectId": project,
                "activePipelineName": "Delivery",
                "milestones": [],
                "savedPipelines": [],
                "expectedPlaybookRevision": playbook_revision,
                "expectedRevision": runtime.state_revision(),
            }),
            vec![],
            termloop_platform::current_epoch_ms(),
        ),
        Err(CoreError::RevisionConflict)
    ));
    // The running check asks another step's unchanged question.
    runtime
        .complete_playbook_evaluation(
            "reviewer-token",
            "evaluation-check",
            PlaybookStepVerdict::Passed,
            "PR 42 verified".into(),
            vec![],
            None,
            None,
            None,
            None,
        )
        .unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn fork_exit_without_a_verdict_is_recorded_as_interrupted_before_claim_expiry() {
    let (mut runtime, root, project) = pipeline_runtime();
    let claim = claim(&mut runtime, &project);
    evaluator(&mut runtime, &claim);
    runtime
        .store
        .mark_session_exited(&runtime.write_authority, "reviewer")
        .unwrap();
    assert_eq!(
        runtime.obsolete_playbook_evaluator_sessions().unwrap(),
        vec!["reviewer"]
    );
    let history = runtime
        .playbook_evaluation_history(json!({"projectId": project}))
        .unwrap();
    assert_eq!(history["entries"][0]["outcome"], "interrupted");
    assert_eq!(
        history["entries"][0]["evidence"],
        "The fork agent exited before recording a result."
    );
    runtime
        .retire_playbook_evaluator_descriptor("reviewer")
        .unwrap();
    assert_eq!(runtime.store.playbook_evaluations().len(), 1);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn evaluator_parked_by_its_task_is_not_offered_for_termination() {
    let (mut runtime, root, project) = pipeline_runtime();
    let claim = claim(&mut runtime, &project);
    evaluator(&mut runtime, &claim);
    runtime
        .store
        .mark_session_exited(&runtime.write_authority, "reviewer")
        .unwrap();
    assert_eq!(
        runtime.obsolete_playbook_evaluator_sessions().unwrap(),
        vec!["reviewer"]
    );
    let runtime_epoch = runtime
        .store
        .sessions()
        .iter()
        .find(|s| s.id == "reviewer")
        .unwrap()
        .runtime_epoch;
    runtime
        .store
        .close_task_with_suspended_sessions(
            &runtime.write_authority,
            "task-1",
            &[termloop_domain::TaskArchiveTarget {
                session_id: "reviewer".into(),
                runtime_epoch,
                prior_lifecycle_state: "exited".into(),
                prior_resume_failure: None,
                was_live_agent: false,
            }],
            termloop_platform::current_epoch_ms(),
        )
        .unwrap();

    // Termination of a parked Session is refused, so the sweep must not keep
    // offering it on every wake.
    assert!(matches!(
        runtime.terminate_session(json!({"sessionId": "reviewer"})),
        Err(CoreError::SessionSuspendedByTaskArchive { .. })
    ));
    assert!(
        runtime
            .obsolete_playbook_evaluator_sessions()
            .unwrap()
            .is_empty()
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn an_evaluator_send_back_moves_the_task_and_is_kept_as_sent_back_in_history() {
    let (mut runtime, root, project) = pipeline_runtime();
    let mut playbook = runtime
        .store
        .playbook_for_project(&project)
        .unwrap()
        .clone();
    playbook.revision = 2;
    playbook.milestones[1].rewind = Some(termloop_domain::PlaybookStepRewind {
        to_milestone_id: "pr-open".into(),
        when: "A new fix pull request from the Task branch is open.".into(),
        max_times: 2,
    });
    let revision = runtime.store.revision();
    runtime
        .store
        .set_playbook_configuration(&runtime.write_authority, playbook, revision)
        .unwrap();
    let now = termloop_platform::current_epoch_ms();
    let revision = runtime.state_revision();
    runtime
        .set_task_playbook_position(&project, "task-2", 2, 2, revision, now)
        .unwrap();
    let revision = runtime.state_revision();
    runtime
        .set_task_playbook_position(&project, "task-1", 1, 2, revision, now)
        .unwrap();
    let claim = claim(&mut runtime, &project);
    evaluator(&mut runtime, &claim);
    // The report still requires the fork's own read first.
    assert!(matches!(
        runtime.complete_playbook_evaluation_rewind(
            "reviewer-token",
            "evaluation-check",
            "Fix PR #520 is open.".into(),
            vec![]
        ),
        Err(CoreError::InvalidParams(reason)) if reason.contains("call playbook_evaluation_read first")
    ));
    let read = runtime.read_playbook_evaluation("reviewer-token").unwrap();
    assert_eq!(
        read["assignment"]["step"]["rewind"]["toMilestoneId"],
        "pr-open"
    );
    let completed = runtime
        .complete_playbook_evaluation_rewind(
            "reviewer-token",
            "evaluation-check",
            "Fix PR #520 is open.".into(),
            vec![],
        )
        .unwrap();
    assert_eq!(completed["result"]["status"], "rewound");
    let history = runtime
        .playbook_evaluation_history(json!({"projectId": project}))
        .unwrap();
    assert_eq!(history["entries"][0]["outcome"], "rewound");
    assert_eq!(
        history["entries"][0]["evidence"],
        "Sent back to “pr-open completed” (1/2): Fix PR #520 is open."
    );
    assert_eq!(
        history["entries"][0]["rewoundTo"],
        json!({"milestoneId": "pr-open", "title": "pr-open completed"})
    );
    let view = runtime
        .playbook_runtime(json!({"projectId": project}))
        .unwrap();
    assert_eq!(view["steps"][0]["waitingTaskIds"], json!(["task-1"]));
    std::fs::remove_dir_all(root).unwrap();
}

fn criterion(
    text: &str,
    status: termloop_domain::PlaybookCriterionStatus,
) -> termloop_domain::PlaybookCriterionCheck {
    termloop_domain::PlaybookCriterionCheck {
        criterion: text.into(),
        status,
        evidence: "Checked on the Git host.".into(),
    }
}

#[test]
fn a_task_timeline_joins_checks_findings_and_steward_receipts_newest_first() {
    use termloop_domain::PlaybookCriterionStatus;
    let (mut runtime, root, project) = pipeline_runtime();
    let claim = claim(&mut runtime, &project);
    evaluator(&mut runtime, &claim);
    runtime.read_playbook_evaluation("reviewer-token").unwrap();
    // Unbounded findings are refused before anything is recorded.
    let too_many = vec![
        criterion("Tests pass", PlaybookCriterionStatus::Met);
        termloop_domain::PLAYBOOK_CRITERIA_MAX + 1
    ];
    assert!(matches!(
        runtime.complete_playbook_evaluation(
            "reviewer-token",
            "evaluation-check",
            PlaybookStepVerdict::Passed,
            "PR 42 verified".into(),
            too_many,
            None,
            None,
            None,
            None,
        ),
        Err(CoreError::InvalidParams(_))
    ));
    runtime
        .complete_playbook_evaluation(
            "reviewer-token",
            "evaluation-check",
            PlaybookStepVerdict::Passed,
            "PR 42 verified".into(),
            vec![
                criterion("A pull request is open", PlaybookCriterionStatus::Met),
                criterion("CI is green", PlaybookCriterionStatus::Unknown),
            ],
            None,
            None,
            None,
            None,
        )
        .unwrap();
    let history = runtime
        .playbook_evaluation_history(json!({"projectId": project}))
        .unwrap();
    assert_eq!(history["entries"][0]["criteria"][1]["status"], "unknown");

    let later = termloop_platform::current_epoch_ms() + 60_000;
    runtime
        .append_steward_action(
            "steward-session",
            &project,
            "Moved the Jira ticket to In Progress.",
            Some("task-1".into()),
            None,
            later,
        )
        .unwrap();
    runtime
        .append_steward_action(
            "steward-session",
            &project,
            "Started an Agent for another Task.",
            Some("task-2".into()),
            None,
            later + 1,
        )
        .unwrap();

    let timeline = runtime
        .playbook_task_timeline(json!({"projectId": project, "taskId": "task-1"}))
        .unwrap();
    let entries = timeline["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2, "{timeline}");
    assert_eq!(entries[0]["kind"], "steward");
    assert_eq!(
        entries[0]["steward"]["content"],
        "Moved the Jira ticket to In Progress."
    );
    assert_eq!(entries[1]["kind"], "evaluation");
    assert_eq!(
        entries[1]["evaluation"]["criteria"][0]["criterion"],
        "A pull request is open"
    );
    assert_eq!(timeline["truncated"], false);

    // A manual move is a user decision on the Task's own timeline.
    let revision = runtime.state_revision();
    runtime
        .set_task_playbook_position(&project, "task-1", 2, 1, revision, later + 2)
        .unwrap();
    let timeline = runtime
        .playbook_task_timeline(json!({"projectId": project, "taskId": "task-1"}))
        .unwrap();
    assert!(
        timeline["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["kind"] == "decision" && entry["decision"]["evaluator"] == "user")
    );

    // Days of Steward receipts still return one bounded page.
    for index in 0..crate::runtime::playbook_evaluation_history::PLAYBOOK_TASK_TIMELINE_MAX {
        runtime
            .append_steward_action(
                "steward-session",
                &project,
                &format!("Receipt {index}"),
                Some("task-1".into()),
                None,
                later + 10 + index as u64,
            )
            .unwrap();
    }
    let timeline = runtime
        .playbook_task_timeline(json!({"projectId": project, "taskId": "task-1"}))
        .unwrap();
    assert_eq!(
        timeline["entries"].as_array().unwrap().len(),
        crate::runtime::playbook_evaluation_history::PLAYBOOK_TASK_TIMELINE_MAX
    );
    assert_eq!(timeline["truncated"], true);
    assert_eq!(timeline["entries"][0]["steward"]["content"], "Receipt 99");
    assert!(matches!(
        runtime.playbook_task_timeline(json!({"projectId": project, "taskId": "missing"})),
        Err(CoreError::NotFound)
    ));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_declared_due_time_schedules_the_recheck_and_the_record_explains_the_wake() {
    let (mut runtime, root, project) = pipeline_runtime();
    let claim = claim(&mut runtime, &project);
    evaluator(&mut runtime, &claim);
    let read = runtime.read_playbook_evaluation("reviewer-token").unwrap();
    assert!(read["stepState"]["stewardRequest"].is_null());
    assert_eq!(read["stepState"]["stewardRequestCount"], 0);
    assert!(matches!(
        runtime.complete_playbook_evaluation(
            "reviewer-token",
            "evaluation-check",
            PlaybookStepVerdict::Waiting,
            "Deployed to prd; investigation not yet due.".into(),
            vec![],
            Some(termloop_domain::PLAYBOOK_DUE_IN_MAX_SECONDS + 1),
            None,
            None,
            None,
        ),
        Err(CoreError::TrackerReportInvalid)
    ));
    runtime
        .complete_playbook_evaluation(
            "reviewer-token",
            "evaluation-check",
            PlaybookStepVerdict::Waiting,
            "Deployed to prd; investigation not yet due.".into(),
            vec![],
            Some(600),
            None,
            None,
            None,
        )
        .unwrap();
    let progress = runtime
        .store
        .playbook_step_progress()
        .iter()
        .find(|answer| answer.task_id == "task-1")
        .unwrap();
    let due_at = progress.due_at_epoch_ms.expect("the due time is recorded");
    assert!(progress.next_attempt_at_epoch_ms.unwrap() <= due_at);
    let history = runtime
        .playbook_evaluation_history(json!({"projectId": project}))
        .unwrap();
    assert_eq!(
        history["entries"][0]["stewardWake"],
        // A plain wait with its due time still ahead is only recorded.
        json!({"requested": false, "reason": "unchanged"})
    );
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn a_watch_is_proposed_only_for_a_wait_core_cannot_read_itself() {
    let report = |kind: termloop_domain::PlaybookWaitingOnKind| {
        let (mut runtime, root, project) = pipeline_runtime();
        let claim = claim(&mut runtime, &project);
        evaluator(&mut runtime, &claim);
        runtime.read_playbook_evaluation("reviewer-token").unwrap();
        let result = runtime
            .complete_playbook_evaluation(
                "reviewer-token",
                "evaluation-check",
                PlaybookStepVerdict::Waiting,
                "Waiting on the release.".into(),
                vec![],
                None,
                Some(json!({"kind": kind, "reference": "42"})),
                Some(json!({
                    "id": "release-status",
                    "title": "Release status",
                    "command": "az pipelines runs show --id {ref} --query status",
                })),
                None,
            )
            .unwrap();
        std::fs::remove_dir_all(root).ok();
        result
    };
    // Core reads a pull request itself, so a watch for it is never offered.
    assert!(
        report(termloop_domain::PlaybookWaitingOnKind::PullRequest)["result"]["watchProposal"]
            .is_null()
    );
    // A wait Core cannot read still offers the user the proposed watch.
    assert!(
        report(termloop_domain::PlaybookWaitingOnKind::Other)["result"]["watchProposal"]
            .is_object()
    );
}
