use super::*;
use termloop_domain::{
    IssueLink, IssueLinkProvider, IssueLinkSyncAuthority, ProjectRecord, TaskSourceBoardSelection,
    TaskSourceBranchNaming, TaskSourceConfiguration, TaskSourceImportPolicy, TaskSourceProvider,
    TaskSourceScope, VerdictCommentAuthor,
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
        publish_verdicts: false,
        only_enabled_developers: false,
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
        pull_request_closed_unmerged: false,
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
        .delete_task_source_configuration(&authority, "source-1", 9)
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

pub(super) fn pull_request_source(id: &str) -> TaskSourceConfiguration {
    TaskSourceConfiguration {
        provider: TaskSourceProvider::GithubPullRequests,
        name: "Pull requests".into(),
        site_base_url: termloop_domain::GITHUB_PULL_REQUEST_SITE_BASE_URL.into(),
        scope: TaskSourceScope::All,
        tracked_branches: vec!["main".into()],
        publish_verdicts: false,
        only_enabled_developers: false,
        ..source(id)
    }
}

pub(super) fn pull_request_link(
    task_id: &str,
    source_id: &str,
    repository: &str,
    number: u64,
) -> IssueLink {
    IssueLink {
        head_oid: None,
        pull_request_closed_unmerged: false,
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

pub(super) fn bound_task(id: &str, branch: &str) -> TaskRecord {
    TaskRecord {
        branch: Some(termloop_domain::TaskBranchBinding {
            repository_root: "/project".into(),
            name: branch.into(),
        }),
        ..task(id)
    }
}

pub(super) fn temp_state_path(label: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "termloop-store-{label}-{}-{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

pub(super) fn store_with_project(path: &std::path::Path) -> (Store, CoreWriteAuthority) {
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
    assert!(!text.contains("landing"));
    assert!(!text.contains("carrier"));
    assert!(!text.contains("closedUnmerged"));
    assert!(!text.contains("erdict"));
    assert!(!text.contains("publish"));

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

const LANDED_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const LANDED_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn landing(task_id: &str, branch: &str, oid: &str, number: u64) -> termloop_domain::TaskLanding {
    termloop_domain::TaskLanding {
        task_id: task_id.into(),
        branch: branch.into(),
        commit_oid: oid.into(),
        pull_request_number: Some(number),
        landed_at_epoch_ms: 5_000,
        before_followed: false,
    }
}

fn carrier_decision(
    task_id: &str,
    branch: &str,
    number: u64,
) -> termloop_domain::PullRequestCarrierDecision {
    termloop_domain::PullRequestCarrierDecision {
        task_id: task_id.into(),
        base_branch: branch.into(),
        carrier_number: number,
    }
}

#[test]
fn landings_are_recorded_once_per_branch_durably_and_idempotently() {
    let path = temp_state_path("pull-request-landings");
    let (mut store, authority) = store_with_project(&path);
    store
        .insert_task_source_configuration(&authority, pull_request_source("pr-source"))
        .unwrap();
    store
        .insert_task_source_configuration(&authority, source("jira-source"))
        .unwrap();
    store
        .insert_task_from_source(
            &authority,
            bound_task("task-1", "feature/7"),
            pull_request_link("task-1", "pr-source", "acme/widget", 7),
        )
        .unwrap();
    store
        .insert_task_from_source(&authority, task("task-2"), link("task-2", "jira-source"))
        .unwrap();

    // A Task without a pull-request link, or an invalid landing, writes
    // nothing at all.
    let revision = store.revision();
    for update in [
        PullRequestLandingUpdate {
            landings: vec![landing("task-2", "main", LANDED_A, 7)],
            ..Default::default()
        },
        PullRequestLandingUpdate {
            landings: vec![
                landing("task-1", "main", LANDED_A, 7),
                landing("task-1", "master", "not-a-commit", 9),
            ],
            ..Default::default()
        },
    ] {
        assert!(matches!(
            store.apply_pull_request_landing_update(&authority, update),
            Err(StoreError::ConstraintViolation)
        ));
    }
    assert_eq!(store.revision(), revision);
    assert!(store.task_landings().is_empty());

    let update = PullRequestLandingUpdate {
        landings: vec![landing("task-1", "main", LANDED_A, 7)],
        carrier_decisions: vec![carrier_decision("task-1", "master", 11)],
        ..Default::default()
    };
    let first = store
        .apply_pull_request_landing_update(&authority, update.clone())
        .unwrap();
    assert_eq!(first, revision + 1);
    // The same update again, or a second landing on the same branch,
    // changes nothing and does not advance the revision.
    assert_eq!(
        store
            .apply_pull_request_landing_update(&authority, update)
            .unwrap(),
        first
    );
    assert_eq!(
        store
            .apply_pull_request_landing_update(
                &authority,
                PullRequestLandingUpdate {
                    landings: vec![landing("task-1", "main", LANDED_B, 8)],
                    ..Default::default()
                },
            )
            .unwrap(),
        first
    );
    // Reaching master retires the carrier answers about master.
    store
        .apply_pull_request_landing_update(
            &authority,
            PullRequestLandingUpdate {
                landings: vec![landing("task-1", "master", LANDED_B, 12)],
                closed_unmerged: vec![("task-1".into(), true)],
                ..Default::default()
            },
        )
        .unwrap();
    assert!(store.pull_request_carrier_decisions().is_empty());
    drop(store);

    let reopened = Store::open(&path).unwrap();
    assert_eq!(
        reopened.task_landings(),
        &[
            landing("task-1", "main", LANDED_A, 7),
            landing("task-1", "master", LANDED_B, 12)
        ]
    );
    let link = reopened
        .issue_links()
        .iter()
        .find(|link| link.task_id == "task-1")
        .unwrap();
    // A landed Task is never marked closed.
    assert!(!link.pull_request_closed_unmerged);
    drop(reopened);
    let _ = std::fs::remove_file(path);
}

#[test]
fn direct_merges_are_kept_apart_and_go_with_their_branch_task_and_source() {
    let path = temp_state_path("direct-merges");
    let (mut store, authority) = store_with_project(&path);
    store
        .insert_task_source_configuration(&authority, pull_request_source("pr-source"))
        .unwrap();
    store
        .insert_task_from_source(
            &authority,
            bound_task("task-1", "feature/7"),
            pull_request_link("task-1", "pr-source", "acme/widget", 7),
        )
        .unwrap();
    store
        .apply_pull_request_landing_update(
            &authority,
            PullRequestLandingUpdate {
                landings: vec![landing("task-1", "main", LANDED_A, 7)],
                ..Default::default()
            },
        )
        .unwrap();
    // State without a direct merge is written as it always was.
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(written.contains("pullRequestNumber"));
    for new in ["directMerge", "beforeFollowed"] {
        assert!(!written.contains(new), "{new}");
    }

    let start = |branch: &str, oid: &str| termloop_domain::DirectMergeStart {
        source_id: "pr-source".into(),
        branch: branch.into(),
        head_oid: oid.into(),
        committed_at_epoch_ms: 1,
        since_epoch_ms: 2,
    };
    let absence = |branch: &str, oid: &str| termloop_domain::DirectMergeAbsence {
        task_id: "task-1".into(),
        branch: branch.into(),
        head_oid: oid.into(),
        asked_at_epoch_ms: 3,
    };
    let learn = |store: &mut Store, starts, absences, landings| {
        store.apply_pull_request_landing_update(
            &authority,
            PullRequestLandingUpdate {
                landings,
                direct_merge_starts: starts,
                direct_merge_absences: absences,
                ..Default::default()
            },
        )
    };
    let first = learn(
        &mut store,
        vec![start("staging", LANDED_A), start("master", LANDED_A)],
        vec![absence("staging", LANDED_A), absence("master", LANDED_A)],
        vec![],
    )
    .unwrap();
    // Known already: a start stays the first one.
    assert_eq!(
        learn(
            &mut store,
            vec![start("master", LANDED_B)],
            vec![absence("master", LANDED_A)],
            vec![],
        )
        .unwrap(),
        first
    );
    // An answer about a later head replaces the one before.
    learn(
        &mut store,
        vec![],
        vec![absence("master", LANDED_B)],
        vec![],
    )
    .unwrap();
    assert_eq!(store.direct_merge_absences().len(), 2);
    assert!(matches!(
        learn(
            &mut store,
            vec![start("other", "no-commit")],
            vec![],
            vec![]
        ),
        Err(StoreError::ConstraintViolation)
    ));
    // Reaching a branch retires the answers about it.
    let direct = termloop_domain::TaskLanding {
        pull_request_number: None,
        before_followed: true,
        ..landing("task-1", "staging", LANDED_B, 1)
    };
    learn(&mut store, vec![], vec![], vec![direct.clone()]).unwrap();
    assert_eq!(store.direct_merge_absences(), [absence("master", LANDED_B)]);
    drop(store);

    let mut store = Store::open(&path).unwrap();
    assert_eq!(store.task_landings()[1], direct);
    assert_eq!(store.direct_merge_starts().len(), 2);
    store
        .keep_direct_merge_starts(&authority, "pr-source", &["staging".into()])
        .unwrap();
    assert_eq!(store.direct_merge_starts(), [start("staging", LANDED_A)]);
    assert!(store.direct_merge_absences().is_empty());
    store
        .delete_task_source_configuration(&authority, "pr-source", 9)
        .unwrap();
    assert!(store.direct_merge_starts().is_empty());
    drop(store);
    let _ = std::fs::remove_file(path);
}

#[test]
fn carrier_answers_are_bounded_per_task_and_go_with_the_task() {
    let path = temp_state_path("pull-request-carrier-decisions");
    let (mut store, authority) = store_with_project(&path);
    store
        .insert_task_source_configuration(&authority, pull_request_source("pr-source"))
        .unwrap();
    store
        .insert_task_from_source(
            &authority,
            bound_task("task-1", "feature/7"),
            pull_request_link("task-1", "pr-source", "acme/widget", 7),
        )
        .unwrap();
    let max = termloop_domain::PULL_REQUEST_CARRIER_DECISIONS_PER_TASK_MAX as u64;
    store
        .apply_pull_request_landing_update(
            &authority,
            PullRequestLandingUpdate {
                landings: vec![landing("task-1", "main", LANDED_A, 7)],
                carrier_decisions: (1..=max + 2)
                    .map(|number| carrier_decision("task-1", "master", number))
                    .collect(),
                ..Default::default()
            },
        )
        .unwrap();
    let numbers = store
        .pull_request_carrier_decisions()
        .iter()
        .map(|decision| decision.carrier_number)
        .collect::<Vec<_>>();
    assert_eq!(numbers.len() as u64, max);
    assert_eq!(numbers[0], 3);
    assert_eq!(*numbers.last().unwrap(), max + 2);

    store
        .delete_task(&authority, "task-1")
        .expect("delete the Task");
    assert!(store.task_landings().is_empty());
    assert!(store.pull_request_carrier_decisions().is_empty());
    drop(store);
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_task_whose_change_landed_never_keeps_the_closed_marker() {
    let path = temp_state_path("pull-request-landing-marker");
    let (mut store, authority) = store_with_project(&path);
    store
        .insert_task_source_configuration(&authority, pull_request_source("pr-source"))
        .unwrap();
    store
        .insert_task_from_source(
            &authority,
            bound_task("task-1", "feature/7"),
            pull_request_link("task-1", "pr-source", "acme/widget", 7),
        )
        .unwrap();
    let marked = |store: &Store| {
        store
            .issue_links()
            .iter()
            .find(|link| link.task_id == "task-1")
            .unwrap()
            .pull_request_closed_unmerged
    };
    store
        .apply_pull_request_landing_update(
            &authority,
            PullRequestLandingUpdate {
                closed_unmerged: vec![("task-1".into(), true)],
                ..Default::default()
            },
        )
        .unwrap();
    assert!(marked(&store));

    // Landing clears the marker in the same update.
    let revision = store.revision();
    let landed = store
        .apply_pull_request_landing_update(
            &authority,
            PullRequestLandingUpdate {
                landings: vec![landing("task-1", "main", LANDED_A, 7)],
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(landed, revision + 1);
    assert!(!marked(&store));

    // Marking a landed Task writes nothing.
    assert_eq!(
        store
            .apply_pull_request_landing_update(
                &authority,
                PullRequestLandingUpdate {
                    closed_unmerged: vec![("task-1".into(), true)],
                    ..Default::default()
                },
            )
            .unwrap(),
        landed
    );
    assert!(!marked(&store));
    drop(store);
    assert!(!marked(&Store::open(&path).unwrap()));
    let _ = std::fs::remove_file(path);
}

fn publication(task_id: &str) -> termloop_domain::PullRequestVerdictPublication {
    termloop_domain::PullRequestVerdictPublication {
        task_id: task_id.into(),
        comment_id: Some(4242),
        comment_app_id: None,
        comment_account_id: None,
        earlier_comment: None,
        comment_digest: Some("c".repeat(64)),
        statuses: vec![termloop_domain::PublishedVerdictStatus {
            milestone_id: "review".into(),
            commit_oid: LANDED_A.into(),
            state: termloop_domain::PublishedVerdictState::Success,
        }],
    }
}

#[test]
fn a_publication_from_before_the_github_app_is_the_personal_logins_and_unchanged() {
    let stored = r#"{"taskId":"task-1","commentId":7}"#;
    let publication: termloop_domain::PullRequestVerdictPublication =
        serde_json::from_str(stored).unwrap();
    assert_eq!(
        publication.comment_of(VerdictCommentAuthor::Personal),
        Some(7)
    );
    assert_eq!(publication.comment_of(VerdictCommentAuthor::App(42)), None);
    // Nor is one that a stored access token wrote mistaken for it.
    let mut by_token = publication.clone();
    by_token.record_comment(VerdictCommentAuthor::Account(42), 9, "a".repeat(64));
    let written = serde_json::to_string(&by_token).unwrap();
    assert_eq!(
        serde_json::from_str::<termloop_domain::PullRequestVerdictPublication>(&written).unwrap(),
        by_token
    );
    assert_eq!(serde_json::to_string(&publication).unwrap(), stored);
}

#[test]
fn verdict_publications_are_durable_idempotent_and_only_for_pull_request_tasks() {
    let path = temp_state_path("pull-request-verdict-publication");
    let (mut store, authority) = store_with_project(&path);
    let mut publishing = pull_request_source("pr-source");
    publishing.publish_verdicts = true;
    store
        .insert_task_source_configuration(&authority, publishing)
        .unwrap();
    store
        .insert_task_source_configuration(&authority, source("jira-source"))
        .unwrap();
    store
        .insert_task_from_source(
            &authority,
            bound_task("task-1", "feature/7"),
            pull_request_link("task-1", "pr-source", "acme/widget", 7),
        )
        .unwrap();
    store
        .insert_task_from_source(&authority, task("task-2"), link("task-2", "jira-source"))
        .unwrap();
    let revision = store.revision();
    // A Jira Task, a missing Task, and an invalid record write nothing.
    let mut invalid = publication("task-1");
    invalid.statuses[0].commit_oid = "HEAD".into();
    for bad in [publication("task-2"), publication("missing"), invalid] {
        assert!(matches!(
            store.record_pull_request_verdict_publication(&authority, bad),
            Err(StoreError::ConstraintViolation)
        ));
    }
    assert_eq!(store.revision(), revision);
    // An empty record for a Task with none writes nothing either.
    assert_eq!(
        store
            .record_pull_request_verdict_publication(
                &authority,
                termloop_domain::PullRequestVerdictPublication::new("task-1"),
            )
            .unwrap(),
        revision
    );

    let first = store
        .record_pull_request_verdict_publication(&authority, publication("task-1"))
        .unwrap();
    assert_eq!(first, revision + 1);
    assert_eq!(
        store
            .record_pull_request_verdict_publication(&authority, publication("task-1"))
            .unwrap(),
        first,
        "the same record again is not a write"
    );
    drop(store);

    let mut reopened = Store::open(&path).unwrap();
    assert_eq!(
        reopened.pull_request_verdict_publication("task-1"),
        Some(&publication("task-1"))
    );
    assert!(reopened.task_source_configurations()[0].publish_verdicts);
    let text = String::from_utf8(std::fs::read(&path).unwrap()).unwrap();
    assert!(
        text.contains("\"publishVerdicts\": true") || text.contains("\"publishVerdicts\":true")
    );
    reopened
        .delete_task(&authority, "task-1")
        .expect("delete the Task");
    assert!(reopened.pull_request_verdict_publications().is_empty());
    drop(reopened);
    let _ = std::fs::remove_file(path);
}

#[test]
fn project_deletion_removes_verdict_publications() {
    let path = temp_state_path("pull-request-verdict-publication-project");
    let (mut store, authority) = store_with_project(&path);
    store
        .insert_task_source_configuration(&authority, pull_request_source("pr-source"))
        .unwrap();
    store
        .insert_task_from_source(
            &authority,
            bound_task("task-1", "feature/7"),
            pull_request_link("task-1", "pr-source", "acme/widget", 7),
        )
        .unwrap();
    store
        .record_pull_request_verdict_publication(&authority, publication("task-1"))
        .unwrap();
    store
        .delete_project_and_related_records(&authority, "project-1")
        .unwrap();
    assert!(store.pull_request_verdict_publications().is_empty());
    drop(store);
    let reopened = Store::open(&path).unwrap();
    assert!(reopened.pull_request_verdict_publications().is_empty());
    drop(reopened);
    let _ = std::fs::remove_file(path);
}

fn change_pull_request(task_id: &str, number: u64) -> termloop_domain::TaskChangePullRequest {
    termloop_domain::TaskChangePullRequest {
        task_id: task_id.into(),
        number,
        target_branch: "master".into(),
        state: termloop_domain::ChangePullRequestState::Open,
        head_oid: LANDED_B.into(),
        matched_by: termloop_domain::ChangePullRequestMatch::Ticket,
        matched_first_head_oid: LANDED_A.into(),
        matched_head_oid: LANDED_B.into(),
        whole_change: false,
        merge_known: false,
        merge_commit_oid: None,
        merged_at_epoch_ms: None,
        reverted_by_number: None,
        comparison: None,
    }
}

#[test]
fn later_pull_requests_are_kept_once_durably_and_go_with_their_task_and_source() {
    let path = temp_state_path("change-pull-requests");
    let (mut store, authority) = store_with_project(&path);
    store
        .insert_task_source_configuration(&authority, pull_request_source("pr-source"))
        .unwrap();
    store
        .insert_task_from_source(
            &authority,
            bound_task("task-1", "feature/7"),
            pull_request_link("task-1", "pr-source", "acme/widget", 7),
        )
        .unwrap();
    // State without any names none of it.
    let stored = std::fs::read_to_string(&path).unwrap();
    assert!(!stored.contains("changePullRequests") && !stored.contains("change_pull_requests"));

    let revision = store.revision();
    let of_nobody = ChangePullRequestUpdate {
        pull_requests: vec![
            change_pull_request("task-1", 8),
            change_pull_request("nobody", 8),
        ],
        ..Default::default()
    };
    assert!(matches!(
        store.apply_change_pull_request_update(&authority, of_nobody),
        Err(StoreError::ConstraintViolation)
    ));
    assert_eq!(store.revision(), revision);
    assert!(store.task_change_pull_requests().is_empty());

    let update = ChangePullRequestUpdate {
        pull_requests: vec![change_pull_request("task-1", 8)],
        unmatched: Some((
            "pr-source".into(),
            vec![termloop_domain::UnmatchedChangePullRequest {
                source_id: "pr-source".into(),
                number: 9,
                head_oid: LANDED_A.into(),
                task_ids: vec!["task-1".into(), "task-2".into()],
            }],
        )),
        withdrawn_landings: vec![],
    };
    for _ in 0..2 {
        let recorded = store
            .apply_change_pull_request_update(&authority, update.clone())
            .unwrap();
        assert_eq!(recorded, revision + 1, "the same again changes nothing");
    }
    drop(store);
    let mut store = Store::open(&path).unwrap();
    assert_eq!(
        store.task_change_pull_requests(),
        &[change_pull_request("task-1", 8)]
    );
    assert_eq!(store.unmatched_change_pull_requests().len(), 1);

    // A landing that was taken back goes, and only that one.
    store
        .apply_pull_request_landing_update(
            &authority,
            PullRequestLandingUpdate {
                landings: vec![
                    landing("task-1", "main", LANDED_A, 7),
                    landing("task-1", "master", LANDED_B, 8),
                ],
                ..Default::default()
            },
        )
        .unwrap();
    store
        .apply_change_pull_request_update(
            &authority,
            ChangePullRequestUpdate {
                withdrawn_landings: vec![("task-1".into(), 8)],
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        store.task_landings(),
        &[landing("task-1", "main", LANDED_A, 7)]
    );

    store.delete_task(&authority, "task-1").unwrap();
    assert!(store.task_change_pull_requests().is_empty());
    drop(store);
    let _ = std::fs::remove_file(path);
}
