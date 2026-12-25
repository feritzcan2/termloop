use super::*;
use termloop_domain::{
    PendingRoutineFinding, PlaybookCheck, PlaybookCheckContent, PlaybookConfiguration,
    PlaybookGateKind, PlaybookMilestone, PlaybookPipeline, PlaybookStepProgress,
    PlaybookStepVerdict, RoutineActionHandling, RoutineTriggerMode, StewardAgentId,
    StewardConfiguration, TrackerConfiguration,
};

fn temp_store(label: &str) -> (std::path::PathBuf, Store) {
    let path = std::env::temp_dir().join(format!(
        "termloop-store-playbook-{label}-{}-{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let store = Store::open(&path).unwrap();
    (path, store)
}

fn project(id: &str) -> ProjectRecord {
    ProjectRecord {
        id: id.into(),
        name: id.into(),
        folder_path: format!("/tmp/{id}"),
    }
}

fn disabled_steward(project_id: &str) -> StewardConfiguration {
    StewardConfiguration {
        playbook_evaluator: Default::default(),
        auto_compaction: Default::default(),
        project_id: project_id.into(),
        agent_id: StewardAgentId::Codex,
        model: "gpt-5.6-luna".into(),
        permission: "bypassPermissions".into(),
        reasoning: "medium".into(),
        enabled: false,
        system_prompt: String::new(),
        executor_session_id: None,
        generation: 1,
        updated_at_epoch_ms: 1,
        always_approved_actions: Vec::new(),
    }
}

/// The on-demand Routine a pipeline step checks with. A step may only name a
/// Routine that exists in the same Project.
fn step_routine(project_id: &str, id: &str) -> TrackerConfiguration {
    TrackerConfiguration {
        id: id.into(),
        project_id: project_id.into(),
        trigger_mode: RoutineTriggerMode::OnDemand,
        name: "PR checker".into(),
        prompt: "Look at the Task's pull request and report whether it is approved.".into(),
        steward_instructions: String::new(),
        enabled: true,
        schedule_interval_seconds: 300,
        generation: 1,
        context_markdown: String::new(),
        context_revision: 1,
        recent_source_keys: vec![],
        related_task_ids: vec![],
        action_handling: RoutineActionHandling::Off,
        pending_routine_findings: vec![],
        last_check_started_at_epoch_ms: None,
        last_attempt_at_epoch_ms: None,
        last_successful_report_at_epoch_ms: None,
        updated_at_epoch_ms: 1,
    }
}

fn playbook(project_id: &str, revision: u64) -> PlaybookConfiguration {
    PlaybookConfiguration {
        project_id: project_id.into(),
        revision,
        active_pipeline_name: "Ship to production".into(),
        saved_pipelines: Vec::new(),
        active_hours: None,
        milestones: vec![PlaybookMilestone {
            id: "pr-approved".into(),
            title: "PR approved".into(),
            gate: PlaybookGateKind::Human,
            routine_id: "routine-pr".into(),
            retry_delay_seconds: 600,
            approver: Some("ferit".into()),
            deterministic_check: None,
            agent_report: Default::default(),
            rewind: None,
            restart_on_new_pull_request: false,
            keep_watching: false,
            evaluator_models: None,
            team_agent_id: None,
            fixer_team_agent_id: None,
            fixer_job: None,
            active_hours: None,
            steward_delivery: Default::default(),
            on_enter: None,
            check_id: None,
            on_yes: Default::default(),
            on_no: Default::default(),
            on_yes_actions: Vec::new(),
            on_no_actions: Vec::new(),
            trials: Vec::new(),
        }],
        updated_at_epoch_ms: 1,
        watches: Vec::new(),
        max_step_entries: None,
        change_path: None,
        independent_lines: None,
    }
}

#[test]
fn atomic_playbook_apply_creates_capacity_checks_and_document_in_one_revision() {
    let (path, mut store) = temp_store("atomic-apply");
    let authority = issue_core_write_authority_for_composition();
    store
        .insert_project(&authority, project("project-a"))
        .unwrap();
    let revision = store.revision();
    store
        .set_steward_configuration(&authority, disabled_steward("project-a"), revision)
        .unwrap();
    let mut enabled_steward = disabled_steward("project-a");
    enabled_steward.enabled = true;
    enabled_steward.generation = 2;
    enabled_steward.updated_at_epoch_ms = 2;
    let before = store.revision();
    let applied = store
        .apply_playbook(
            &authority,
            PlaybookApply {
                configuration: playbook("project-a", 1),
                steward_configuration: Some(enabled_steward),
                upsert_routines: vec![step_routine("project-a", "routine-pr")],
                delete_routine_ids: Vec::new(),
                progress_updates: Vec::new(),
                progress_inserts: Vec::new(),
                route_updates: Vec::new(),
                progress_removals: Vec::new(),
            },
            before,
        )
        .unwrap();
    assert_eq!(applied.revision, 1);
    assert_eq!(store.revision(), before + 1);
    assert_eq!(store.tracker_configurations().len(), 1);
    assert_eq!(store.playbook_configurations().len(), 1);
    assert!(store.steward_configurations()[0].enabled);
    assert_eq!(store.steward_configurations()[0].generation, 2);

    drop(store);
    let reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.tracker_configurations().len(), 1);
    assert_eq!(reopened.playbook_configurations().len(), 1);
    assert!(reopened.steward_configurations()[0].enabled);
    let _ = std::fs::remove_file(path);
}

#[test]
fn atomic_playbook_apply_rolls_back_the_entire_invalid_replacement() {
    let (path, mut store) = temp_store("atomic-rollback");
    let authority = issue_core_write_authority_for_composition();
    store
        .insert_project(&authority, project("project-a"))
        .unwrap();
    let revision = store.revision();
    store
        .set_steward_configuration(&authority, disabled_steward("project-a"), revision)
        .unwrap();
    let before = store.revision();
    let mut routine = step_routine("project-a", "routine-pr");
    routine.project_id = "project-b".into();
    let mut enabled_steward = disabled_steward("project-a");
    enabled_steward.enabled = true;
    enabled_steward.generation = 2;
    assert!(matches!(
        store.apply_playbook(
            &authority,
            PlaybookApply {
                configuration: playbook("project-a", 1),
                steward_configuration: Some(enabled_steward),
                upsert_routines: vec![routine],
                delete_routine_ids: Vec::new(),
                progress_updates: Vec::new(),
                progress_inserts: Vec::new(),
                route_updates: Vec::new(),
                progress_removals: Vec::new(),
            },
            before,
        ),
        Err(StoreError::ConstraintViolation)
    ));
    assert_eq!(store.revision(), before);
    assert!(store.tracker_configurations().is_empty());
    assert!(store.playbook_configurations().is_empty());
    assert!(!store.steward_configurations()[0].enabled);
    assert_eq!(store.steward_configurations()[0].generation, 1);
    let _ = std::fs::remove_file(path);
}

#[test]
fn playbook_is_one_replaceable_document_per_project_and_survives_reopen() {
    let (path, mut store) = temp_store("replace");
    let authority = issue_core_write_authority_for_composition();
    store
        .insert_project(&authority, project("project-a"))
        .unwrap();
    let revision = store.revision();
    store
        .set_tracker_configuration(
            &authority,
            step_routine("project-a", "routine-pr"),
            revision,
        )
        .unwrap();

    let revision = store.revision();
    store
        .set_playbook_configuration(&authority, playbook("project-a", 1), revision)
        .unwrap();
    assert_eq!(store.playbook_configurations().len(), 1);

    // Replacing keeps one document per Project.
    let mut replacement = playbook("project-a", 2);
    replacement.milestones[0].title = "Is the PR approved?".into();
    let revision = store.revision();
    store
        .set_playbook_configuration(&authority, replacement.clone(), revision)
        .unwrap();
    assert_eq!(store.playbook_configurations().len(), 1);
    assert_eq!(store.playbook_configurations()[0], replacement);

    drop(store);
    let store = Store::open(&path).unwrap();
    assert_eq!(store.playbook_configurations().len(), 1);
    assert_eq!(
        store.playbook_configurations()[0].milestones[0].title,
        "Is the PR approved?"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn playbook_write_requires_current_revision_valid_document_and_known_project() {
    let (path, mut store) = temp_store("guards");
    let authority = issue_core_write_authority_for_composition();
    store
        .insert_project(&authority, project("project-a"))
        .unwrap();
    let revision = store.revision();
    store
        .set_tracker_configuration(
            &authority,
            step_routine("project-a", "routine-pr"),
            revision,
        )
        .unwrap();

    let stale = store.revision().wrapping_add(7);
    assert!(matches!(
        store.set_playbook_configuration(&authority, playbook("project-a", 1), stale),
        Err(StoreError::RevisionConflict)
    ));

    let revision = store.revision();
    assert!(matches!(
        store.set_playbook_configuration(&authority, playbook("project-missing", 1), revision),
        Err(StoreError::ConstraintViolation)
    ));

    let mut invalid = playbook("project-a", 1);
    invalid.milestones[0].id = "not a slug".into();
    let revision = store.revision();
    assert!(matches!(
        store.set_playbook_configuration(&authority, invalid, revision),
        Err(StoreError::ConstraintViolation)
    ));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn project_delete_removes_its_playbook() {
    let (path, mut store) = temp_store("cascade");
    let authority = issue_core_write_authority_for_composition();
    store
        .insert_project(&authority, project("project-a"))
        .unwrap();
    let revision = store.revision();
    store
        .set_tracker_configuration(
            &authority,
            step_routine("project-a", "routine-pr"),
            revision,
        )
        .unwrap();
    let revision = store.revision();
    store
        .set_playbook_configuration(&authority, playbook("project-a", 1), revision)
        .unwrap();
    store
        .delete_project_and_related_records(&authority, "project-a")
        .unwrap();
    assert!(store.playbook_configurations().is_empty());
    let _ = std::fs::remove_file(&path);
}

#[test]
fn steward_brief_update_is_document_cas_replace_only() {
    let (path, mut store) = temp_store("brief");
    let authority = issue_core_write_authority_for_composition();
    store
        .insert_project(&authority, project("project-a"))
        .unwrap();
    let revision = store.revision();
    store
        .set_tracker_configuration(
            &authority,
            step_routine("project-a", "routine-pr"),
            revision,
        )
        .unwrap();
    store
        .insert_task(
            &authority,
            TaskRecord {
                id: "task-1".into(),
                project_id: "project-a".into(),
                title: "Task".into(),
                brief: None,
                developer_notes: vec![],
                status: TaskStatus::Open,
                archived_at_epoch_ms: None,
                branch: None,
                worktree: None,
                worktree_generation: 0,
                steward_brief_markdown: String::new(),
                steward_brief_revision: 1,
                rank: 0,
                created_at_epoch_ms: 1,
                updated_at_epoch_ms: 1,
            },
        )
        .unwrap();

    assert!(matches!(
        store.update_task_steward_brief(&authority, "task-1", "Observed: ...".into(), 9, 5),
        Err(StoreError::RevisionConflict)
    ));
    assert!(matches!(
        store.update_task_steward_brief(&authority, "task-missing", "x".into(), 1, 5),
        Err(StoreError::NotFound)
    ));

    let updated = store
        .update_task_steward_brief(&authority, "task-1", "Observed: tests green.".into(), 1, 5)
        .unwrap();
    assert_eq!(updated.steward_brief_revision, 2);
    assert_eq!(updated.steward_brief_markdown, "Observed: tests green.");

    // An identical value is a no-op that keeps the revision.
    let unchanged = store
        .update_task_steward_brief(&authority, "task-1", "Observed: tests green.".into(), 2, 6)
        .unwrap();
    assert_eq!(unchanged.steward_brief_revision, 2);

    assert!(matches!(
        store.update_task_steward_brief(&authority, "task-1", "   ".into(), 2, 7),
        Err(StoreError::ConstraintViolation)
    ));
    assert!(matches!(
        store.update_task_steward_brief(
            &authority,
            "task-1",
            "x".repeat(termloop_domain::TASK_STEWARD_BRIEF_MAX_BYTES + 1),
            2,
            7,
        ),
        Err(StoreError::ConstraintViolation)
    ));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn schema_31_migration_defaults_playbooks_and_task_steward_briefs() {
    let path = std::env::temp_dir().join(format!(
        "termloop-store-playbook-migration-{}-{}.json",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    std::fs::write(
        &path,
        serde_json::to_vec(&json!({
            "schema_version": 31,
            "revision": 2,
            "projects": [{"id":"project-1","name":"Demo","folder_path":"/tmp/demo"}],
            "tasks": [{
                "id": "task-1",
                "project_id": "project-1",
                "title": "Task",
                "brief": null,
                "status": "open",
                "archived_at_epoch_ms": null,
                "branch": null,
                "worktree": null,
                "worktree_generation": 0,
                "rank": 0,
                "created_at_epoch_ms": 1,
                "updated_at_epoch_ms": 1
            }],
            "sessions": []
        }))
        .unwrap(),
    )
    .unwrap();

    let store = Store::open(&path).unwrap();
    assert!(store.playbook_configurations().is_empty());
    assert_eq!(store.tasks()[0].steward_brief_markdown, "");
    assert_eq!(store.tasks()[0].steward_brief_revision, 1);
    let persisted: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(persisted["schema_version"], CURRENT_SCHEMA_VERSION);
    let _ = std::fs::remove_file(path);
}

#[test]
fn playbook_step_must_name_a_routine_in_its_own_project() {
    let (path, mut store) = temp_store("step-routine");
    let authority = issue_core_write_authority_for_composition();
    store
        .insert_project(&authority, project("project-a"))
        .unwrap();
    let revision = store.revision();
    store
        .set_tracker_configuration(
            &authority,
            step_routine("project-a", "routine-pr"),
            revision,
        )
        .unwrap();

    // A step pointing at a Routine that does not exist could never be decided.
    let mut unknown_routine = playbook("project-a", 1);
    unknown_routine.milestones[0].routine_id = "routine-missing".into();
    let revision = store.revision();
    assert!(matches!(
        store.set_playbook_configuration(&authority, unknown_routine, revision),
        Err(StoreError::ConstraintViolation)
    ));

    // Neither may it borrow another Project's Routine.
    store
        .insert_project(&authority, project("project-b"))
        .unwrap();
    let mut cross_project = playbook("project-b", 1);
    cross_project.milestones[0].routine_id = "routine-pr".into();
    let revision = store.revision();
    assert!(matches!(
        store.set_playbook_configuration(&authority, cross_project, revision),
        Err(StoreError::ConstraintViolation)
    ));

    let revision = store.revision();
    store
        .set_playbook_configuration(&authority, playbook("project-a", 1), revision)
        .unwrap();

    // A Routine owned by a Playbook cannot be deleted out from under the step.
    // The Playbook replacement command is the sole lifecycle owner.
    let revision = store.revision();
    assert!(matches!(
        store.delete_tracker_configuration(&authority, "routine-pr", revision),
        Err(StoreError::ConstraintViolation)
    ));
    assert_eq!(store.playbook_configurations()[0].milestones.len(), 1);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn on_demand_routines_are_current_state_like_scheduled_ones() {
    let (path, mut store) = temp_store("on-demand");
    let authority = issue_core_write_authority_for_composition();
    store
        .insert_project(&authority, project("project-a"))
        .unwrap();
    let revision = store.revision();
    store
        .set_tracker_configuration(
            &authority,
            step_routine("project-a", "routine-pr"),
            revision,
        )
        .unwrap();
    assert_eq!(
        store.tracker_configurations()[0].trigger_mode,
        RoutineTriggerMode::OnDemand
    );

    drop(store);
    let store = Store::open(&path).unwrap();
    assert_eq!(
        store.tracker_configurations()[0].trigger_mode,
        RoutineTriggerMode::OnDemand
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn step_verdict_and_waiting_finding_commit_atomically() {
    let (path, mut store) = temp_store("step-finding-atomic");
    let authority = issue_core_write_authority_for_composition();
    store
        .insert_project(&authority, project("project-a"))
        .unwrap();
    let revision = store.revision();
    store
        .set_tracker_configuration(
            &authority,
            step_routine("project-a", "routine-pr"),
            revision,
        )
        .unwrap();
    let revision = store.revision();
    store
        .set_playbook_configuration(&authority, playbook("project-a", 1), revision)
        .unwrap();
    store
        .insert_task(
            &authority,
            TaskRecord {
                id: "task-1".into(),
                project_id: "project-a".into(),
                title: "Task".into(),
                brief: None,
                developer_notes: vec![],
                status: TaskStatus::Open,
                archived_at_epoch_ms: None,
                branch: None,
                worktree: None,
                worktree_generation: 0,
                steward_brief_markdown: String::new(),
                steward_brief_revision: 1,
                rank: 0,
                created_at_epoch_ms: 1,
                updated_at_epoch_ms: 1,
            },
        )
        .unwrap();

    let answer = PlaybookStepProgress {
        reviewed_head_oid: None,
        hand_decision: None,
        reading_only: false,
        task_id: "task-1".into(),
        milestone_id: "pr-approved".into(),
        routine_id: "routine-pr".into(),
        verdict: PlaybookStepVerdict::Waiting,
        evidence: "No approval is visible.".into(),
        decided_at_epoch_ms: 2,
        next_attempt_at_epoch_ms: Some(602_000),
        evaluator: termloop_domain::PlaybookStepEvaluator::Routine,
        deterministic_fallback: None,
        rewind_count: 0,
        pull_request_number: None,
        due_at_epoch_ms: None,
        steward_request: None,
        steward_request_count: 0,
        on_enter_sent_at_epoch_ms: None,
        backoff_delay_ms: None,
        waiting_on: None,
        waiting_since_epoch_ms: None,
        answered_for: None,
        technical_error: None,
    };
    let mut routine = store.tracker_configurations()[0].clone();
    routine.action_handling = RoutineActionHandling::Ask;
    routine.recent_source_keys = vec!["ciPr:step-waiting:digest".into()];
    routine.pending_routine_findings = vec![PendingRoutineFinding {
        id: "finding-1".into(),
        source_key: "ciPr:step-waiting:digest".into(),
        routine_generation: routine.generation,
        summary: "Task is waiting at PR approved.".into(),
        evidence: answer.evidence.clone(),
        source_references: vec![],
        related_task_ids: vec!["task-1".into()],
        created_at_epoch_ms: 2,
    }];
    routine.updated_at_epoch_ms = 2;
    let mut receipt = super::playbook_evaluation::evaluation("atomic-check", 1);
    store
        .start_playbook_evaluation(&authority, receipt.clone())
        .unwrap();
    receipt.outcome = termloop_domain::PlaybookEvaluationOutcome::Waiting;
    receipt.evidence = answer.evidence.clone();
    receipt.finished_at_epoch_ms = Some(answer.decided_at_epoch_ms);
    let revision = store.revision();
    store
        .record_playbook_step_progress_with_routine(
            &authority,
            "project-a",
            vec![answer.clone()],
            routine.clone(),
            Some(receipt.clone()),
            None,
            Vec::new(),
            revision,
        )
        .unwrap();
    assert_eq!(store.revision(), revision + 1);
    assert_eq!(
        store.playbook_step_progress(),
        std::slice::from_ref(&answer)
    );
    assert_eq!(store.tracker_configurations()[0], routine);
    assert_eq!(store.playbook_evaluations(), std::slice::from_ref(&receipt));

    let before_revision = store.revision();
    let before_progress = store.playbook_step_progress().to_vec();
    let before_routine = store.tracker_configurations()[0].clone();
    let mut mismatched = before_routine.clone();
    mismatched.id = "routine-missing".into();
    assert!(matches!(
        store.record_playbook_step_progress_with_routine(
            &authority,
            "project-a",
            vec![PlaybookStepProgress {
                evidence: "Changed evidence must not land alone.".into(),
                ..answer
            }],
            mismatched,
            None,
            None,
            Vec::new(),
            before_revision,
        ),
        Err(StoreError::NotFound | StoreError::ConstraintViolation)
    ));
    assert_eq!(store.revision(), before_revision);
    assert_eq!(store.playbook_step_progress(), before_progress);
    assert_eq!(store.tracker_configurations()[0], before_routine);
    assert_eq!(store.playbook_evaluations(), &[receipt]);

    store
        .set_task_status(&authority, "task-1", TaskStatus::Closed, 3)
        .unwrap();
    assert!(
        store.tracker_configurations()[0]
            .pending_routine_findings
            .is_empty()
    );
    store.delete_task(&authority, "task-1").unwrap();
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_pipeline_the_project_kept_still_holds_its_routines() {
    let (path, mut store) = temp_store("kept-pipeline");
    let authority = issue_core_write_authority_for_composition();
    store
        .insert_project(&authority, project("project-a"))
        .unwrap();
    let revision = store.revision();
    store
        .set_tracker_configuration(
            &authority,
            step_routine("project-a", "routine-pr"),
            revision,
        )
        .unwrap();

    // A pipeline the Project is not walking is still part of the document, so
    // its questions must name Routines that exist here too.
    let mut dangling = playbook("project-a", 1);
    dangling.saved_pipelines = vec![PlaybookPipeline {
        name: "Code review".into(),
        milestones: vec![PlaybookMilestone {
            routine_id: "routine-missing".into(),
            ..dangling.milestones[0].clone()
        }],
    }];
    let revision = store.revision();
    assert!(matches!(
        store.set_playbook_configuration(&authority, dangling, revision),
        Err(StoreError::ConstraintViolation)
    ));

    let mut kept = playbook("project-a", 1);
    kept.saved_pipelines = vec![PlaybookPipeline {
        name: "Code review".into(),
        milestones: vec![kept.milestones[0].clone()],
    }];
    let revision = store.revision();
    store
        .set_playbook_configuration(&authority, kept, revision)
        .unwrap();

    // A kept pipeline owns its check just as strongly as the active pipeline.
    let mut active_only = store.playbook_configurations()[0].clone();
    active_only.revision = 2;
    active_only.milestones = Vec::new();
    let revision = store.revision();
    store
        .set_playbook_configuration(&authority, active_only, revision)
        .unwrap();
    let revision = store.revision();
    assert!(matches!(
        store.delete_tracker_configuration(&authority, "routine-pr", revision),
        Err(StoreError::ConstraintViolation)
    ));
    assert_eq!(
        store.playbook_configurations()[0].saved_pipelines[0]
            .milestones
            .len(),
        1
    );

    drop(store);
    std::fs::remove_dir_all(path).ok();
}

fn task(id: &str, project_id: &str) -> TaskRecord {
    TaskRecord {
        id: id.into(),
        project_id: project_id.into(),
        title: id.into(),
        brief: None,
        developer_notes: vec![],
        status: TaskStatus::Open,
        archived_at_epoch_ms: None,
        branch: None,
        worktree: None,
        worktree_generation: 0,
        steward_brief_markdown: String::new(),
        steward_brief_revision: 1,
        rank: 0,
        created_at_epoch_ms: 1,
        updated_at_epoch_ms: 1,
    }
}

pub(super) fn answer(task_id: &str, verdict: PlaybookStepVerdict) -> PlaybookStepProgress {
    PlaybookStepProgress {
        reviewed_head_oid: None,
        hand_decision: None,
        reading_only: false,
        task_id: task_id.into(),
        milestone_id: "pr-approved".into(),
        routine_id: "routine-pr".into(),
        verdict,
        evidence: "Approval visible on the open PR.".into(),
        decided_at_epoch_ms: 10,
        next_attempt_at_epoch_ms: match verdict {
            PlaybookStepVerdict::Passed => None,
            PlaybookStepVerdict::Waiting | PlaybookStepVerdict::Blocked => Some(610),
        },
        evaluator: termloop_domain::PlaybookStepEvaluator::Routine,
        deterministic_fallback: None,
        rewind_count: 0,
        pull_request_number: None,
        due_at_epoch_ms: None,
        steward_request: None,
        steward_request_count: 0,
        on_enter_sent_at_epoch_ms: None,
        backoff_delay_ms: None,
        waiting_on: None,
        waiting_since_epoch_ms: None,
        answered_for: None,
        technical_error: None,
    }
}

/// Sets up a Project with a step Routine, one Playbook, and one Task.
pub(super) fn project_with_pipeline(
    label: &str,
) -> (std::path::PathBuf, Store, CoreWriteAuthority) {
    let (path, mut store) = temp_store(label);
    let authority = issue_core_write_authority_for_composition();
    store
        .insert_project(&authority, project("project-a"))
        .unwrap();
    let revision = store.revision();
    store
        .set_tracker_configuration(
            &authority,
            step_routine("project-a", "routine-pr"),
            revision,
        )
        .unwrap();
    store
        .insert_task(&authority, task("task-1", "project-a"))
        .unwrap();
    let revision = store.revision();
    store
        .set_playbook_configuration(&authority, playbook("project-a", 1), revision)
        .unwrap();
    (path, store, authority)
}

#[test]
fn a_step_verdict_is_current_state_that_a_later_run_replaces() {
    let (path, mut store, authority) = project_with_pipeline("verdicts");

    // A whole step's answers land together, and a later run replaces rather
    // than appends: one Task has one current answer per question.
    let revision = store.revision();
    store
        .record_playbook_step_progress(
            &authority,
            "project-a",
            vec![answer("task-1", PlaybookStepVerdict::Waiting)],
            revision,
        )
        .unwrap();
    assert_eq!(store.playbook_step_progress().len(), 1);
    let revision = store.revision();
    store
        .record_playbook_step_progress(
            &authority,
            "project-a",
            vec![answer("task-1", PlaybookStepVerdict::Passed)],
            revision,
        )
        .unwrap();
    assert_eq!(store.playbook_step_progress().len(), 1);
    assert_eq!(
        store.playbook_step_progress()[0].verdict,
        PlaybookStepVerdict::Passed
    );

    // The same batch twice is a no-op that does not move the revision.
    let revision = store.revision();
    store
        .record_playbook_step_progress(
            &authority,
            "project-a",
            vec![answer("task-1", PlaybookStepVerdict::Passed)],
            revision,
        )
        .unwrap();
    assert_eq!(store.revision(), revision);

    // A verdict survives a reopen; it is durable current state, not runtime.
    drop(store);
    let mut store = Store::open(&path).unwrap();
    assert_eq!(store.playbook_step_progress().len(), 1);

    // A deleted Task asks nothing, so its answers go with it.
    store.delete_task(&authority, "task-1").unwrap();
    assert!(store.playbook_step_progress().is_empty());
    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_verdict_keeps_the_head_commit_it_was_given_for_and_omits_an_unknown_one() {
    let (path, mut store, authority) = project_with_pipeline("reviewed-head");
    let revision = store.revision();
    store
        .record_playbook_step_progress(
            &authority,
            "project-a",
            vec![answer("task-1", PlaybookStepVerdict::Passed)],
            revision,
        )
        .unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("reviewedHeadOid"));

    let mut invalid = answer("task-1", PlaybookStepVerdict::Waiting);
    invalid.reviewed_head_oid = Some("HEAD".into());
    let revision = store.revision();
    assert!(matches!(
        store.record_playbook_step_progress(&authority, "project-a", vec![invalid], revision),
        Err(StoreError::ConstraintViolation)
    ));
    let mut reviewed = answer("task-1", PlaybookStepVerdict::Passed);
    reviewed.reviewed_head_oid = Some("0123456789abcdef0123456789abcdef01234567".into());
    store
        .record_playbook_step_progress(&authority, "project-a", vec![reviewed.clone()], revision)
        .unwrap();
    drop(store);
    let store = Store::open(&path).unwrap();
    assert_eq!(store.playbook_step_progress(), [reviewed]);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn deterministic_checks_and_answer_provenance_survive_reopen() {
    let (path, mut store) = temp_store("deterministic");
    let authority = issue_core_write_authority_for_composition();
    store
        .insert_project(&authority, project("project-a"))
        .unwrap();
    let revision = store.revision();
    store
        .set_tracker_configuration(
            &authority,
            step_routine("project-a", "routine-pr"),
            revision,
        )
        .unwrap();
    store
        .insert_task(&authority, task("task-1", "project-a"))
        .unwrap();
    let mut document = playbook("project-a", 1);
    document.milestones[0].gate = PlaybookGateKind::Automatic;
    document.milestones[0].approver = None;
    document.milestones[0].deterministic_check =
        Some(termloop_domain::PlaybookDeterministicCheck {
            kind: termloop_domain::PlaybookDeterministicCheckKind::PullRequestMerged,
            base_branch: Some("develop".into()),
        });
    let revision = store.revision();
    store
        .set_playbook_configuration(&authority, document.clone(), revision)
        .unwrap();
    let mut deterministic = answer("task-1", PlaybookStepVerdict::Passed);
    deterministic.evaluator = termloop_domain::PlaybookStepEvaluator::Deterministic;
    let revision = store.revision();
    store
        .record_playbook_step_progress(
            &authority,
            "project-a",
            vec![deterministic.clone()],
            revision,
        )
        .unwrap();

    drop(store);
    let mut store = Store::open(&path).unwrap();
    assert_eq!(
        store.playbook_for_project("project-a").unwrap().milestones,
        document.milestones
    );
    assert_eq!(store.playbook_step_progress(), &[deterministic]);

    // A Routine answer keeps the reason the deterministic read could not
    // decide.
    let mut fallback = answer("task-1", PlaybookStepVerdict::Waiting);
    fallback.deterministic_fallback =
        Some(termloop_domain::PlaybookDeterministicFallback::MultipleMatches);
    let revision = store.revision();
    store
        .record_playbook_step_progress(&authority, "project-a", vec![fallback.clone()], revision)
        .unwrap();
    drop(store);
    let store = Store::open(&path).unwrap();
    assert_eq!(store.playbook_step_progress(), &[fallback]);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn one_tasks_pipeline_answers_are_replaced_atomically() {
    let (path, mut store, authority) = project_with_pipeline("task-position");
    store
        .insert_task(&authority, task("task-2", "project-a"))
        .unwrap();
    let revision = store.revision();
    store
        .record_playbook_step_progress(
            &authority,
            "project-a",
            vec![
                answer("task-1", PlaybookStepVerdict::Waiting),
                answer("task-2", PlaybookStepVerdict::Passed),
            ],
            revision,
        )
        .unwrap();

    let replacement = answer("task-1", PlaybookStepVerdict::Passed);
    let revision = store.revision();
    store
        .replace_task_playbook_progress(
            &authority,
            "project-a",
            "task-1",
            vec![replacement.clone()],
            revision,
        )
        .unwrap();
    assert!(store.playbook_step_progress().contains(&replacement));
    assert!(
        store
            .playbook_step_progress()
            .iter()
            .any(|entry| entry.task_id == "task-2")
    );

    let revision = store.revision();
    store
        .replace_task_playbook_progress(&authority, "project-a", "task-1", Vec::new(), revision)
        .unwrap();
    assert!(
        store
            .playbook_step_progress()
            .iter()
            .all(|entry| entry.task_id != "task-1")
    );
    assert!(
        store
            .playbook_step_progress()
            .iter()
            .any(|entry| entry.task_id == "task-2")
    );

    let stale = store.revision().saturating_sub(1);
    assert!(matches!(
        store.replace_task_playbook_progress(
            &authority,
            "project-a",
            "task-1",
            vec![answer("task-1", PlaybookStepVerdict::Passed)],
            stale,
        ),
        Err(StoreError::RevisionConflict)
    ));
    let revision = store.revision();
    assert!(matches!(
        store.replace_task_playbook_progress(
            &authority,
            "project-a",
            "task-1",
            vec![answer("task-2", PlaybookStepVerdict::Passed)],
            revision,
        ),
        Err(StoreError::ConstraintViolation)
    ));

    let _ = std::fs::remove_file(path);
}

fn manual_move(task_id: &str, from: u32, to: u32, at: u64) -> termloop_domain::PlaybookManualMove {
    termloop_domain::PlaybookManualMove {
        task_id: task_id.into(),
        decision: termloop_domain::PlaybookHandDecision {
            actor: termloop_domain::PlaybookDecisionActor::Device {
                device_id: "0123456789abcdef0123456789abcdef".into(),
                device_name: "Ayşe".into(),
            },
            reason: Some("Checked by hand.".into()),
        },
        from_passed_milestone_count: from,
        to_passed_milestone_count: to,
        playbook_revision: 1,
        moved_at_epoch_ms: at,
    }
}

#[test]
fn a_tasks_last_manual_move_is_current_state_and_goes_with_the_task() {
    let (path, mut store, authority) = project_with_pipeline("manual-move");
    store
        .insert_task(&authority, task("task-2", "project-a"))
        .unwrap();
    let before = std::fs::read_to_string(&path).unwrap();
    // State without any record serialises without the field.
    assert!(!before.contains("playbook_manual_moves"));

    let revision = store.revision();
    let passed = answer("task-1", PlaybookStepVerdict::Passed);
    store
        .set_task_playbook_position_by_hand(
            &authority,
            "project-a",
            "task-1",
            vec![passed.clone()],
            manual_move("task-1", 0, 1, 10),
            None,
            revision,
        )
        .unwrap();
    assert_eq!(
        store.playbook_step_progress(),
        std::slice::from_ref(&passed)
    );
    assert_eq!(
        store.playbook_manual_move("task-1"),
        Some(&manual_move("task-1", 0, 1, 10))
    );

    // Re-setting the same position changes no answer but still records it,
    // replacing the earlier record rather than adding one.
    let revision = store.revision();
    store
        .set_task_playbook_position_by_hand(
            &authority,
            "project-a",
            "task-1",
            vec![passed.clone()],
            manual_move("task-1", 1, 1, 20),
            None,
            revision,
        )
        .unwrap();
    assert!(store.revision() > revision);
    assert_eq!(
        store.playbook_manual_moves(),
        &[manual_move("task-1", 1, 1, 20)]
    );

    // A stale revision and a record for another Task change nothing.
    let stale = store.revision().saturating_sub(1);
    assert!(matches!(
        store.set_task_playbook_position_by_hand(
            &authority,
            "project-a",
            "task-1",
            Vec::new(),
            manual_move("task-1", 1, 0, 30),
            None,
            stale,
        ),
        Err(StoreError::RevisionConflict)
    ));
    let revision = store.revision();
    assert!(matches!(
        store.set_task_playbook_position_by_hand(
            &authority,
            "project-a",
            "task-1",
            Vec::new(),
            manual_move("task-2", 1, 0, 30),
            None,
            revision,
        ),
        Err(StoreError::ConstraintViolation)
    ));
    assert_eq!(
        store.playbook_manual_moves(),
        &[manual_move("task-1", 1, 1, 20)]
    );

    store
        .set_task_playbook_position_by_hand(
            &authority,
            "project-a",
            "task-2",
            Vec::new(),
            manual_move("task-2", 1, 0, 40),
            None,
            revision,
        )
        .unwrap();

    // Both survive a restart.
    drop(store);
    let mut store = Store::open(&path).unwrap();
    assert_eq!(
        store.playbook_manual_moves(),
        &[
            manual_move("task-1", 1, 1, 20),
            manual_move("task-2", 1, 0, 40)
        ]
    );

    // Deleting a Task removes its record; deleting the Project removes the
    // rest, and the file again carries no field.
    store.delete_task(&authority, "task-2").unwrap();
    assert_eq!(
        store.playbook_manual_moves(),
        &[manual_move("task-1", 1, 1, 20)]
    );
    store
        .delete_project_and_related_records(&authority, "project-a")
        .unwrap();
    assert!(store.playbook_manual_moves().is_empty());
    assert!(
        !std::fs::read_to_string(&path)
            .unwrap()
            .contains("playbook_manual_moves")
    );
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_verdict_must_answer_a_question_this_project_is_asking() {
    let (path, mut store, authority) = project_with_pipeline("verdict-guards");

    let stale = store.revision().wrapping_add(3);
    assert!(matches!(
        store.record_playbook_step_progress(
            &authority,
            "project-a",
            vec![answer("task-1", PlaybookStepVerdict::Passed)],
            stale,
        ),
        Err(StoreError::RevisionConflict)
    ));

    // A question the active pipeline does not ask.
    let mut foreign = answer("task-1", PlaybookStepVerdict::Passed);
    foreign.milestone_id = "somewhere-else".into();
    let revision = store.revision();
    assert!(matches!(
        store.record_playbook_step_progress(&authority, "project-a", vec![foreign], revision),
        Err(StoreError::ConstraintViolation)
    ));

    // A Task that is not this Project's.
    let mut other_project = answer("task-missing", PlaybookStepVerdict::Passed);
    other_project.task_id = "task-missing".into();
    let revision = store.revision();
    assert!(matches!(
        store.record_playbook_step_progress(&authority, "project-a", vec![other_project], revision),
        Err(StoreError::ConstraintViolation)
    ));

    // Two answers for the same Task and question in one batch.
    let revision = store.revision();
    assert!(matches!(
        store.record_playbook_step_progress(
            &authority,
            "project-a",
            vec![
                answer("task-1", PlaybookStepVerdict::Passed),
                answer("task-1", PlaybookStepVerdict::Waiting),
            ],
            revision,
        ),
        Err(StoreError::ConstraintViolation)
    ));
    assert!(store.playbook_step_progress().is_empty());
    let _ = std::fs::remove_file(&path);
}

#[test]
fn switching_the_pipeline_drops_answers_to_questions_it_does_not_ask() {
    let (path, mut store, authority) = project_with_pipeline("pipeline-switch");
    let revision = store.revision();
    store
        .record_playbook_step_progress(
            &authority,
            "project-a",
            vec![answer("task-1", PlaybookStepVerdict::Passed)],
            revision,
        )
        .unwrap();

    // Parking this pipeline and walking another one leaves the definition
    // intact but not the walk: position only means something on the path a
    // Task is actually on.
    let mut switched = store.playbook_configurations()[0].clone();
    switched.revision = 2;
    switched.saved_pipelines = vec![PlaybookPipeline {
        name: switched.active_pipeline_name.clone(),
        milestones: switched.milestones.clone(),
    }];
    switched.active_pipeline_name = "Code review".into();
    switched.milestones = Vec::new();
    let revision = store.revision();
    store
        .set_playbook_configuration(&authority, switched, revision)
        .unwrap();
    assert!(store.playbook_step_progress().is_empty());
    let _ = std::fs::remove_file(&path);
}

#[test]
fn schema_33_migration_retires_playbook_rules() {
    let path = std::env::temp_dir().join(format!(
        "termloop-store-playbook-rules-{}-{}.json",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    std::fs::write(
        &path,
        serde_json::to_vec(&json!({
            "schema_version": 33,
            "revision": 4,
            "projects": [{"id":"project-1","name":"Demo","folder_path":"/tmp/demo"}],
            "sessions": [],
            "worker_configurations": [{
                "id": "worker-1", "projectId": "project-1", "name": "Worker 1",
                "agentId": "claude", "model": "default", "reasoning": "default",
                "enabled": true, "pingIntervalSeconds": 60, "workerPrompt": "",
                "systemPrompt": "", "executorSessionId": null, "generation": 1,
                "updatedAtEpochMs": 1
            }],
            "tracker_configurations": [{
                "id": "routine-pr", "projectId": "project-1", "kind": "ciPr",
                "triggerMode": "onDemand", "name": "PR checker",
                "prompt": "Look at the pull request.", "workerId": "worker-1",
                "enabled": false, "scheduleIntervalSeconds": 300, "generation": 1,
                "contextMarkdown": "", "contextRevision": 1, "recentSourceKeys": [],
                "relatedTaskIds": [], "lastSuccessfulReportAtEpochMs": null,
                "updatedAtEpochMs": 1
            }],
            "playbook_configurations": [{
                "projectId": "project-1", "revision": 3,
                "activePipelineName": "Ship to production",
                "milestones": [{
                    "id": "pr-approved", "title": "Is the PR approved?", "gate": "automatic",
                    "routineId": "routine-pr", "retryDelaySeconds": 600,
                    "condition": "", "approver": null
                }],
                "savedPipelines": [],
                "rules": [{
                    "id": "deploy-watch", "title": "Deploy watch", "sensorKind": "delivery",
                    "condition": "", "instruction": "Tell the user.", "autonomy": "report"
                }],
                "updatedAtEpochMs": 1
            }]
        }))
        .unwrap(),
    )
    .unwrap();

    let store = Store::open(&path).unwrap();
    assert_eq!(store.playbook_configurations().len(), 1);
    assert_eq!(store.playbook_configurations()[0].milestones.len(), 1);
    // Nobody starts partway along the pipeline: the walk begins empty.
    assert!(store.playbook_step_progress().is_empty());
    let persisted: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(persisted["schema_version"], CURRENT_SCHEMA_VERSION);
    assert!(
        persisted["playbook_configurations"][0]
            .get("rules")
            .is_none()
    );
    let _ = std::fs::remove_file(path);
}

#[test]
fn playbook_apply_replaces_existing_answers_and_refuses_unknown_ones() {
    let (path, mut store, authority) = project_with_pipeline("progress-updates");
    let revision = store.revision();
    store
        .record_playbook_step_progress(
            &authority,
            "project-a",
            vec![answer("task-1", PlaybookStepVerdict::Waiting)],
            revision,
        )
        .unwrap();
    let mut rescheduled = answer("task-1", PlaybookStepVerdict::Waiting);
    rescheduled.next_attempt_at_epoch_ms = Some(70);
    let mut next = playbook("project-a", 2);
    next.milestones[0].retry_delay_seconds = 60;
    let before = store.revision();
    store
        .apply_playbook(
            &authority,
            PlaybookApply {
                configuration: next.clone(),
                steward_configuration: None,
                upsert_routines: vec![step_routine("project-a", "routine-pr")],
                delete_routine_ids: Vec::new(),
                progress_updates: vec![rescheduled.clone()],
                progress_inserts: Vec::new(),
                route_updates: Vec::new(),
                progress_removals: Vec::new(),
            },
            before,
        )
        .unwrap();
    assert_eq!(store.playbook_step_progress(), [rescheduled]);

    // An update for an answer that does not exist is a Core bug, never an insert.
    let mut unknown = answer("task-1", PlaybookStepVerdict::Waiting);
    unknown.milestone_id = "missing".into();
    let mut later = next;
    later.revision = 3;
    let before = store.revision();
    assert!(matches!(
        store.apply_playbook(
            &authority,
            PlaybookApply {
                configuration: later,
                steward_configuration: None,
                upsert_routines: vec![step_routine("project-a", "routine-pr")],
                delete_routine_ids: Vec::new(),
                progress_updates: vec![unknown],
                progress_inserts: Vec::new(),
                route_updates: Vec::new(),
                progress_removals: Vec::new(),
            },
            before,
        ),
        Err(StoreError::ConstraintViolation)
    ));
    assert_eq!(store.revision(), before);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn editing_a_step_routine_advances_its_playbook_in_the_same_commit() {
    let (path, mut store, authority) = project_with_pipeline("step-routine-edit");
    let playbook_revision = store.playbook_configurations()[0].revision;

    // A Routine nobody's step asks has no Playbook to advance.
    let revision = store.revision();
    assert!(matches!(
        store.set_step_routine_configuration(
            &authority,
            step_routine("project-a", "routine-unused"),
            revision,
        ),
        Err(StoreError::ConstraintViolation)
    ));
    assert_eq!(store.revision(), revision);

    let mut edited = store.tracker_configurations()[0].clone();
    edited.prompt = "Report whether the pull request is merged.".into();
    edited.generation += 1;
    edited.updated_at_epoch_ms = 50;
    let revision = store.revision();
    store
        .set_step_routine_configuration(&authority, edited, revision)
        .unwrap();
    assert_eq!(store.revision(), revision + 1);
    let playbook = &store.playbook_configurations()[0];
    assert_eq!(playbook.revision, playbook_revision + 1);
    assert_eq!(playbook.updated_at_epoch_ms, 50);
    assert_eq!(
        store.tracker_configurations()[0].prompt,
        "Report whether the pull request is merged."
    );

    // Runtime bookkeeping on the same Routine is not a Playbook edit.
    let mut observed = store.tracker_configurations()[0].clone();
    observed.last_attempt_at_epoch_ms = Some(60);
    let revision = store.revision();
    store
        .set_tracker_configuration(&authority, observed, revision)
        .unwrap();
    assert_eq!(
        store.playbook_configurations()[0].revision,
        playbook_revision + 1
    );

    drop(store);
    std::fs::remove_dir_all(path).ok();
}

#[test]
fn a_save_inserts_only_new_passes_for_steps_it_asks() {
    let (path, mut store, authority) = project_with_pipeline("progress-inserts");
    let apply = |inserts: Vec<PlaybookStepProgress>, revision: u64| PlaybookApply {
        configuration: playbook("project-a", revision),
        steward_configuration: None,
        upsert_routines: vec![step_routine("project-a", "routine-pr")],
        delete_routine_ids: Vec::new(),
        progress_updates: Vec::new(),
        progress_inserts: inserts,
        route_updates: Vec::new(),
        progress_removals: Vec::new(),
    };

    // Only a pass may be inserted.
    let before = store.revision();
    assert!(matches!(
        store.apply_playbook(
            &authority,
            apply(vec![answer("task-1", PlaybookStepVerdict::Waiting)], 2),
            before,
        ),
        Err(StoreError::ConstraintViolation)
    ));
    assert_eq!(store.revision(), before);

    store
        .apply_playbook(
            &authority,
            apply(vec![answer("task-1", PlaybookStepVerdict::Passed)], 2),
            before,
        )
        .unwrap();
    assert_eq!(store.playbook_step_progress().len(), 1);

    // An insert never replaces an answer the Task already has.
    let before = store.revision();
    assert!(matches!(
        store.apply_playbook(
            &authority,
            apply(vec![answer("task-1", PlaybookStepVerdict::Passed)], 3),
            before,
        ),
        Err(StoreError::ConstraintViolation)
    ));
    assert_eq!(store.revision(), before);

    drop(store);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_send_back_replaces_one_tasks_answers_and_routine_in_one_commit() {
    let (path, mut store, authority) = project_with_pipeline("send-back");
    store
        .insert_task(&authority, task("task-2", "project-a"))
        .unwrap();
    let revision = store.revision();
    store
        .record_playbook_step_progress(
            &authority,
            "project-a",
            vec![
                answer("task-1", PlaybookStepVerdict::Passed),
                answer("task-2", PlaybookStepVerdict::Passed),
            ],
            revision,
        )
        .unwrap();
    let routine = store.tracker_configurations()[0].clone();
    let sent_back = PlaybookStepProgress {
        rewind_count: 1,
        pull_request_number: None,
        ..answer("task-1", PlaybookStepVerdict::Waiting)
    };

    // A row for another Task, a stale revision, or an evaluation record that
    // is not the send-back itself changes nothing.
    let revision = store.revision();
    assert!(matches!(
        store.rewind_task_playbook_progress(
            &authority,
            "project-a",
            "task-1",
            vec![answer("task-2", PlaybookStepVerdict::Waiting)],
            routine.clone(),
            None,
            None,
            revision,
        ),
        Err(StoreError::ConstraintViolation)
    ));
    assert!(matches!(
        store.rewind_task_playbook_progress(
            &authority,
            "project-a",
            "task-1",
            vec![sent_back.clone()],
            routine.clone(),
            None,
            None,
            revision.saturating_sub(1),
        ),
        Err(StoreError::RevisionConflict)
    ));
    assert_eq!(store.revision(), revision);
    assert_eq!(store.playbook_step_progress().len(), 2);

    store
        .rewind_task_playbook_progress(
            &authority,
            "project-a",
            "task-1",
            vec![sent_back.clone()],
            routine,
            None,
            None,
            revision,
        )
        .unwrap();
    assert!(store.playbook_step_progress().contains(&sent_back));
    assert!(store.playbook_step_progress().iter().any(|entry| {
        entry.task_id == "task-2" && entry.verdict == PlaybookStepVerdict::Passed
    }));

    // The send-back count is durable current state.
    drop(store);
    let store = Store::open(&path).unwrap();
    assert!(store.playbook_step_progress().contains(&sent_back));
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_steward_request_is_the_latest_one_on_the_current_answer_never_a_log() {
    let (path, mut store, authority) = project_with_pipeline("steward-request");
    let request = |summary: &str, at: u64| termloop_domain::PlaybookStewardRequest {
        kind: termloop_domain::PlaybookStewardRequestKind::Message,
        session_id: "session-agent".into(),
        summary: summary.into(),
        sent_at_epoch_ms: at,
    };

    // No answer for the step yet: nothing to attach the request to.
    let revision = store.revision();
    assert!(matches!(
        store.record_playbook_steward_request(
            &authority,
            "task-1",
            "pr-approved",
            request("Run /investigate", 20),
            revision,
        ),
        Err(StoreError::NotFound)
    ));

    let revision = store.revision();
    store
        .record_playbook_step_progress(
            &authority,
            "project-a",
            vec![answer("task-1", PlaybookStepVerdict::Waiting)],
            revision,
        )
        .unwrap();
    let revision = store.revision();
    assert!(matches!(
        store.record_playbook_steward_request(
            &authority,
            "task-1",
            "pr-approved",
            request("stale", 20),
            revision - 1,
        ),
        Err(StoreError::RevisionConflict)
    ));
    assert!(matches!(
        store.record_playbook_steward_request(
            &authority,
            "task-1",
            "pr-approved",
            request(&"x".repeat(301), 20),
            revision,
        ),
        Err(StoreError::ConstraintViolation)
    ));
    store
        .record_playbook_steward_request(
            &authority,
            "task-1",
            "pr-approved",
            request("Run /investigate", 20),
            revision,
        )
        .unwrap();
    let revision = store.revision();
    let recorded = store
        .record_playbook_steward_request(
            &authority,
            "task-1",
            "pr-approved",
            request("Run /investigate again", 30),
            revision,
        )
        .unwrap();
    assert_eq!(recorded.steward_request_count, 2);
    assert_eq!(
        recorded.steward_request.as_ref().unwrap().summary,
        "Run /investigate again"
    );

    drop(store);
    let store = Store::open(&path).unwrap();
    let progress = &store.playbook_step_progress()[0];
    assert_eq!(progress.steward_request_count, 2);
    assert_eq!(
        progress.steward_request.as_ref().unwrap().sent_at_epoch_ms,
        30
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn an_exit_moves_the_answers_and_the_route_in_one_durable_revision() {
    let (path, mut store, authority) = project_with_pipeline("exit");
    let mut milestones = store
        .playbook_for_project("project-a")
        .unwrap()
        .milestones
        .clone();
    milestones[0].on_no = termloop_domain::PlaybookNoExit::Stop;
    let route_move = termloop_domain::PlaybookTaskRoute::in_order("task-1", &milestones, 0)
        .leave(
            &milestones,
            0,
            termloop_domain::PlaybookStepAnswer::No,
            "Broken.",
            3,
            20,
        )
        .unwrap();
    let blocked = answer("task-1", PlaybookStepVerdict::Blocked);
    let revision = store.revision();
    assert!(matches!(
        store.settle_playbook_answer(
            &authority,
            "project-a",
            "task-1",
            vec![blocked.clone()],
            Some(route_move.clone()),
            Vec::new(),
            revision - 1,
        ),
        Err(StoreError::RevisionConflict)
    ));
    // Another Task's move is refused as a whole.
    assert!(
        store
            .settle_playbook_answer(
                &authority,
                "project-a",
                "task-2",
                vec![answer("task-2", PlaybookStepVerdict::Blocked)],
                Some(route_move.clone()),
                Vec::new(),
                revision,
            )
            .is_err()
    );
    assert_eq!(store.revision(), revision);
    assert!(store.playbook_task_routes().is_empty());
    store
        .settle_playbook_answer(
            &authority,
            "project-a",
            "task-1",
            vec![blocked.clone()],
            Some(route_move.clone()),
            Vec::new(),
            revision,
        )
        .unwrap();
    assert_eq!(store.revision(), revision + 1);

    drop(store);
    let mut store = Store::open(&path).unwrap();
    assert_eq!(store.playbook_task_route("task-1"), Some(&route_move.route));
    assert!(store.playbook_step_progress().contains(&blocked));
    // The route goes with its Project.
    store
        .delete_project_and_related_records(&authority, "project-a")
        .unwrap();
    assert!(store.playbook_task_routes().is_empty());
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_task_keeps_one_path_in_each_independent_line() {
    let (path, mut store, authority) = project_with_pipeline("lines");
    let mut playbook = store.playbook_for_project("project-a").unwrap().clone();
    playbook.independent_lines = Some(termloop_domain::PlaybookIndependentLines::from(5));
    playbook.milestones[0].on_no = termloop_domain::PlaybookNoExit::Stop;
    let milestones = playbook.milestones.clone();
    let revision = store.revision();
    store
        .set_playbook_configuration(&authority, playbook, revision)
        .unwrap();
    let blocked = answer("task-1", PlaybookStepVerdict::Blocked);
    let mut settle = |line_start: Option<&str>| {
        let mut route = termloop_domain::PlaybookTaskRoute::in_order("task-1", &milestones, 0);
        route.line_start = line_start.map(str::to_owned);
        let moved = route
            .leave(
                &milestones,
                0,
                termloop_domain::PlaybookStepAnswer::No,
                "Broken.",
                3,
                20,
            )
            .unwrap();
        let revision = store.revision();
        store
            .settle_playbook_answer(
                &authority,
                "project-a",
                "task-1",
                vec![blocked.clone()],
                Some(moved.clone()),
                Vec::new(),
                revision,
            )
            .unwrap();
        moved.route
    };
    let of_the_pull_request = settle(None);
    let of_the_branch = settle(Some("master"));
    settle(Some("master"));

    drop(store);
    let store = Store::open(&path).unwrap();
    assert_eq!(store.playbook_task_routes().len(), 2);
    assert_eq!(
        store.playbook_task_route("task-1"),
        Some(&of_the_pull_request)
    );
    assert_eq!(
        store.playbook_line_route("task-1", Some("master")),
        Some(&of_the_branch)
    );
    assert!(
        store
            .playbook_for_project("project-a")
            .unwrap()
            .independent_lines
            .is_some()
    );
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_projects_checks_reload_and_leave_with_the_project() {
    let (path, mut store) = temp_store("checks");
    let authority = issue_core_write_authority_for_composition();
    let check = PlaybookCheck {
        id: "check-1".into(),
        name: "Docs updated".into(),
        content: PlaybookCheckContent::Agent {
            question: "The docs describe the change.".into(),
        },
    };
    assert!(matches!(
        store.save_playbook_check(&authority, "p", check.clone(), 0),
        Err(StoreError::NotFound)
    ));
    store.insert_project(&authority, project("p")).unwrap();
    assert_eq!(
        store
            .save_playbook_check(&authority, "p", check.clone(), 0)
            .unwrap(),
        1
    );
    let mut store = Store::open(&path).unwrap();
    assert_eq!(store.playbook_checks("p").unwrap().checks, [check]);
    // An emptied library keeps counting, so an old client still conflicts.
    assert_eq!(
        store
            .delete_playbook_check(&authority, "p", "check-1", 1)
            .unwrap(),
        2
    );
    assert_eq!(store.playbook_checks("p").unwrap().revision, 2);
    store
        .delete_project_and_related_records(&authority, "p")
        .unwrap();
    assert!(store.playbook_checks("p").is_none());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn an_action_is_recorded_once_with_its_answer_and_survives_a_restart() {
    use termloop_domain::{
        PlaybookActionReason, PlaybookActionRun, PlaybookActionState, PlaybookStepActionKind,
        PlaybookStepAnswer,
    };
    let (path, mut store, authority) = project_with_pipeline("action");
    assert!(
        !std::fs::read_to_string(&path)
            .unwrap()
            .contains("ction_runs")
    );
    let run = |id: &str, task: &str| PlaybookActionRun {
        id: id.into(),
        project_id: "project-a".into(),
        task_id: task.into(),
        milestone_id: "dev-merge".into(),
        milestone_title: "Merged".into(),
        entry: 0,
        head_commit: "a".repeat(40),
        answer: PlaybookStepAnswer::No,
        kind: PlaybookStepActionKind::Comment,
        created_at_epoch_ms: 10,
        state: PlaybookActionState::Waiting,
        reason: None,
        attempts: 0,
        last_attempt_at_epoch_ms: None,
        unconfirmed: false,
        comment_id: None,
        finished_at_epoch_ms: None,
        name: None,
        message: None,
        waits: false,
        work: None,
        pull_request: None,
        sent_to: None,
        opened: Vec::new(),
        answered_by_agent: false,
        trial: false,
        note: None,
    };
    for id in ["run-1", "run-2"] {
        let revision = store.revision();
        store
            .settle_playbook_answer(
                &authority,
                "project-a",
                "task-1",
                vec![answer("task-1", PlaybookStepVerdict::Blocked)],
                None,
                vec![run(id, "task-1")],
                revision,
            )
            .unwrap();
    }
    drop(store);
    let mut store = Store::open(&path).unwrap();
    assert_eq!(store.playbook_action_runs(), [run("run-1", "task-1")]);
    let failed = PlaybookActionRun {
        state: PlaybookActionState::Failed,
        reason: Some(PlaybookActionReason::Rejected),
        attempts: 1,
        last_attempt_at_epoch_ms: Some(11),
        finished_at_epoch_ms: Some(12),
        ..run("run-1", "task-1")
    };
    store
        .update_playbook_action_run(&authority, failed.clone())
        .unwrap();
    // What has ended does not start again.
    assert!(
        store
            .update_playbook_action_run(&authority, run("run-1", "task-1"))
            .is_err()
    );
    // Room is made from what ended for other Tasks, never from this one.
    let max = termloop_domain::PLAYBOOK_ACTION_RUNS_PER_PROJECT_MAX;
    let mut state = store.state.clone();
    for index in 1..=max {
        let mut next = run(&format!("more-{index}"), "task-2");
        next.entry = index as u32;
        super::super::records::playbook_action::add_runs(&mut state, vec![next]);
    }
    assert_eq!(state.playbook_action_runs.len(), max);
    assert!(
        state
            .playbook_action_runs
            .iter()
            .all(|run| run.task_id == "task-2")
    );
    store
        .delete_project_and_related_records(&authority, "project-a")
        .unwrap();
    assert!(store.playbook_action_runs().is_empty());
    let _ = std::fs::remove_file(&path);
}

#[test]
fn an_agent_action_from_before_the_repository_reads_and_writes_as_it_was() {
    use termloop_domain::{PlaybookActionRun, PlaybookStepAction};
    let old = serde_json::json!({
        "kind": "agent", "name": "Tell", "instructions": "Do it.", "tools": ["mcp__a__b"],
    });
    let action: PlaybookStepAction = serde_json::from_value(old.clone()).unwrap();
    assert!(matches!(&action, PlaybookStepAction::Agent(action) if !action.repository));
    assert_eq!(serde_json::to_value(&action).unwrap(), old);
    let old = serde_json::json!({
        "id": "run-1", "projectId": "project-a", "taskId": "task-1", "milestoneId": "tell",
        "milestoneTitle": "Tell", "entry": 0, "headCommit": "a".repeat(40), "answer": "yes",
        "kind": "agent", "createdAtEpochMs": 1, "state": "running", "attempts": 1,
        "lastAttemptAtEpochMs": 2, "unconfirmed": true, "name": "Tell",
    });
    let run: PlaybookActionRun = serde_json::from_value(old.clone()).unwrap();
    assert!(run.is_valid() && run.opened.is_empty());
    assert_eq!(serde_json::to_value(&run).unwrap(), old);
}

#[test]
fn a_watch_and_the_return_it_causes_are_one_commit_and_go_with_the_task() {
    use termloop_domain::{
        PlaybookPullRequestWatch, PlaybookTaskRoute, PlaybookWatchReason, PlaybookWatchReasonKind,
        PlaybookWatchReturn, PlaybookWatchedConflict,
    };
    let (path, mut store, authority) = project_with_pipeline("watch");
    let field = "playbook_pull_request_watches";
    assert!(!std::fs::read_to_string(&path).unwrap().contains(field));
    let mut milestones = store
        .playbook_for_project("project-a")
        .unwrap()
        .milestones
        .clone();
    let mut later = milestones[0].clone();
    later.id = "later".into();
    milestones.push(later);
    let watch = PlaybookPullRequestWatch {
        task_id: "task-1".into(),
        conflict: PlaybookWatchedConflict::Conflicting {
            since_epoch_ms: Some(20),
        },
        ..PlaybookPullRequestWatch::default()
    };
    let route_move = PlaybookTaskRoute::in_order("task-1", &milestones, 1).return_to_watched(
        &milestones,
        1,
        &PlaybookWatchReturn {
            target: 0,
            reasons: vec![PlaybookWatchReason::new(
                PlaybookWatchReasonKind::MergeConflict,
                None,
            )],
        },
        3,
        30,
    );
    let stale = store.revision() - 1;
    assert!(matches!(
        store.record_playbook_pull_request_watch(&authority, watch.clone(), None, stale),
        Err(StoreError::RevisionConflict)
    ));
    let mut unknown = watch.clone();
    unknown.task_id = "nobody".into();
    let revision = store.revision();
    assert!(
        store
            .record_playbook_pull_request_watch(&authority, unknown, None, revision)
            .is_err()
    );
    store
        .record_playbook_pull_request_watch(
            &authority,
            watch.clone(),
            Some(route_move.clone()),
            revision,
        )
        .unwrap();
    assert_eq!(store.revision(), revision + 1);
    drop(store);
    let mut store = Store::open(&path).unwrap();
    assert_eq!(store.playbook_pull_request_watch("task-1"), Some(&watch));
    assert_eq!(store.playbook_task_route("task-1"), Some(&route_move.route));
    store.delete_task(&authority, "task-1").unwrap();
    assert!(store.playbook_pull_request_watch("task-1").is_none());
    assert!(!std::fs::read_to_string(&path).unwrap().contains(field));
    let _ = std::fs::remove_file(path);
}
