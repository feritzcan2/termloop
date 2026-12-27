use super::*;
use termloop_domain::{SessionKind, TaskStatus, TaskSuspensionReason};

fn canonical(path: &Path) -> String {
    termloop_platform::canonical_existing_directory_path(path)
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

fn insert_live_session(fixture: &mut Fixture, id: &str, kind: SessionKind, cwd: &str) {
    insert_live_session_from(fixture, id, kind, cwd, "builtin.agent.interactive");
}

fn insert_live_session_from(
    fixture: &mut Fixture,
    id: &str,
    kind: SessionKind,
    cwd: &str,
    agent_template: &str,
) {
    let agent = kind == SessionKind::Agent;
    fixture
        .runtime
        .store
        .insert_session(
            &fixture.runtime.write_authority,
            termloop_domain::SessionRecord {
                launch_selection: Default::default(),
                id: id.into(),
                project_id: fixture.project_id.clone(),
                name: Some(id.into()),
                kind,
                process: termloop_domain::ProcessDescriptor {
                    program: if agent { "codex" } else { "zsh" }.into(),
                    args: vec![],
                    cwd: cwd.into(),
                    agent_id: agent.then(|| "codex".into()),
                    template_ref: agent.then(|| agent_template.into()),
                    template_version: agent.then_some(1),
                },
                lifecycle_state: "running".into(),
                runtime_epoch: 1,
                archived_at_epoch_ms: None,
                ask_to_source_session_id: None,
                fork_source_session_id: None,
                run_configuration_id: None,
                improver_target: None,
                ask_to_continuation: None,
                resume_ref: if agent {
                    termloop_domain::ResumeRef::for_provider(
                        termloop_domain::ResumeProvider::Codex,
                        format!("00000000-0000-4000-8000-{:012}", id.len()),
                    )
                } else {
                    None
                },
                resume_launch_guard: None,
                resume_failure: None,
                naming: Default::default(),
                hidden_in_archive: false,
            },
        )
        .unwrap();
    let (program, args) = termloop_platform::default_shell();
    fixture
        .runtime
        .terminal
        .spawn(termloop_terminal::PtySpawnSpec {
            session_id: id.into(),
            runtime_epoch: 1,
            program,
            args,
            cwd: cwd.into(),
            environment: termloop_platform::LaunchEnvironment::os_baseline(),
            recent_output_replay: false,
        })
        .unwrap();
}

fn live(fixture: &Fixture, session_id: &str) -> bool {
    fixture
        .runtime
        .terminal
        .contains_session(session_id)
        .unwrap()
}

fn session<'a>(fixture: &'a Fixture, session_id: &str) -> &'a termloop_domain::SessionRecord {
    fixture
        .runtime
        .store
        .sessions()
        .iter()
        .find(|session| session.id == session_id)
        .unwrap()
}

