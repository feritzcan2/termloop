use super::*;
use termloop_domain::{
    IssueLink, IssueLinkProvider, IssueLinkSyncAuthority, ProjectRecord, TaskSourceBoardSelection,
    TaskSourceBranchNaming, TaskSourceConfiguration, TaskSourceImportPolicy, TaskSourceProvider,
    TaskSourceScope,
};

fn source(id: &str) -> TaskSourceConfiguration {
    TaskSourceConfiguration {
        id: id.into(),
        project_id: "project-1".into(),
        provider: TaskSourceProvider::Jira,
        name: "Jira work".into(),
        enabled: true,
        generation: 1,
        site_base_url: "https://example.atlassian.net".into(),
        scope: TaskSourceScope::AssignedToMe,
        boards: vec![],
        statuses: vec![],
        import_policy: TaskSourceImportPolicy::Review,
        auto_import_active_task_limit:
            termloop_domain::TASK_SOURCE_AUTO_IMPORT_ACTIVE_TASK_LIMIT_DEFAULT,
        refresh_interval_seconds: 900,
        ignored_external_ids: vec![],
        branch_naming: TaskSourceBranchNaming::Title,
        tracked_branches: vec![],
        created_at_epoch_ms: 1,
        updated_at_epoch_ms: 1,
    }
}

fn task(id: &str) -> TaskRecord {
    TaskRecord {
        id: id.into(),
        project_id: "project-1".into(),
        title: "Imported".into(),
        brief: Some("Remote description".into()),
        developer_notes: vec![],
        status: TaskStatus::Open,
        archived_at_epoch_ms: None,
        branch: None,
        worktree: None,
        worktree_generation: 0,
        steward_brief_markdown: String::new(),
        steward_brief_revision: 1,
        rank: 0,
        created_at_epoch_ms: 2,
        updated_at_epoch_ms: 2,
    }
}

fn link(task_id: &str, source_id: &str) -> IssueLink {
    IssueLink {
        head_oid: None,
        task_id: task_id.into(),
        provider: IssueLinkProvider::Jira,
        external_ref: "TERM-42".into(),
        source_id: Some(source_id.into()),
        external_id: Some("10042".into()),
        external_updated_at: Some("2026-08-26T10:00:00.000+0000".into()),
        url: Some("https://example.atlassian.net/browse/TERM-42".into()),
        sync_authority: IssueLinkSyncAuthority::None,
    }
}

