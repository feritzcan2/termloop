use super::*;

#[test]
fn session_archive_journal_commits_marker_and_process_retirement_atomically() {
    let path = std::env::temp_dir().join(format!(
        "termloop-store-session-archive-{}-{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    store
        .insert_project(
            &authority,
            ProjectRecord {
                id: "project-session-archive".into(),
                name: "Project".into(),
                folder_path: "/repo".into(),
            },
        )
        .unwrap();
    store
        .insert_session(
            &authority,
            SessionRecord {
                id: "agent-archive".into(),
                project_id: "project-session-archive".into(),
                name: Some("Agent".into()),
                kind: SessionKind::Agent,
                process: ProcessDescriptor {
                    program: "codex".into(),
                    args: vec![],
                    cwd: "/repo".into(),
                    agent_id: Some("codex".into()),
                    template_ref: Some("builtin.agent.interactive".into()),
                    template_version: Some(1),
                },
                lifecycle_state: "running".into(),
                runtime_epoch: 7,
                archived_at_epoch_ms: None,
                ask_to_source_session_id: None,
                fork_source_session_id: None,
                run_configuration_id: None,
                improver_target: None,
                ask_to_continuation: None,
                resume_ref: ResumeRef::for_provider(ResumeProvider::Codex, "thread-7".into()),
                resume_launch_guard: None,
                resume_failure: None,
                launch_selection: Default::default(),
                naming: Default::default(),
                hidden_in_archive: false,
            },
        )
        .unwrap();
    store
        .begin_session_archive(
            &authority,
            termloop_domain::SessionArchiveOperation {
                operation_id: "session-archive-operation".into(),
                session_id: "agent-archive".into(),
                project_id: "project-session-archive".into(),
                runtime_epoch: 7,
                state: termloop_domain::SessionArchiveOperationState::Prepared,
                requested_at_epoch_ms: 10,
            },
        )
        .unwrap();
    assert_eq!(store.sessions()[0].lifecycle_state, "running");
    assert_eq!(store.sessions()[0].archived_at_epoch_ms, None);
    assert_eq!(store.session_archive_operations().len(), 1);

    let archived = store
        .commit_session_archive(&authority, "agent-archive", "session-archive-operation", 20)
        .unwrap();
    assert_eq!(archived.lifecycle_state, "exited");
    assert_eq!(archived.archived_at_epoch_ms, Some(20));
    assert!(store.session_archive_operations().is_empty());

    let reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.sessions()[0].archived_at_epoch_ms, Some(20));
    assert!(reopened.session_archive_operations().is_empty());
    let _ = std::fs::remove_file(path);
}

#[test]
fn archive_commit_and_restore_replace_one_bounded_current_state_atomically() {
    let path = std::env::temp_dir().join(format!(
        "termloop-store-archive-{}-{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    store
        .insert_project(
            &authority,
            ProjectRecord {
                id: "project-cleanup".into(),
                name: "Project".into(),
                folder_path: "/repo".into(),
            },
        )
        .unwrap();
    insert_cleanup_task(&mut store, &authority, "task-archive");
    let proof = provision_cleanup_task(
        &mut store,
        &authority,
        "task-archive",
        "provision-archive",
        1,
    );
    for id in ["agent-a", "agent-b"] {
        store
            .insert_session(
                &authority,
                SessionRecord {
                    id: id.into(),
                    project_id: "project-cleanup".into(),
                    name: Some(id.into()),
                    kind: SessionKind::Agent,
                    process: ProcessDescriptor {
                        program: "codex".into(),
                        args: vec![],
                        cwd: proof.registered_worktree_path.clone(),
                        agent_id: Some("codex".into()),
                        template_ref: None,
                        template_version: None,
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
                        ResumeProvider::Codex,
                        format!(
                            "00000000-0000-4000-8000-00000000000{}",
                            if id == "agent-a" { "1" } else { "2" }
                        ),
                    ),
                    resume_launch_guard: None,
                    resume_failure: None,
                    launch_selection: Default::default(),
                    naming: Default::default(),
                    hidden_in_archive: false,
                },
            )
            .unwrap();
    }
    let operation = termloop_domain::TaskArchiveOperation {
        operation_id: "archive-operation".into(),
        task_id: "task-archive".into(),
        project_id: "project-cleanup".into(),
        worktree_path: Some(proof.registered_worktree_path),
        worktree_generation: proof.worktree_generation,
        targets: ["agent-a", "agent-b"]
            .into_iter()
            .map(|id| termloop_domain::TaskArchiveTarget {
                session_id: id.into(),
                runtime_epoch: 1,
                prior_lifecycle_state: "running".into(),
                prior_resume_failure: None,
                was_live_agent: true,
            })
            .collect(),
        state: termloop_domain::TaskArchiveOperationState::Prepared,
    };
    store.begin_task_archive(&authority, operation).unwrap();
    store
        .commit_task_archive(&authority, "task-archive", "archive-operation", 100)
        .unwrap();
    assert_eq!(store.tasks()[0].archived_at_epoch_ms, Some(100));
    assert_eq!(store.tasks()[0].status, TaskStatus::Closed);
    assert!(store.task_archive_operations().is_empty());
    assert_eq!(store.task_archive_suspensions().len(), 2);
    assert!(
        store
            .sessions()
            .iter()
            .all(|session| session.lifecycle_state == "exited")
    );

    let resumable = store
        .restore_task_archive(
            &authority,
            "task-archive",
            &["agent-a".into(), "agent-b".into()],
            200,
        )
        .unwrap();
    assert_eq!(resumable, vec!["agent-a", "agent-b"]);
    assert_eq!(store.tasks()[0].archived_at_epoch_ms, None);
    assert!(store.task_archive_suspensions().is_empty());
    assert!(store.sessions().iter().all(|session| {
        session.lifecycle_state == "resumeFailed"
            && session.resume_failure == Some(ResumeFailureReason::DaemonInterrupted)
    }));
    let reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.tasks()[0].archived_at_epoch_ms, None);
    let _ = std::fs::remove_file(path);
}

#[test]
fn close_parks_retired_agents_durably_and_reopen_consumes_them() {
    let path = std::env::temp_dir().join(format!(
        "termloop-store-close-park-{}-{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    store
        .insert_project(
            &authority,
            ProjectRecord {
                id: "project-cleanup".into(),
                name: "Project".into(),
                folder_path: "/repo".into(),
            },
        )
        .unwrap();
    insert_cleanup_task(&mut store, &authority, "task-close");
    let proof = provision_cleanup_task(&mut store, &authority, "task-close", "provision-close", 1);
    store
        .insert_session(
            &authority,
            SessionRecord {
                id: "agent-close".into(),
                project_id: "project-cleanup".into(),
                name: Some("Agent".into()),
                kind: SessionKind::Agent,
                process: ProcessDescriptor {
                    program: "codex".into(),
                    args: vec![],
                    cwd: proof.registered_worktree_path.clone(),
                    agent_id: Some("codex".into()),
                    template_ref: None,
                    template_version: None,
                },
                lifecycle_state: "running".into(),
                runtime_epoch: 3,
                archived_at_epoch_ms: None,
                ask_to_source_session_id: None,
                fork_source_session_id: None,
                run_configuration_id: None,
                improver_target: None,
                ask_to_continuation: None,
                resume_ref: ResumeRef::for_provider(ResumeProvider::Codex, "thread-close".into()),
                resume_launch_guard: None,
                resume_failure: None,
                launch_selection: Default::default(),
                naming: Default::default(),
                hidden_in_archive: false,
            },
        )
        .unwrap();
    let target = |runtime_epoch| termloop_domain::TaskArchiveTarget {
        session_id: "agent-close".into(),
        runtime_epoch,
        prior_lifecycle_state: "running".into(),
        prior_resume_failure: None,
        was_live_agent: true,
    };
    let revision = store.revision();
    assert!(matches!(
        store.close_task_with_suspended_sessions(&authority, "task-close", &[target(2)], 50),
        Err(StoreError::ConstraintViolation)
    ));
    assert!(matches!(
        store.close_task_with_suspended_sessions(
            &authority,
            "task-close",
            &[target(3), target(3)],
            50,
        ),
        Err(StoreError::ConstraintViolation)
    ));
    assert_eq!(store.revision(), revision);

    let closed = store
        .close_task_with_suspended_sessions(&authority, "task-close", &[target(3)], 50)
        .unwrap();
    assert_eq!(closed.status, TaskStatus::Closed);
    let reopened_store = Store::open(&path).unwrap();
    assert_eq!(reopened_store.sessions()[0].lifecycle_state, "exited");
    assert_eq!(
        reopened_store.task_archive_suspensions()[0].reason,
        termloop_domain::TaskSuspensionReason::Closed,
    );
    assert!(matches!(
        store.close_task_with_suspended_sessions(&authority, "task-close", &[target(3)], 60),
        Err(StoreError::ConstraintViolation)
    ));

    // An archive in the same millisecond as the close must not let restore
    // consume the close-parked Agent; it stays parked for reopen.
    store
        .begin_task_archive(
            &authority,
            termloop_domain::TaskArchiveOperation {
                operation_id: "archive-closed".into(),
                task_id: "task-close".into(),
                project_id: "project-cleanup".into(),
                worktree_path: Some(proof.registered_worktree_path.clone()),
                worktree_generation: proof.worktree_generation,
                targets: vec![],
                state: termloop_domain::TaskArchiveOperationState::Prepared,
            },
        )
        .unwrap();
    store
        .commit_task_archive(&authority, "task-close", "archive-closed", 50)
        .unwrap();
    assert!(matches!(
        store.restore_task_archive(&authority, "task-close", &["agent-close".into()], 55),
        Err(StoreError::ConstraintViolation)
    ));
    assert!(
        store
            .restore_task_archive(&authority, "task-close", &[], 55)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store.task_archive_suspensions()[0].reason,
        termloop_domain::TaskSuspensionReason::Closed,
    );

    let (reopened, resumable) = store
        .reopen_task_with_suspended_sessions(&authority, "task-close", 70)
        .unwrap();
    assert_eq!(reopened.status, TaskStatus::Open);
    assert_eq!(resumable, vec!["agent-close".to_owned()]);
    assert!(store.task_archive_suspensions().is_empty());
    assert_eq!(
        store.sessions()[0].process.cwd,
        proof.registered_worktree_path
    );
    let _ = std::fs::remove_file(path);
}

#[test]
fn loading_state_closes_a_task_archived_while_open() {
    let path = std::env::temp_dir().join(format!(
        "termloop-store-archived-open-{}-{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    store
        .insert_project(
            &authority,
            ProjectRecord {
                id: "project-cleanup".into(),
                name: "Project".into(),
                folder_path: "/repo".into(),
            },
        )
        .unwrap();
    insert_cleanup_task(&mut store, &authority, "task-archived-open");
    insert_cleanup_task(&mut store, &authority, "task-active");
    drop(store);
    let mut written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for task in written["tasks"].as_array_mut().unwrap() {
        if task["id"] == "task-archived-open" {
            task["archived_at_epoch_ms"] = serde_json::json!(100);
        }
        assert_eq!(task["status"], "open");
    }
    std::fs::write(&path, serde_json::to_vec(&written).unwrap()).unwrap();

    let reopened = Store::open(&path).unwrap();
    let status = |id: &str| {
        reopened
            .tasks()
            .iter()
            .find(|task| task.id == id)
            .unwrap()
            .status
    };
    assert_eq!(status("task-archived-open"), TaskStatus::Closed);
    assert_eq!(status("task-active"), TaskStatus::Open);
    let _ = std::fs::remove_file(path);
}