#[test]
fn close_parks_task_agents_and_reopen_resumes_them_in_the_retained_checkout() {
    let mut fixture = Fixture::new();
    let (task_id, destination, _, _) = provision_cleanup_fixture(&mut fixture);
    let worktree_cwd = canonical(&destination);
    let project_cwd = canonical(&fixture.project_directory);
    insert_live_session(
        &mut fixture,
        "task-agent",
        SessionKind::Agent,
        &worktree_cwd,
    );
    insert_live_session(
        &mut fixture,
        "task-shell",
        SessionKind::Terminal,
        &worktree_cwd,
    );
    insert_live_session(
        &mut fixture,
        "project-agent",
        SessionKind::Agent,
        &project_cwd,
    );

    let closed = fixture
        .runtime
        .close_task(json!({ "taskId": task_id }))
        .unwrap();

    assert_eq!(closed["status"], "closed");
    assert!(destination.exists(), "close has no filesystem effect");
    assert!(!live(&fixture, "task-agent"));
    assert!(
        live(&fixture, "task-shell"),
        "generic terminals keep running"
    );
    assert!(
        live(&fixture, "project-agent"),
        "only the Task's Agents stop"
    );
    assert_eq!(session(&fixture, "task-agent").lifecycle_state, "exited");
    let suspensions = fixture.runtime.store.task_archive_suspensions();
    assert_eq!(suspensions.len(), 1);
    assert_eq!(suspensions[0].session_id, "task-agent");
    assert_eq!(suspensions[0].reason, TaskSuspensionReason::Closed);
    assert!(
        !fixture
            .runtime
            .list_sessions()
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .any(|session| session["id"] == "task-agent")
    );
    assert!(!fixture.runtime.pending_task_closes.contains_key(&task_id));

    let (reopened, resume_session_ids) = fixture
        .runtime
        .reopen_task_with_resume_plan(json!({ "taskId": task_id }))
        .unwrap();
    assert_eq!(reopened["status"], "open");
    assert_eq!(resume_session_ids, vec!["task-agent".to_owned()]);
    assert!(fixture.runtime.store.task_archive_suspensions().is_empty());
    let agent = session(&fixture, "task-agent");
    assert_eq!(agent.process.cwd, worktree_cwd);
    assert_eq!(
        agent.resume_failure,
        Some(termloop_domain::ResumeFailureReason::DaemonInterrupted),
    );
}

#[test]
fn close_without_live_task_agents_only_changes_status() {
    let mut fixture = Fixture::new();
    let task = fixture.create_task("No agents", Value::Null);
    let task_id = task["id"].as_str().unwrap().to_owned();

    let closed = fixture
        .runtime
        .close_task(json!({ "taskId": task_id }))
        .unwrap();
    assert_eq!(closed["status"], "closed");
    assert!(fixture.runtime.store.task_archive_suspensions().is_empty());
    let repeated = fixture
        .runtime
        .close_task(json!({ "taskId": task_id }))
        .unwrap();
    assert_eq!(repeated["status"], "closed");
}

#[test]
fn reopen_after_checkout_cleanup_resumes_close_parked_agent_from_project_root() {
    let mut fixture = Fixture::new();
    let (task_id, destination, proof_id, generation) = provision_cleanup_fixture(&mut fixture);
    let worktree_cwd = canonical(&destination);
    let project_cwd = canonical(&fixture.project_directory);
    insert_live_session(
        &mut fixture,
        "task-agent",
        SessionKind::Agent,
        &worktree_cwd,
    );
    fixture
        .runtime
        .close_task(json!({ "taskId": task_id }))
        .unwrap();

    let cleanup = fixture
        .runtime
        .inspect_task_worktree_cleanup(json!({ "taskId": task_id }))
        .unwrap();
    assert_eq!(cleanup["decision"], "allowed");
    fixture
        .runtime
        .cleanup_task_worktree(cleanup_params(
            &task_id,
            &Uuid::new_v4().to_string(),
            &proof_id,
            generation,
        ))
        .unwrap();
    assert!(!destination.exists());

    let (_, resume_session_ids) = fixture
        .runtime
        .reopen_task_with_resume_plan(json!({ "taskId": task_id }))
        .unwrap();
    assert_eq!(resume_session_ids, vec!["task-agent".to_owned()]);
    assert_eq!(session(&fixture, "task-agent").process.cwd, project_cwd);
}