#[test]
fn source_import_is_atomic_durable_and_dedupes_stable_issue_identity() {
    let path = std::env::temp_dir().join(format!(
        "termloop-store-task-source-{}-{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    store
        .insert_project(
            &authority,
            ProjectRecord {
                id: "project-1".into(),
                name: "Project".into(),
                folder_path: "/project".into(),
            },
        )
        .unwrap();
    let mut board_source = source("source-1");
    board_source.boards = vec![
        TaskSourceBoardSelection {
            id: "84".into(),
            name: "Payments".into(),
        },
        TaskSourceBoardSelection {
            id: "17".into(),
            name: "Platform".into(),
        },
    ];
    store
        .insert_task_source_configuration(&authority, board_source)
        .unwrap();
    store
        .insert_task_from_source(&authority, task("task-1"), link("task-1", "source-1"))
        .unwrap();
    store
        .insert_task_source_configuration(&authority, source("source-2"))
        .unwrap();
    assert!(matches!(
        store.insert_task_from_source(
            &authority,
            task("task-duplicate"),
            link("task-duplicate", "source-2")
        ),
        Err(StoreError::ConstraintViolation)
    ));
    assert!(!store.tasks().iter().any(|task| task.id == "task-duplicate"));
    drop(store);

    let mut reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.task_source_configurations().len(), 2);
    assert_eq!(
        reopened.task_source_configurations()[0].boards,
        vec![
            TaskSourceBoardSelection {
                id: "84".into(),
                name: "Payments".into()
            },
            TaskSourceBoardSelection {
                id: "17".into(),
                name: "Platform".into()
            },
        ]
    );
    assert_eq!(
        reopened.issue_links()[0].external_id.as_deref(),
        Some("10042")
    );
    reopened
        .delete_task_source_configuration(&authority, "source-1")
        .unwrap();
    assert_eq!(reopened.issue_links().len(), 1);
    drop(reopened);
    assert!(
        Store::open(&path).is_ok(),
        "dangling source provenance stays readable"
    );
    let _ = std::fs::remove_file(path);
}

#[test]
fn source_import_rejects_a_case_insensitive_legacy_site_and_key_duplicate() {
    let path = std::env::temp_dir().join(format!(
        "termloop-store-task-source-legacy-{}-{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    store
        .insert_project(
            &authority,
            ProjectRecord {
                id: "project-1".into(),
                name: "Project".into(),
                folder_path: "/project".into(),
            },
        )
        .unwrap();
    store
        .insert_task_source_configuration(&authority, source("source-1"))
        .unwrap();
    store.insert_task(&authority, task("legacy-task")).unwrap();
    let mut legacy_link = link("legacy-task", "source-1");
    legacy_link.source_id = None;
    legacy_link.external_id = None;
    legacy_link.external_updated_at = None;
    legacy_link.external_ref = "term-42".into();
    legacy_link.url = Some("https://EXAMPLE.atlassian.net/browse/term-42".into());
    store
        .insert_task_jira_issue_link(&authority, legacy_link)
        .unwrap();

    assert!(matches!(
        store.insert_task_from_source(
            &authority,
            task("duplicate-task"),
            link("duplicate-task", "source-1")
        ),
        Err(StoreError::ConstraintViolation)
    ));
    assert!(!store.tasks().iter().any(|task| task.id == "duplicate-task"));
    let _ = std::fs::remove_file(path);
}

#[test]
fn single_board_preview_state_remains_readable() {
    let path = std::env::temp_dir().join(format!(
        "termloop-store-task-source-board-preview-{}-{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    store
        .insert_project(
            &authority,
            ProjectRecord {
                id: "project-1".into(),
                name: "Project".into(),
                folder_path: "/project".into(),
            },
        )
        .unwrap();
    let mut legacy = source("legacy-board-source");
    legacy.scope = TaskSourceScope::Board {
        board_id: "84".into(),
        board_name: "Payments".into(),
    };
    store
        .insert_task_source_configuration(&authority, legacy)
        .unwrap();
    drop(store);

    let reopened = Store::open(&path).unwrap();
    assert_eq!(
        reopened.task_source_configurations()[0].scope,
        TaskSourceScope::Board {
            board_id: "84".into(),
            board_name: "Payments".into(),
        }
    );
    assert!(reopened.task_source_configurations()[0].boards.is_empty());
    let _ = std::fs::remove_file(path);
}

#[test]
fn branch_naming_persists_and_state_written_before_it_reads_as_title() {
    let path = std::env::temp_dir().join(format!(
        "termloop-store-task-source-branch-naming-{}-{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    store
        .insert_project(
            &authority,
            ProjectRecord {
                id: "project-1".into(),
                name: "Project".into(),
                folder_path: "/project".into(),
            },
        )
        .unwrap();
    let mut keyed = source("keyed-source");
    keyed.branch_naming = TaskSourceBranchNaming::IssueKey;
    store
        .insert_task_source_configuration(&authority, keyed)
        .unwrap();
    store
        .insert_task_source_configuration(&authority, source("legacy-source"))
        .unwrap();
    drop(store);

    let mut state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for source in state["task_source_configurations"].as_array_mut().unwrap() {
        if source["id"] == "legacy-source" {
            source
                .as_object_mut()
                .unwrap()
                .remove("branchNaming")
                .unwrap();
        }
    }
    std::fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();

    let reopened = Store::open(&path).unwrap();
    let naming = |id: &str| {
        reopened
            .task_source_configurations()
            .iter()
            .find(|source| source.id == id)
            .unwrap()
            .branch_naming
    };
    assert_eq!(naming("keyed-source"), TaskSourceBranchNaming::IssueKey);
    assert_eq!(naming("legacy-source"), TaskSourceBranchNaming::Title);
    let _ = std::fs::remove_file(path);
}

#[test]
fn project_delete_cascades_task_source_configuration() {
    let path = std::env::temp_dir().join(format!(
        "termloop-store-task-source-project-{}-{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    store
        .insert_project(
            &authority,
            ProjectRecord {
                id: "project-1".into(),
                name: "Project".into(),
                folder_path: "/project".into(),
            },
        )
        .unwrap();
    store
        .insert_task_source_configuration(&authority, source("source-1"))
        .unwrap();
    store
        .delete_project_and_related_records(&authority, "project-1")
        .unwrap();
    assert!(store.task_source_configurations().is_empty());
    let _ = std::fs::remove_file(path);
}

#[test]
fn remote_task_update_is_atomic_and_durable() {
    let path = std::env::temp_dir().join(format!(
        "termloop-store-task-source-remote-{}-{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    store
        .insert_project(
            &authority,
            ProjectRecord {
                id: "project-1".into(),
                name: "Project".into(),
                folder_path: "/project".into(),
            },
        )
        .unwrap();
    store
        .insert_task_source_configuration(&authority, source("source-1"))
        .unwrap();
    store
        .insert_task_from_source(&authority, task("task-1"), link("task-1", "source-1"))
        .unwrap();
    let update = |task_id: &str| TaskSourceRemoteUpdate {
        head_oid: None,
        task_id: task_id.into(),
        title: "Remote title".into(),
        brief: Some("Remote body".into()),
        external_updated_at: "2026-08-26T11:00:00.000+0000".into(),
    };
    let revision = store.revision();
    assert!(matches!(
        store.apply_task_source_remote_updates(
            &authority,
            vec![update("task-1"), update("task-missing")],
            5
        ),
        Err(StoreError::NotFound)
    ));
    assert_eq!(store.revision(), revision);
    assert_eq!(store.tasks()[0].title, "Imported");
    assert_eq!(
        store.issue_links()[0].external_updated_at.as_deref(),
        Some("2026-08-26T10:00:00.000+0000"),
        "a failed batch leaves no half-synced link"
    );

    store
        .apply_task_source_remote_updates(&authority, vec![update("task-1")], 5)
        .unwrap();
    drop(store);
    let reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.tasks()[0].title, "Remote title");
    assert_eq!(reopened.tasks()[0].brief.as_deref(), Some("Remote body"));
    assert_eq!(
        reopened.issue_links()[0].external_updated_at.as_deref(),
        Some("2026-08-26T11:00:00.000+0000")
    );
    drop(reopened);
    let _ = std::fs::remove_file(path);
}

fn pull_request_source(id: &str) -> TaskSourceConfiguration {
    TaskSourceConfiguration {
        provider: TaskSourceProvider::GithubPullRequests,
        name: "Pull requests".into(),
        site_base_url: termloop_domain::GITHUB_PULL_REQUEST_SITE_BASE_URL.into(),
        scope: TaskSourceScope::All,
        tracked_branches: vec!["main".into()],
        ..source(id)
    }
}

fn pull_request_link(task_id: &str, source_id: &str, repository: &str, number: u64) -> IssueLink {
    IssueLink {
        head_oid: None,
        task_id: task_id.into(),
        provider: IssueLinkProvider::PullRequest,
        external_ref: format!("{repository}#{number}"),
        source_id: Some(source_id.into()),
        external_id: Some(number.to_string()),
        external_updated_at: Some("1793000000000".into()),
        url: Some(format!("https://github.com/{repository}/pull/{number}")),
        sync_authority: IssueLinkSyncAuthority::None,
    }
}

fn bound_task(id: &str, branch: &str) -> TaskRecord {
    TaskRecord {
        branch: Some(termloop_domain::TaskBranchBinding {
            repository_root: "/project".into(),
            name: branch.into(),
        }),
        ..task(id)
    }
}

fn temp_state_path(label: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "termloop-store-{label}-{}-{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

fn store_with_project(path: &std::path::Path) -> (Store, CoreWriteAuthority) {
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(path).unwrap();
    store
        .insert_project(
            &authority,
            ProjectRecord {
                id: "project-1".into(),
                name: "Project".into(),
                folder_path: "/project".into(),
            },
        )
        .unwrap();
    (store, authority)
}

#[test]
fn pull_request_import_binds_the_head_branch_and_dedupes_per_repository() {
    let path = temp_state_path("pull-request-import");
    let (mut store, authority) = store_with_project(&path);
    store
        .insert_task_source_configuration(&authority, pull_request_source("pr-source"))
        .unwrap();
    store
        .insert_task_source_configuration(&authority, pull_request_source("pr-source-2"))
        .unwrap();
    store
        .insert_task_from_source(
            &authority,
            bound_task("task-1", "feature/7"),
            pull_request_link("task-1", "pr-source", "acme/widget", 7),
        )
        .unwrap();
    // The same pull request through another source of the same repository.
    assert!(matches!(
        store.insert_task_from_source(
            &authority,
            bound_task("task-2", "feature/other"),
            pull_request_link("task-2", "pr-source-2", "ACME/widget", 7),
        ),
        Err(StoreError::ConstraintViolation)
    ));
    // Another Task already holds the head branch.
    assert!(matches!(
        store.insert_task_from_source(
            &authority,
            bound_task("task-3", "feature/7"),
            pull_request_link("task-3", "pr-source", "acme/widget", 8),
        ),
        Err(StoreError::BranchHeld { task_id }) if task_id == "task-1"
    ));
    // The same number in another repository is a different pull request.
    store
        .insert_task_from_source(
            &authority,
            bound_task("task-4", "feature/fork-free"),
            pull_request_link("task-4", "pr-source", "acme/gadget", 7),
        )
        .unwrap();
    // A pull-request link never comes from a Jira source, a manual link, or
    // a non-GitHub URL; a Task never arrives with a worktree.
    store
        .insert_task_source_configuration(&authority, source("jira-source"))
        .unwrap();
    assert!(matches!(
        store.insert_task_from_source(
            &authority,
            bound_task("task-5", "feature/9"),
            pull_request_link("task-5", "jira-source", "acme/widget", 9),
        ),
        Err(StoreError::ConstraintViolation)
    ));
    let mut foreign = pull_request_link("task-5", "pr-source", "acme/widget", 9);
    foreign.url = Some("https://example.com/acme/widget/pull/9".into());
    assert!(matches!(
        store.insert_task_from_source(&authority, bound_task("task-5", "feature/9"), foreign),
        Err(StoreError::ConstraintViolation)
    ));
    let mut jira_from_pr_source = link("task-5", "pr-source");
    jira_from_pr_source.external_ref = "TERM-99".into();
    assert!(matches!(
        store.insert_task_from_source(&authority, task("task-5"), jira_from_pr_source),
        Err(StoreError::ConstraintViolation)
    ));
    assert!(matches!(
        store.insert_task_jira_issue_link(
            &authority,
            pull_request_link("task-1", "pr-source", "acme/widget", 10)
        ),
        Err(StoreError::ConstraintViolation)
    ));
    assert!(!store.tasks().iter().any(|task| task.id == "task-5"));
    drop(store);

    let reopened = Store::open(&path).unwrap();
    let imported = reopened
        .tasks()
        .iter()
        .find(|task| task.id == "task-1")
        .unwrap();
    assert_eq!(imported.branch.as_ref().unwrap().name, "feature/7");
    assert!(imported.worktree.is_none());
    assert_eq!(imported.status, TaskStatus::Open);
    assert_eq!(reopened.issue_links().len(), 2);
    assert_eq!(
        reopened.task_source_configurations()[0].tracked_branches,
        vec!["main".to_string()]
    );
    drop(reopened);
    let _ = std::fs::remove_file(path);
}

#[test]
fn state_without_pull_request_sources_keeps_its_exact_serialized_shape() {
    let path = temp_state_path("pull-request-free-shape");
    let (mut store, authority) = store_with_project(&path);
    store
        .insert_task_source_configuration(&authority, source("source-1"))
        .unwrap();
    store
        .insert_task_from_source(&authority, task("task-1"), link("task-1", "source-1"))
        .unwrap();
    drop(store);
    let bytes = std::fs::read(&path).unwrap();
    let text = String::from_utf8(bytes.clone()).unwrap();
    assert!(!text.contains("trackedBranches"));
    assert!(!text.contains("githubPullRequests"));
    assert!(!text.contains("pullRequest"));
    assert!(!text.contains("headOid"));
    assert!(!text.contains("HeadOid"));

    // A forced rewrite of the same state reproduces the same bytes apart
    // from the revision counter, so nothing new leaks into a Jira-only or
    // source-free state directory.
    let mut reopened = Store::open(&path).unwrap();
    let mut renamed = reopened.task_source_configurations()[0].clone();
    renamed.name = "Jira work".into();
    renamed.updated_at_epoch_ms = 1;
    reopened
        .replace_task_source_configuration(&authority, renamed)
        .unwrap();
    drop(reopened);
    let mut before: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let mut after: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    before.as_object_mut().unwrap().remove("revision");
    after.as_object_mut().unwrap().remove("revision");
    assert_eq!(before, after);
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_pull_request_link_carries_only_a_valid_head_commit_and_refresh_replaces_it() {
    const HEAD_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const HEAD_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let path = temp_state_path("pull-request-head");
    let (mut store, authority) = store_with_project(&path);
    store
        .insert_task_source_configuration(&authority, pull_request_source("pr-source"))
        .unwrap();
    store
        .insert_task_source_configuration(&authority, source("jira-source"))
        .unwrap();
    for bad in ["ABCDEF", &HEAD_A.to_uppercase(), &HEAD_A[..39]] {
        let mut invalid = pull_request_link("task-1", "pr-source", "acme/widget", 7);
        invalid.head_oid = Some(bad.into());
        assert!(matches!(
            store.insert_task_from_source(&authority, bound_task("task-1", "feature/7"), invalid),
            Err(StoreError::ConstraintViolation)
        ));
    }
    // A Jira link never carries a head commit.
    let mut jira = link("task-2", "jira-source");
    jira.head_oid = Some(HEAD_A.into());
    assert!(matches!(
        store.insert_task_from_source(&authority, task("task-2"), jira),
        Err(StoreError::ConstraintViolation)
    ));
    let jira = link("task-2", "jira-source");
    store
        .insert_task_from_source(&authority, task("task-2"), jira.clone())
        .unwrap();
    let mut with_head = pull_request_link("task-1", "pr-source", "acme/widget", 7);
    with_head.head_oid = Some(HEAD_A.into());
    store
        .insert_task_from_source(&authority, bound_task("task-1", "feature/7"), with_head)
        .unwrap();

    let update = |task_id: &str, head_oid: Option<&str>| TaskSourceRemoteUpdate {
        head_oid: head_oid.map(str::to_owned),
        task_id: task_id.into(),
        title: "Remote title".into(),
        brief: None,
        external_updated_at: "1793000000001".into(),
    };
    // An invalid head, or a head on the Jira link, fails the whole batch.
    let revision = store.revision();
    for batch in [
        vec![update("task-1", Some("not-a-commit"))],
        vec![
            update("task-1", Some(HEAD_B)),
            update("task-2", Some(HEAD_A)),
        ],
    ] {
        assert!(matches!(
            store.apply_task_source_remote_updates(&authority, batch, revision),
            Err(StoreError::ConstraintViolation)
        ));
    }
    let head = |store: &Store| {
        store
            .issue_links()
            .iter()
            .find(|link| link.task_id == "task-1")
            .unwrap()
            .head_oid
            .clone()
    };
    assert_eq!(head(&store).as_deref(), Some(HEAD_A));
    store
        .apply_task_source_remote_updates(
            &authority,
            vec![update("task-1", Some(HEAD_B))],
            revision,
        )
        .unwrap();
    drop(store);
    let reopened = Store::open(&path).unwrap();
    assert_eq!(head(&reopened).as_deref(), Some(HEAD_B));
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(text.matches("\"headOid\"").count(), 1);
    assert!(reopened.issue_links().contains(&jira));
    drop(reopened);
    let _ = std::fs::remove_file(path);
}
