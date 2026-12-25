use super::*;
use termloop_domain::{
    CompanionMessage, CompanionMessageAuthor, CompanionMessageInputMode, CompanionMessageKind,
    CompanionMessageRefs, PendingRoutineFinding, PlaybookConfiguration, PlaybookGateKind,
    PlaybookMilestone, PlaybookStepProgress, PlaybookStepVerdict, ProcessDescriptor,
    ResumeFailureReason, ResumeProvider, ResumeRef, RoutineActionHandling, RoutineTriggerMode,
    SessionKind, SessionRecord, StewardAgentId, StewardConfiguration, TaskStatus,
    TrackerConfiguration,
};

#[test]
fn legacy_assistant_configuration_launch_options_default_during_deserialization() {
    let steward: StewardConfiguration = serde_json::from_value(serde_json::json!({
        "projectId": "project-1",
        "agentId": "codex",
        "enabled": false,
        "systemPrompt": "",
        "executorSessionId": null,
        "generation": 1,
        "updatedAtEpochMs": 1
    }))
    .unwrap();
    assert_eq!(steward.model, "default");
    assert_eq!(steward.reasoning, "default");
    assert_eq!(steward.playbook_evaluator, Default::default());
    assert_eq!(
        steward.auto_compaction,
        termloop_domain::AutoCompactionSettings {
            claude_window_tokens: 250_000,
            codex_threshold_percent: 90,
        }
    );
}

fn project(id: &str) -> ProjectRecord {
    ProjectRecord {
        id: id.into(),
        name: id.into(),
        folder_path: format!("/tmp/{id}"),
    }
}

fn message(project_id: &str, sequence: u64, content: &str) -> CompanionMessage {
    CompanionMessage {
        id: format!("{project_id}:{sequence}"),
        project_id: project_id.into(),
        sequence,
        author: CompanionMessageAuthor::User,
        kind: CompanionMessageKind::Reply,
        input_mode: CompanionMessageInputMode::Text,
        refs: None,
        action: None,
        content: content.into(),
        created_at_epoch_ms: sequence,
    }
}