#[test]
fn closed_task_archives_restores_and_deletes_with_its_parked_agents() {
    let mut fixture = Fixture::new();
    let (task_id, _, proof_id, generation) = provision_cleanup_fixture(&mut fixture);
    let worktree_cwd = fixture
        .runtime
        .store
        .tasks()
        .iter()
        .find(|task| task.id == task_id)
        .and_then(|task| task.worktree.as_ref())
        .map(|binding| canonical(Path::new(&binding.path)))
        .unwrap();
    insert_live_session(
        &mut fixture,
        "task-agent",
        SessionKind::Agent,
        &worktree_cwd,
    );
    fixture
        .runtime
        .close_task(json!({ "taskId": task_id }))
        .unwrap();

    let preview = fixture
        .runtime
        .inspect_task_archive(json!({ "taskId": task_id }))
        .unwrap();
    assert_eq!(preview["can_archive"], true);
    assert!(preview["sessions"].as_array().unwrap().is_empty());
    fixture
        .runtime
        .archive_task(json!({
            "taskId": task_id,
            "operationId": Uuid::new_v4().to_string(),
            "archiveTicket": preview["archive_ticket"],
        }))
        .unwrap();
    let restored = fixture
        .runtime
        .restore_task(json!({ "taskId": task_id }))
        .unwrap();
    assert_eq!(restored["restored_session_count"], 0);
    assert_eq!(restored["task"]["status"], "closed");
    assert_eq!(
        fixture.runtime.store.task_archive_suspensions()[0].reason,
        TaskSuspensionReason::Closed,
        "restore leaves close-parked Agents for reopen",
    );

    fixture
        .runtime
        .cleanup_task_worktree(cleanup_params(
            &task_id,
            &Uuid::new_v4().to_string(),
            &proof_id,
            generation,
        ))
        .unwrap();
    fixture
        .runtime
        .delete_task(json!({ "taskId": task_id }))
        .unwrap();
    assert!(fixture.runtime.store.tasks().is_empty());
    assert!(fixture.runtime.store.sessions().is_empty());
    assert!(fixture.runtime.store.task_archive_suspensions().is_empty());
}

#[test]
fn archive_stops_a_live_ask_to_helper_and_restore_does_not_resume_it() {
    let mut fixture = Fixture::new();
    let (task_id, _, _, _) = provision_cleanup_fixture(&mut fixture);
    let worktree_cwd = fixture
        .runtime
        .store
        .tasks()
        .iter()
        .find(|task| task.id == task_id)
        .and_then(|task| task.worktree.as_ref())
        .map(|binding| canonical(Path::new(&binding.path)))
        .unwrap();
    insert_live_session_from(
        &mut fixture,
        "helper",
        SessionKind::Agent,
        &worktree_cwd,
        "builtin.agent.ask-to-helper",
    );

    let preview = fixture
        .runtime
        .inspect_task_archive(json!({ "taskId": task_id }))
        .unwrap();
    assert_eq!(preview["can_archive"], true, "{preview}");
    assert_eq!(preview["sessions"][0]["session_id"], "helper");
    assert_eq!(
        preview["sessions"][0]["disposition"],
        "willPreservePlaceholder"
    );
    fixture
        .runtime
        .archive_task(json!({
            "taskId": task_id,
            "operationId": Uuid::new_v4().to_string(),
            "archiveTicket": preview["archive_ticket"],
        }))
        .unwrap();
    assert!(!live(&fixture, "helper"));
    assert_eq!(session(&fixture, "helper").lifecycle_state, "exited");

    let restored = fixture
        .runtime
        .restore_task(json!({ "taskId": task_id }))
        .unwrap();
    assert_eq!(restored["restored_session_count"], 1);
    assert!(
        restored["resume_session_ids"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn exit_reconciled_mid_close_does_not_open_a_continuation_shell() {
    let mut fixture = Fixture::new();
    let (task_id, destination, _, _) = provision_cleanup_fixture(&mut fixture);
    let worktree_cwd = canonical(&destination);
    insert_live_session(
        &mut fixture,
        "task-agent",
        SessionKind::Agent,
        &worktree_cwd,
    );

    let TaskClosePreparation::Retire(plan) = fixture
        .runtime
        .prepare_task_close(json!({ "taskId": task_id }))
        .unwrap()
    else {
        panic!("a live Task Agent must be retired");
    };
    assert_eq!(plan.session_ids(), vec!["task-agent".to_owned()]);
    assert!(matches!(
        fixture.runtime.prepare_task_close(json!({ "taskId": task_id })),
        Err(CoreError::InvalidParams(reason)) if reason == "taskCloseInProgress"
    ));
    drop(fixture.runtime.detach_task_close_runtimes(&plan));
    fixture.runtime.terminal.terminate("task-agent").unwrap();
    let reconciled =
        fixture
            .runtime
            .reconcile_exited_sessions(vec![termloop_terminal::ReapedTerminal {
                session_id: "task-agent".into(),
                runtime_epoch: 1,
                exit_code: 0,
            }]);
    assert!(reconciled.errors.is_empty());
    assert!(!live(&fixture, "task-agent"));

    let closed = fixture.runtime.complete_task_close(plan).unwrap();
    assert_eq!(closed["status"], "closed");
    assert!(!live(&fixture, "task-agent"));
    assert_eq!(
        fixture.runtime.store.task_archive_suspensions()[0].prior_lifecycle_state,
        "running",
    );
}

fn cleanup_request(removal: TaskCloseRemoval) -> Value {
    match removal {
        TaskCloseRemoval::Cleanup(request) => request,
        other => panic!("close chose {other:?} instead of removing the checkout"),
    }
}

/// Close always removes the checkout. It discards build output Git ignores,
/// which is regenerated, and nothing else.
#[test]
fn close_removal_discards_ignored_build_output_and_removes_the_checkout() {
    let mut fixture = Fixture::new();
    let (task_id, destination, _, _) = provision_cleanup_fixture(&mut fixture);
    let exclude = fixture.project_directory.join(".git/info/exclude");
    std::fs::create_dir_all(exclude.parent().unwrap()).unwrap();
    std::fs::write(&exclude, "target/\n").unwrap();
    std::fs::create_dir_all(destination.join("target")).unwrap();
    std::fs::write(destination.join("target/build.out"), "generated\n").unwrap();

    let preview = fixture
        .runtime
        .inspect_task_worktree_cleanup(json!({ "taskId": task_id }))
        .unwrap();
    let request = fixture
        .runtime
        .task_close_removal(&task_id, &preview, false, &TaskCloseConsent::default())
        .map(cleanup_request)
        .unwrap();
    assert_eq!(request["cleanupMode"], "discardCheckoutContent");
    assert_eq!(
        request["acknowledgedContentBlockers"],
        json!(["ignoredContent"])
    );
    let cleanup = fixture.runtime.cleanup_task_worktree(request).unwrap();
    assert_eq!(cleanup["outcome"], "removed");
    assert!(!destination.exists());
}

#[test]
fn close_removal_refuses_work_only_the_person_may_discard() {
    let mut fixture = Fixture::new();
    let (task_id, destination, _, _) = provision_cleanup_fixture(&mut fixture);
    std::fs::write(destination.join("notes.txt"), "unsaved work\n").unwrap();

    let preview = fixture
        .runtime
        .inspect_task_worktree_cleanup(json!({ "taskId": task_id }))
        .unwrap();
    let refused =
        fixture
            .runtime
            .task_close_removal(&task_id, &preview, true, &TaskCloseConsent::default());
    assert!(matches!(
        refused,
        Err(CoreError::WorktreeCleanupRefused { ref blockers, .. })
            if blockers == &[termloop_domain::WorktreeCleanupBlocker::UntrackedContent]
    ));
    assert!(destination.join("notes.txt").exists());
}

#[test]
fn close_removal_disregards_attached_agents_only_while_archive_will_park_them() {
    let mut fixture = Fixture::new();
    let (task_id, _, proof_id, generation) = provision_cleanup_fixture(&mut fixture);
    let preview = json!({
        "managed_worktree_operation_id": proof_id,
        "worktree_generation": generation,
        "blockers": ["sessionAttached"],
    });
    let request = fixture
        .runtime
        .task_close_removal(&task_id, &preview, true, &TaskCloseConsent::default())
        .map(cleanup_request)
        .unwrap();
    assert_eq!(request["cleanupMode"], "safe");
    assert!(matches!(
        fixture
            .runtime
            .task_close_removal(&task_id, &preview, false, &TaskCloseConsent::default()),
        Err(CoreError::WorktreeCleanupRefused { .. })
    ));
}

#[test]
fn close_removal_resumes_a_failed_removal_with_its_journaled_intent() {
    let mut fixture = Fixture::new();
    let (task_id, _, proof_id, generation) = provision_cleanup_fixture(&mut fixture);
    let failed_operation_id = Uuid::new_v4().to_string();
    let _removal = prepare_cleanup_removal(
        &mut fixture,
        json!({
            "operationId": failed_operation_id,
            "taskId": task_id,
            "expectedManagedWorktreeOperationId": proof_id,
            "expectedWorktreeGeneration": generation,
            "cleanupMode": "discardCheckoutContent",
            "acknowledgedContentBlockers": ["untrackedContent", "ignoredContent"],
        }),
    );
    fixture
        .runtime
        .store
        .fail_task_worktree_cleanup(
            &fixture.runtime.write_authority,
            &task_id,
            &failed_operation_id,
            termloop_domain::WorktreeCleanupFailure {
                kind: WorktreeCleanupFailureKind::Timeout,
                blockers: vec![],
            },
            termloop_platform::current_epoch_ms(),
        )
        .unwrap();
    let preview = json!({
        "managed_worktree_operation_id": proof_id,
        "worktree_generation": generation,
        "blockers": ["trackedChanges"],
    });
    let request = fixture
        .runtime
        .task_close_removal(&task_id, &preview, false, &TaskCloseConsent::default())
        .map(cleanup_request)
        .unwrap();
    assert_eq!(request["operationId"], failed_operation_id);
    assert_eq!(request["cleanupMode"], "discardCheckoutContent");
    assert_eq!(
        request["acknowledgedContentBlockers"],
        json!(["untrackedContent", "ignoredContent"])
    );
}

/// A checkout that is already gone cannot be removed, so close forgets its
/// binding instead, and does so after archive too: archived cleanup and stale
/// resolution both finish closing an archived Task.
#[test]
fn close_removal_forgets_a_stale_binding_even_once_archived() {
    let mut fixture = Fixture::new();
    let (task_id, destination, proof_id, generation) = provision_cleanup_fixture(&mut fixture);
    let canonical_destination =
        termloop_platform::canonical_existing_directory_path(&destination).unwrap();
    fixture
        .runtime
        .close_task(json!({ "taskId": task_id }))
        .unwrap();
    let archive = fixture
        .runtime
        .inspect_task_archive(json!({ "taskId": task_id }))
        .unwrap();
    fixture
        .runtime
        .archive_task(json!({
            "taskId": task_id,
            "operationId": Uuid::new_v4().to_string(),
            "archiveTicket": archive["archive_ticket"],
        }))
        .unwrap();
    std::fs::remove_dir_all(&destination).unwrap();
    std::fs::remove_dir_all(fixture.project_directory.join(".git")).unwrap();

    let preview = fixture
        .runtime
        .inspect_task_worktree_cleanup(json!({ "taskId": task_id }))
        .unwrap();
    let TaskCloseRemoval::ForgetStaleBinding(request) = fixture
        .runtime
        .task_close_removal(&task_id, &preview, false, &TaskCloseConsent::default())
        .unwrap()
    else {
        panic!("close tried to remove a checkout that is already gone");
    };
    assert_eq!(request["expectedManagedWorktreeOperationId"], proof_id);
    assert_eq!(request["expectedWorktreeGeneration"], generation);
    assert_eq!(request["targetPath"], json!(canonical_destination));

    let TaskWorktreeStaleResolutionPlanning::Observe(plan) = fixture
        .runtime
        .plan_task_worktree_stale_forget(request)
        .unwrap()
    else {
        panic!("forget unexpectedly replayed");
    };
    let TaskWorktreeStaleResolutionProgress::Revalidate(step) = fixture
        .runtime
        .begin_task_worktree_stale_resolution(plan.observe().unwrap())
        .unwrap()
    else {
        panic!("record-only forget skipped final tuple validation");
    };
    let task = fixture
        .runtime
        .apply_task_worktree_stale_forget(step.observe())
        .unwrap();
    assert!(task["worktree"].is_null());
    assert!(task["archived_at_epoch_ms"].is_number());
}

/// A reviewed close discards exactly the content the person acknowledged, and
/// never content they did not see.
#[test]
fn close_removal_discards_only_the_content_the_person_acknowledged() {
    let mut fixture = Fixture::new();
    let (task_id, destination, proof_id, generation) = provision_cleanup_fixture(&mut fixture);
    std::fs::write(destination.join("notes.txt"), "draft\n").unwrap();
    let preview = fixture
        .runtime
        .inspect_task_worktree_cleanup(json!({ "taskId": task_id }))
        .unwrap();

    let acknowledged_other = TaskCloseConsent::from_params(&json!({
        "taskId": task_id,
        "acknowledgedContentBlockers": ["trackedChanges"],
    }))
    .unwrap();
    assert!(matches!(
        fixture
            .runtime
            .task_close_removal(&task_id, &preview, false, &acknowledged_other),
        Err(CoreError::WorktreeCleanupRefused { ref blockers, .. })
            if blockers == &[termloop_domain::WorktreeCleanupBlocker::UntrackedContent]
    ));

    let reviewed = TaskCloseConsent::from_params(&json!({
        "taskId": task_id,
        "expectedManagedWorktreeOperationId": proof_id,
        "expectedWorktreeGeneration": generation,
        "acknowledgedContentBlockers": ["untrackedContent"],
    }))
    .unwrap();
    let request = fixture
        .runtime
        .task_close_removal(&task_id, &preview, false, &reviewed)
        .map(cleanup_request)
        .unwrap();
    assert_eq!(request["cleanupMode"], "discardCheckoutContent");
    assert_eq!(
        request["acknowledgedContentBlockers"],
        json!(["untrackedContent"])
    );
    let cleanup = fixture.runtime.cleanup_task_worktree(request).unwrap();
    assert_eq!(cleanup["outcome"], "removed");
    assert!(!destination.exists());
}

#[test]
fn close_removal_refuses_a_checkout_other_than_the_one_reviewed() {
    let mut fixture = Fixture::new();
    let (task_id, destination, proof_id, generation) = provision_cleanup_fixture(&mut fixture);
    let preview = fixture
        .runtime
        .inspect_task_worktree_cleanup(json!({ "taskId": task_id }))
        .unwrap();
    let reviewed_earlier = TaskCloseConsent::from_params(&json!({
        "taskId": task_id,
        "expectedManagedWorktreeOperationId": proof_id,
        "expectedWorktreeGeneration": generation + 1,
    }))
    .unwrap();
    assert!(matches!(
        fixture
            .runtime
            .task_close_removal(&task_id, &preview, true, &reviewed_earlier),
        Err(CoreError::ManagedWorktreeProofChanged { current_worktree_generation, .. })
            if current_worktree_generation == generation
    ));
    assert!(destination.exists());
}

#[test]
fn close_consent_rejects_a_partial_or_malformed_review() {
    for params in [
        json!({ "taskId": "task", "expectedManagedWorktreeOperationId": "proof" }),
        json!({ "taskId": "task", "expectedManagedWorktreeOperationId": 3, "expectedWorktreeGeneration": 1 }),
        json!({ "taskId": "task", "acknowledgedContentBlockers": ["notABlocker"] }),
        json!({ "taskId": "task", "acknowledgeUnverifiedDirectoryDeletion": "yes" }),
    ] {
        assert!(
            matches!(
                TaskCloseConsent::from_params(&params),
                Err(CoreError::InvalidParams(_))
            ),
            "{params}"
        );
    }
    assert_eq!(
        TaskCloseConsent::from_params(&json!({ "taskId": "task" })).unwrap(),
        TaskCloseConsent::default()
    );
}

/// A checkout still being created would attach to the Task after close found
/// nothing to remove, so close waits for provisioning to finish or be
/// dismissed.
#[test]
fn close_is_refused_while_the_checkout_is_being_created() {
    let mut fixture = Fixture::new();
    let runner = GitRunner::discover().unwrap();
    termloop_gitio::test_support::initialize_repository(&runner, &fixture.project_directory)
        .unwrap();
    let task = fixture.create_task("Close during provisioning", Value::Null);
    let task_id = task["id"].as_str().unwrap().to_owned();
    let destination = fixture
        .project_directory
        .with_file_name(format!("close-during-provisioning-{}", Uuid::new_v4()));
    let operation = reserve_create_operation(
        &mut fixture,
        &runner,
        &task_id,
        &destination,
        "feature/close-during-provisioning",
    );
    let revision = fixture.runtime.state_revision();

    for refused in [
        fixture.runtime.task_close_checkout(&task_id).map(drop),
        fixture
            .runtime
            .handle("task.close", json!({ "taskId": task_id }))
            .map(drop),
    ] {
        assert!(matches!(
            refused,
            Err(CoreError::ProvisioningAlreadyInProgress { ref operation_id })
                if *operation_id == operation.operation_id
        ));
    }
    assert_eq!(fixture.runtime.state_revision(), revision);
    assert_eq!(fixture.runtime.store.tasks()[0].status, TaskStatus::Open);
}

/// An unverified stale folder is deleted only when the person chose that;
/// otherwise close only forgets the binding and leaves the folder alone.
#[test]
fn close_removal_deletes_a_stale_folder_only_when_the_person_chose_it() {
    let fixture = Fixture::new();
    let stale = |disposal: &str| {
        json!({
            "managed_worktree_operation_id": "proof",
            "worktree_generation": 4,
            "target_path": "/elsewhere/checkout",
            "blockers": ["orphanedManagedDirectory"],
            "stale_resolution": { "forget_status": "available", "disposal_status": disposal },
        })
    };
    let chose_deletion = TaskCloseConsent::from_params(&json!({
        "taskId": "task",
        "acknowledgeUnverifiedDirectoryDeletion": true,
    }))
    .unwrap();
    let removal = |preview: &Value, agents_will_park, consent: &TaskCloseConsent| {
        fixture
            .runtime
            .task_close_removal("task", preview, agents_will_park, consent)
            .unwrap()
    };

    let TaskCloseRemoval::DiscardStaleDirectory(request) =
        removal(&stale("available"), false, &chose_deletion)
    else {
        panic!("close kept a folder the person chose to delete");
    };
    assert_eq!(request["acknowledgeUnverifiedDirectoryDeletion"], true);
    assert_eq!(request["targetPath"], "/elsewhere/checkout");
    assert_eq!(request["expectedWorktreeGeneration"], 4);
    // Archive parks the attached Agents before the folder is deleted.
    assert!(matches!(
        removal(&stale("sessionRetirementRequired"), true, &chose_deletion),
        TaskCloseRemoval::DiscardStaleDirectory(_)
    ));
    // An Agent still attached after archive keeps the folder, and close says
    // so instead of quietly forgetting a folder the person chose to delete.
    assert!(matches!(
        fixture.runtime.task_close_removal(
            "task",
            &stale("sessionRetirementRequired"),
            false,
            &chose_deletion
        ),
        Err(CoreError::WorktreeCleanupRefused { ref blockers, .. })
            if blockers == &[termloop_domain::WorktreeCleanupBlocker::SessionAttached]
    ));
    assert!(matches!(
        removal(&stale("available"), false, &TaskCloseConsent::default()),
        TaskCloseRemoval::ForgetStaleBinding(_)
    ));
}