#[test]
fn transcript_append_is_ordered_bounded_and_survives_reopen() {
    let path = std::env::temp_dir().join(format!(
        "termloop-store-companion-{}-{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    store
        .insert_project(&authority, project("project-a"))
        .unwrap();
    let mut persisted = message("project-a", 1, "approval needed");
    persisted.author = CompanionMessageAuthor::Steward;
    persisted.kind = CompanionMessageKind::Attention;
    store
        .append_companion_message(&authority, persisted.clone())
        .unwrap();
    assert!(matches!(
        store.append_companion_message(&authority, message("project-a", 3, "gap")),
        Err(StoreError::RevisionConflict)
    ));
    drop(store);

    let store = Store::open(&path).unwrap();
    assert_eq!(store.companion_messages(), &[persisted]);
    let _ = std::fs::remove_file(path);
}

#[test]
fn companion_message_and_finding_dismissal_commit_atomically() {
    let path = std::env::temp_dir().join(format!(
        "termloop-store-companion-finding-{}-{}.json",
        std::process::id(),
        termloop_platform::current_epoch_ms()
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    store
        .insert_project(&authority, project("project-a"))
        .unwrap();
    let finding = PendingRoutineFinding {
        id: "finding-1".into(),
        source_key: "ci:missing-pr".into(),
        routine_generation: 1,
        summary: "The pull request is missing.".into(),
        evidence: "No matching provider result was observed.".into(),
        source_references: vec![],
        related_task_ids: vec![],
        created_at_epoch_ms: 1,
    };
    store
        .set_tracker_configuration(
            &authority,
            TrackerConfiguration {
                id: "routine-1".into(),
                project_id: "project-a".into(),
                trigger_mode: RoutineTriggerMode::Schedule,
                name: "Pull request".into(),
                prompt: "Read the current pull request state.".into(),
                steward_instructions: "Surface a useful response.".into(),
                enabled: true,
                schedule_interval_seconds: 60,
                generation: 1,
                context_markdown: String::new(),
                context_revision: 1,
                recent_source_keys: vec![],
                related_task_ids: vec![],
                action_handling: RoutineActionHandling::Ask,
                pending_routine_findings: vec![finding],
                last_check_started_at_epoch_ms: None,
                last_attempt_at_epoch_ms: None,
                last_successful_report_at_epoch_ms: None,
                updated_at_epoch_ms: 1,
            },
            store.revision(),
        )
        .unwrap();

    let mut problem = message("project-a", 1, "The provider is unavailable.");
    problem.author = CompanionMessageAuthor::Steward;
    problem.kind = CompanionMessageKind::Problem;
    problem.refs = Some(CompanionMessageRefs {
        task_id: None,
        session_id: None,
        routine_finding_id: Some("finding-1".into()),
        routine_finding_ids: vec![],
    });
    let revision = store.revision();
    assert!(matches!(
        store.append_companion_message_and_dismiss_routine_findings(
            &authority,
            problem.clone(),
            &["missing-finding".into()],
        ),
        Err(StoreError::ConstraintViolation)
    ));
    assert_eq!(store.revision(), revision);
    assert!(store.companion_messages().is_empty());

    store
        .append_companion_message_and_dismiss_routine_findings(
            &authority,
            problem.clone(),
            &["finding-1".into()],
        )
        .unwrap();
    assert_eq!(store.revision(), revision + 1);
    assert_eq!(store.companion_messages(), &[problem]);
    assert!(
        store.tracker_configurations()[0]
            .pending_routine_findings
            .is_empty()
    );

    drop(store);
    let reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.companion_messages().len(), 1);
    assert!(
        reopened.tracker_configurations()[0]
            .pending_routine_findings
            .is_empty()
    );
    let _ = std::fs::remove_file(path);
}

#[test]
fn project_delete_removes_its_transcript_without_touching_another_project() {
    let path = std::env::temp_dir().join(format!(
        "termloop-store-companion-delete-{}-{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    for id in ["project-a", "project-b"] {
        store.insert_project(&authority, project(id)).unwrap();
        store
            .append_companion_message(&authority, message(id, 1, id))
            .unwrap();
    }
    store
        .delete_project_and_related_records(&authority, "project-a")
        .unwrap();
    assert_eq!(store.companion_messages().len(), 1);
    assert_eq!(store.companion_messages()[0].project_id, "project-b");
    let _ = std::fs::remove_file(path);
}

#[test]
fn append_refuses_the_hard_quota_without_writing() {
    let path = std::env::temp_dir().join(format!(
        "termloop-store-companion-quota-{}-{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    store.state.projects.push(project("project-a"));
    for index in 0..termloop_domain::COMPANION_TRANSCRIPT_HARD_MESSAGES {
        store.state.companion_messages.push(message(
            "project-a",
            u64::try_from(index + 1).unwrap(),
            "x",
        ));
    }
    let revision = store.revision();
    assert!(matches!(
        store.append_companion_message(
            &authority,
            message(
                "project-a",
                u64::try_from(termloop_domain::COMPANION_TRANSCRIPT_HARD_MESSAGES + 1).unwrap(),
                "x"
            )
        ),
        Err(StoreError::CompanionTranscriptQuotaExceeded)
    ));
    assert_eq!(store.revision(), revision);
    store.state.companion_messages.push(message(
        "project-a",
        u64::try_from(termloop_domain::COMPANION_TRANSCRIPT_HARD_MESSAGES + 1).unwrap(),
        "x",
    ));
    assert!(crate::validation::validate_current_state(&store.state).is_err());
}

#[test]
fn steward_configuration_is_one_current_revision_checked_row() {
    let path = std::env::temp_dir().join(format!(
        "termloop-store-steward-{}-{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    store
        .insert_project(&authority, project("project-a"))
        .unwrap();
    let revision = store.revision();
    let first = StewardConfiguration {
        playbook_evaluator: Default::default(),
        auto_compaction: Default::default(),
        project_id: "project-a".into(),
        agent_id: StewardAgentId::Codex,
        model: "default".into(),
        permission: "bypassPermissions".into(),
        reasoning: "default".into(),
        enabled: false,
        system_prompt: "PM".into(),
        executor_session_id: None,
        generation: 1,
        updated_at_epoch_ms: 1,
        always_approved_actions: Vec::new(),
    };
    store
        .set_steward_configuration(&authority, first, revision)
        .unwrap();
    assert!(matches!(
        store.set_steward_configuration(
            &authority,
            StewardConfiguration {
                playbook_evaluator: Default::default(),
                auto_compaction: Default::default(),
                project_id: "project-a".into(),
                agent_id: StewardAgentId::Claude,
                model: "default".into(),
                permission: "default".into(),
                reasoning: "default".into(),
                enabled: true,
                system_prompt: "PM".into(),
                executor_session_id: None,
                generation: 2,
                updated_at_epoch_ms: 2,
                always_approved_actions: Vec::new(),
            },
            revision,
        ),
        Err(StoreError::RevisionConflict)
    ));
    assert_eq!(store.steward_configurations().len(), 1);
    assert_eq!(store.steward_configurations()[0].generation, 1);
    let mut configuration = store.steward_configurations()[0].clone();
    configuration.playbook_evaluator = termloop_domain::PlaybookEvaluatorSettings {
        codex_model: Some("gpt-6-luna".into()),
        claude_model: Some("haiku".into()),
        permission: "default".into(),
    };
    store
        .set_steward_configuration(&authority, configuration.clone(), store.revision())
        .unwrap();
    drop(store);
    let reopened = Store::open(&path).unwrap();
    assert_eq!(
        reopened.steward_configurations()[0].playbook_evaluator,
        configuration.playbook_evaluator
    );
    drop(reopened);
    let _ = std::fs::remove_file(path);
}

#[test]
fn steward_session_attach_is_one_atomic_generation_checked_write() {
    let path = std::env::temp_dir().join(format!(
        "termloop-store-steward-attach-{}-{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    store
        .insert_project(&authority, project("project-a"))
        .unwrap();
    let configuration = StewardConfiguration {
        playbook_evaluator: Default::default(),
        auto_compaction: Default::default(),
        project_id: "project-a".into(),
        agent_id: StewardAgentId::Claude,
        model: "default".into(),
        permission: "default".into(),
        reasoning: "default".into(),
        enabled: true,
        system_prompt: "PM".into(),
        executor_session_id: None,
        generation: 1,
        updated_at_epoch_ms: 1,
        always_approved_actions: Vec::new(),
    };
    let revision = store.revision();
    store
        .set_steward_configuration(&authority, configuration, revision)
        .unwrap();
    let session = SessionRecord {
        launch_selection: Default::default(),
        id: "session-1".into(),
        project_id: "project-a".into(),
        name: Some("Project Steward".into()),
        kind: SessionKind::Agent,
        process: ProcessDescriptor {
            program: "claude".into(),
            args: vec![],
            cwd: "/tmp/restricted".into(),
            agent_id: Some("claude".into()),
            template_ref: Some("builtin.steward.executor".into()),
            template_version: Some(1),
        },
        lifecycle_state: "running".into(),
        runtime_epoch: 1,
        archived_at_epoch_ms: None,
        ask_to_source_session_id: None,
        fork_source_session_id: None,
        run_configuration_id: None,
        improver_target: None,
        ask_to_continuation: None,
        resume_ref: ResumeRef::for_provider(
            ResumeProvider::Claude,
            "123e4567-e89b-42d3-a456-426614174000".into(),
        ),
        resume_launch_guard: None,
        resume_failure: None,
        hidden_in_archive: false,
    };
    let before_attach = store.revision();
    let attached = store
        .attach_steward_executor_session(&authority, session.clone(), "project-a", 1, 2)
        .unwrap();
    assert_eq!(store.revision(), before_attach + 1);
    assert_eq!(attached.executor_session_id.as_deref(), Some("session-1"));
    assert_eq!(store.sessions(), std::slice::from_ref(&session));
    assert!(store.steward_conversation_ref("project-a").is_none());
    assert!(matches!(
        store.attach_steward_executor_session(&authority, session, "project-a", 1, 3,),
        Err(StoreError::ConstraintViolation)
    ));
    store.mark_session_exited(&authority, "session-1").unwrap();
    assert!(
        store.sessions().is_empty(),
        "an exited assistant executor descriptor is current-state debris and is removed with its pointer"
    );
    assert!(matches!(
        store.delete_session_descriptor(&authority, "session-1"),
        Err(StoreError::NotFound)
    ));
    assert_eq!(store.steward_configurations()[0].executor_session_id, None);
    assert!(store.steward_conversation_ref("project-a").is_none());
    let _ = std::fs::remove_file(path);
}

#[test]
fn project_accepts_more_than_the_legacy_sixteen_routines() {
    let path = std::env::temp_dir().join(format!(
        "termloop-store-unbounded-routines-{}-{}.json",
        std::process::id(),
        termloop_platform::generate_uuid_v4()
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    store
        .insert_project(&authority, project("project-a"))
        .unwrap();
    for index in 0..20 {
        store
            .set_tracker_configuration(
                &authority,
                TrackerConfiguration {
                    id: format!("routine-{index}"),
                    project_id: "project-a".into(),
                    trigger_mode: RoutineTriggerMode::Schedule,
                    name: format!("Routine {index}"),
                    prompt: "Inspect one configured source and report factual evidence.".into(),
                    steward_instructions: String::new(),
                    enabled: false,
                    schedule_interval_seconds: 60,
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
                },
                store.revision(),
            )
            .unwrap();
    }
    assert_eq!(store.tracker_configurations().len(), 20);

    drop(store);
    let reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.tracker_configurations().len(), 20);
    let _ = std::fs::remove_file(path);
}

#[test]
fn tracker_rejects_a_missing_project() {
    let path = std::env::temp_dir().join(format!(
        "termloop-store-tracker-worker-{}-{}.json",
        std::process::id(),
        termloop_platform::current_epoch_ms()
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    store
        .insert_project(&authority, project("project-a"))
        .unwrap();
    let result = store.set_tracker_configuration(
        &authority,
        TrackerConfiguration {
            id: "tracker-1".into(),
            project_id: "project-b".into(),
            trigger_mode: RoutineTriggerMode::Schedule,
            name: "Runtime".into(),
            prompt: "Inspect the configured log connector and report failures.".into(),
            steward_instructions: String::new(),
            enabled: false,
            schedule_interval_seconds: 60,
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
        },
        store.revision(),
    );
    assert!(matches!(result, Err(StoreError::ConstraintViolation)));
    let _ = std::fs::remove_file(path);
}

fn assistant_session(id: &str, project_id: &str, template_ref: &str, name: &str) -> SessionRecord {
    SessionRecord {
        launch_selection: Default::default(),
        id: id.into(),
        project_id: project_id.into(),
        name: Some(name.into()),
        kind: SessionKind::Agent,
        process: ProcessDescriptor {
            program: "claude".into(),
            args: vec![],
            cwd: format!("/tmp/{project_id}"),
            agent_id: Some("claude".into()),
            template_ref: Some(template_ref.into()),
            template_version: Some(1),
        },
        lifecycle_state: "running".into(),
        runtime_epoch: 1,
        archived_at_epoch_ms: None,
        ask_to_source_session_id: None,
        fork_source_session_id: None,
        run_configuration_id: None,
        improver_target: None,
        ask_to_continuation: None,
        resume_ref: None,
        resume_launch_guard: None,
        resume_failure: None,
        hidden_in_archive: false,
    }
}

fn ordinary_agent_session(id: &str, project_id: &str) -> SessionRecord {
    let mut session = assistant_session(id, project_id, "builtin.agent.interactive", id);
    session.resume_ref = ResumeRef::for_provider(
        ResumeProvider::Claude,
        "123e4567-e89b-42d3-a456-426614174099".into(),
    );
    session
}

fn steward_configuration(project_id: &str, generation: u64, enabled: bool) -> StewardConfiguration {
    StewardConfiguration {
        playbook_evaluator: Default::default(),
        auto_compaction: Default::default(),
        project_id: project_id.into(),
        agent_id: StewardAgentId::Claude,
        model: "default".into(),
        permission: "default".into(),
        reasoning: "default".into(),
        enabled,
        system_prompt: "PM".into(),
        executor_session_id: None,
        generation,
        updated_at_epoch_ms: generation,
        always_approved_actions: Vec::new(),
    }
}

#[test]
fn steward_delete_resets_only_the_project_assistant_tree_in_one_commit() {
    let path = std::env::temp_dir().join(format!(
        "termloop-store-assistant-reset-{}-{}.json",
        std::process::id(),
        termloop_platform::current_epoch_ms()
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    store.state.projects = vec![project("project-a"), project("project-b")];
    store.state.tasks = vec![
        TaskRecord {
            id: "task-a".into(),
            project_id: "project-a".into(),
            title: "A".into(),
            brief: None,
            developer_notes: vec![],
            status: TaskStatus::Open,
            archived_at_epoch_ms: None,
            branch: None,
            worktree: None,
            worktree_generation: 0,
            steward_brief_markdown: "Current Steward summary".into(),
            steward_brief_revision: 4,
            rank: 0,
            created_at_epoch_ms: 1,
            updated_at_epoch_ms: 1,
        },
        TaskRecord {
            id: "task-b".into(),
            project_id: "project-b".into(),
            title: "B".into(),
            brief: None,
            developer_notes: vec![],
            status: TaskStatus::Open,
            archived_at_epoch_ms: None,
            branch: None,
            worktree: None,
            worktree_generation: 0,
            steward_brief_markdown: "Keep this summary".into(),
            steward_brief_revision: 2,
            rank: 0,
            created_at_epoch_ms: 1,
            updated_at_epoch_ms: 1,
        },
    ];
    let mut steward = steward_configuration("project-a", 1, true);
    steward.executor_session_id = Some("steward-a".into());
    store.state.steward_configurations =
        vec![steward, steward_configuration("project-b", 1, false)];
    store
        .state
        .tracker_configurations
        .push(TrackerConfiguration {
            id: "routine-a".into(),
            project_id: "project-a".into(),
            trigger_mode: RoutineTriggerMode::OnDemand,
            name: "CI is green".into(),
            prompt: "Check CI for the focused Task.".into(),
            steward_instructions: String::new(),
            enabled: true,
            schedule_interval_seconds: 60,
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
        });
    let milestone = PlaybookMilestone {
        id: "ci".into(),
        title: "CI is green".into(),
        gate: PlaybookGateKind::Automatic,
        routine_id: "routine-a".into(),
        retry_delay_seconds: 60,
        approver: None,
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
    };
    store
        .state
        .playbook_configurations
        .push(PlaybookConfiguration {
            project_id: "project-a".into(),
            revision: 1,
            active_pipeline_name: "Ship".into(),
            milestones: vec![milestone],
            saved_pipelines: vec![],
            active_hours: None,
            updated_at_epoch_ms: 1,
            watches: Vec::new(),
            max_step_entries: None,
            change_path: None,
            independent_lines: None,
        });
    store
        .state
        .playbook_step_progress
        .push(PlaybookStepProgress {
            reviewed_head_oid: None,
            hand_decision: None,
            reading_only: false,
            task_id: "task-a".into(),
            milestone_id: "ci".into(),
            routine_id: "routine-a".into(),
            verdict: PlaybookStepVerdict::Passed,
            evidence: "CI passed".into(),
            decided_at_epoch_ms: 2,
            next_attempt_at_epoch_ms: None,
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
        });
    store.state.companion_messages = vec![
        message("project-a", 1, "reset me"),
        message("project-b", 1, "keep me"),
    ];
    store.state.sessions = vec![
        assistant_session(
            "steward-a",
            "project-a",
            "builtin.steward.executor",
            "Steward",
        ),
        assistant_session(
            "builder-a",
            "project-a",
            "builtin.builder.playbook",
            "Builder",
        ),
        ordinary_agent_session("ordinary-a", "project-a"),
        assistant_session(
            "settings-improver-a",
            "project-a",
            "builtin.improver.skill-definition",
            "Skill improver",
        ),
    ];
    store.state.agent_conversation_readiness = store
        .state
        .sessions
        .iter()
        .map(|session| AgentConversationReadinessRecord {
            session_id: session.id.clone(),
            readiness: AgentConversationReadiness::Unconfirmed,
            resume_after_restart: false,
            last_activity_at_epoch_ms: None,
        })
        .collect();
    assert!(crate::validation::validate_current_state(&store.state).is_ok());

    store
        .start_playbook_evaluation(
            &authority,
            super::playbook_evaluation::evaluation("reset-a", 1),
        )
        .unwrap();
    let mut retained = super::playbook_evaluation::evaluation("keep-b", 1);
    retained.project_id = "project-b".into();
    store
        .start_playbook_evaluation(&authority, retained.clone())
        .unwrap();
    let reset = store
        .reset_project_assistant(&authority, "project-a", store.revision(), 10)
        .unwrap();

    assert_eq!(store.playbook_evaluations(), &[retained]);
    assert_eq!(reset.deleted_routines, 1);
    assert_eq!(reset.deleted_messages, 1);
    assert!(reset.playbook_deleted);
    assert_eq!(reset.session_ids.len(), 2);
    assert!(
        store
            .steward_configurations()
            .iter()
            .all(|value| value.project_id != "project-a")
    );
    assert_eq!(store.steward_configurations()[0].project_id, "project-b");
    assert!(store.tracker_configurations().is_empty());
    assert!(store.playbook_configurations().is_empty());
    assert!(store.playbook_step_progress().is_empty());
    assert_eq!(
        store.companion_messages(),
        &[message("project-b", 1, "keep me")]
    );
    assert_eq!(store.tasks()[0].steward_brief_markdown, "");
    assert_eq!(store.tasks()[0].steward_brief_revision, 5);
    assert_eq!(store.tasks()[1].steward_brief_markdown, "Keep this summary");
    assert_eq!(
        store
            .sessions()
            .iter()
            .map(|session| session.id.as_str())
            .collect::<Vec<_>>(),
        ["ordinary-a", "settings-improver-a"]
    );
    let _ = std::fs::remove_file(path);
}

#[test]
fn steward_replacement_cycles_leave_only_the_current_descriptor() {
    let path = std::env::temp_dir().join(format!(
        "termloop-store-steward-cycles-{}-{}.json",
        std::process::id(),
        termloop_platform::current_epoch_ms()
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    store
        .insert_project(&authority, project("project-a"))
        .unwrap();
    store
        .insert_session(&authority, ordinary_agent_session("ordinary", "project-a"))
        .unwrap();
    store.mark_session_exited(&authority, "ordinary").unwrap();
    let revision = store.revision();
    store
        .set_steward_configuration(
            &authority,
            steward_configuration("project-a", 1, true),
            revision,
        )
        .unwrap();

    // Terminal exit and same-generation relaunch: the exited descriptor is
    // removed with its pointer instead of accumulating per relaunch.
    store
        .attach_steward_executor_session(
            &authority,
            assistant_session(
                "steward-1",
                "project-a",
                "builtin.steward.executor",
                "Project Steward",
            ),
            "project-a",
            1,
            2,
        )
        .unwrap();
    store.mark_session_exited(&authority, "steward-1").unwrap();
    assert!(
        !store
            .sessions()
            .iter()
            .any(|session| session.id == "steward-1")
    );
    store
        .attach_steward_executor_session(
            &authority,
            assistant_session(
                "steward-2",
                "project-a",
                "builtin.steward.executor",
                "Project Steward",
            ),
            "project-a",
            1,
            3,
        )
        .unwrap();

    // Configuration replacement: the pointer moves off the old executor first;
    // its late terminal exit still removes the obsolete descriptor.
    let revision = store.revision();
    store
        .set_steward_configuration(
            &authority,
            steward_configuration("project-a", 2, true),
            revision,
        )
        .unwrap();
    store.mark_session_exited(&authority, "steward-2").unwrap();
    store
        .attach_steward_executor_session(
            &authority,
            assistant_session(
                "steward-3",
                "project-a",
                "builtin.steward.executor",
                "Project Steward",
            ),
            "project-a",
            2,
            4,
        )
        .unwrap();
    let steward_descriptors = store
        .sessions()
        .iter()
        .filter(|session| {
            session.process.template_ref.as_deref() == Some("builtin.steward.executor")
        })
        .map(|session| session.id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(steward_descriptors, ["steward-3"]);

    // Disable removes the last executor descriptor once it exits.
    let revision = store.revision();
    store
        .set_steward_configuration(
            &authority,
            steward_configuration("project-a", 3, false),
            revision,
        )
        .unwrap();
    store.mark_session_exited(&authority, "steward-3").unwrap();
    assert!(
        !store
            .sessions()
            .iter()
            .any(|session| session.process.template_ref.as_deref()
                == Some("builtin.steward.executor"))
    );

    // Ordinary exited Agent Sessions keep their explicit resume/close semantics.
    let ordinary = store
        .sessions()
        .iter()
        .find(|session| session.id == "ordinary")
        .expect("ordinary exited Agent descriptor is preserved");
    assert_eq!(ordinary.lifecycle_state, "exited");
    let _ = std::fs::remove_file(path);
}

#[test]
fn restart_reconcile_resumes_current_assistants_and_sweeps_only_obsolete_debris() {
    let path = std::env::temp_dir().join(format!(
        "termloop-store-assistant-debris-{}-{}.json",
        std::process::id(),
        termloop_platform::current_epoch_ms()
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    store.state.projects.push(project("project-a"));
    // Accumulated Steward debris from earlier replacement/restart cycles.
    for debris_id in ["steward-old-1", "steward-old-2"] {
        let mut debris = assistant_session(
            debris_id,
            "project-a",
            "builtin.steward.executor",
            debris_id,
        );
        debris.lifecycle_state = "exited".into();
        store.state.sessions.push(debris);
    }
    // Current assistants retain their exact logical Session and provider-native
    // conversation identities across the daemon epoch, even when a previous
    // daemon already observed their process exit.
    let mut live = assistant_session(
        "steward-live",
        "project-a",
        "builtin.assistant.activation",
        "Project Steward",
    );
    let steward_resume_ref = ResumeRef::for_provider(
        ResumeProvider::Claude,
        "123e4567-e89b-42d3-a456-426614174010".into(),
    )
    .unwrap();
    live.resume_ref = Some(steward_resume_ref.clone());
    live.lifecycle_state = "exited".into();
    store.state.sessions.push(live);
    let mut configuration = steward_configuration("project-a", 1, true);
    configuration.executor_session_id = Some("steward-live".into());
    store.state.steward_configurations.push(configuration);
    let mut running_ordinary = ordinary_agent_session("ordinary-running", "project-a");
    running_ordinary.lifecycle_state = "running".into();
    store.state.sessions.push(running_ordinary);
    let mut exited_ordinary = ordinary_agent_session("ordinary-exited", "project-a");
    exited_ordinary.lifecycle_state = "exited".into();
    store.state.sessions.push(exited_ordinary);
    // Every Agent Session carries exactly one readiness record; only the
    // running ordinary Agent had its conversation confirmed.
    store.state.agent_conversation_readiness = store
        .state
        .sessions
        .iter()
        .filter(|session| session.kind == SessionKind::Agent)
        .map(|session| AgentConversationReadinessRecord {
            session_id: session.id.clone(),
            readiness: if session.id == "ordinary-running" {
                AgentConversationReadiness::Resumable
            } else {
                AgentConversationReadiness::Unconfirmed
            },
            resume_after_restart: false,
            last_activity_at_epoch_ms: None,
        })
        .collect();

    store.reconcile_restart(&authority).unwrap();

    let mut remaining = store
        .sessions()
        .iter()
        .map(|session| session.id.as_str())
        .collect::<Vec<_>>();
    remaining.sort_unstable();
    assert_eq!(
        remaining,
        ["ordinary-exited", "ordinary-running", "steward-live"]
    );
    for session_id in ["ordinary-running", "steward-live"] {
        assert_eq!(
            store
                .sessions()
                .iter()
                .find(|session| session.id == session_id)
                .unwrap()
                .lifecycle_state,
            "resuming"
        );
    }
    assert_eq!(
        store
            .sessions()
            .iter()
            .find(|session| session.id == "steward-live")
            .and_then(|session| session.resume_ref.as_ref()),
        Some(&steward_resume_ref)
    );
    assert_eq!(
        store.steward_configurations()[0]
            .executor_session_id
            .as_deref(),
        Some("steward-live")
    );
    store
        .mark_session_resume_failed(
            &authority,
            "steward-live",
            ResumeFailureReason::StartupTimedOut,
        )
        .unwrap();
    assert_eq!(
        store.steward_configurations()[0]
            .executor_session_id
            .as_deref(),
        Some("steward-live"),
        "a failed resume must not authorize a fresh Steward conversation"
    );
    store.reconcile_restart(&authority).unwrap();
    assert_eq!(
        store
            .sessions()
            .iter()
            .find(|session| session.id == "steward-live")
            .unwrap()
            .lifecycle_state,
        "resumeFailed",
        "reconciliation must preserve the failed resume for Core's startup fallback"
    );
    assert_eq!(
        store.steward_configurations()[0]
            .executor_session_id
            .as_deref(),
        Some("steward-live")
    );
    let _ = std::fs::remove_file(path);
}
