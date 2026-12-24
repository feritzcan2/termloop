use super::task_source::{
    bound_task, pull_request_link, pull_request_source, store_with_project, temp_state_path,
};
use super::*;
use termloop_domain::{ProjectDevelopers, SeenDeveloper, TaskSourceConfiguration};

fn chosen_only(store: &Store) -> TaskSourceConfiguration {
    TaskSourceConfiguration {
        only_enabled_developers: true,
        ..store.task_source_configurations()[0].clone()
    }
}

fn dana_with(task_id: &str) -> ProjectDevelopers {
    let mut record = ProjectDevelopers::new("project-1");
    record.record_change(
        task_id,
        Some(SeenDeveloper {
            login: "Dana".into(),
            bot: false,
            pull_request_at_epoch_ms: Some(3),
        }),
    );
    record
}

/// Pull request 7 of an unchosen source is `task-1`.
fn with_a_change(path: &std::path::Path) -> (Store, CoreWriteAuthority) {
    let (mut store, authority) = store_with_project(path);
    store
        .insert_task_source_configuration(&authority, pull_request_source("source-1"))
        .unwrap();
    store
        .insert_task_from_source(
            &authority,
            bound_task("task-1", "feature/7"),
            pull_request_link("task-1", "source-1", "acme/widgets", 7),
        )
        .unwrap();
    (store, authority)
}

#[test]
fn nothing_is_stored_for_a_project_that_works_for_everybody() {
    let path = temp_state_path("developers-none");
    let (mut store, authority) = with_a_change(&path);
    let before = std::fs::read(&path).unwrap();
    let text = String::from_utf8(before.clone()).unwrap();
    assert!(!text.contains("projectDevelopers") && !text.contains("onlyEnabledDevelopers"));
    let unchanged = store
        .record_project_developers(&authority, ProjectDevelopers::new("project-1"))
        .unwrap();
    assert!(!unchanged);
    assert_eq!(std::fs::read(&path).unwrap(), before);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn choosing_starts_with_nobody_and_its_end_is_dated() {
    let path = temp_state_path("developers-choice");
    let (mut store, authority) = with_a_change(&path);
    let everybody = store.task_source_configurations()[0].clone();
    let chosen = chosen_only(&store);
    store
        .replace_task_source_configuration(&authority, chosen.clone())
        .unwrap();
    let mut record = dana_with("task-1");
    assert_eq!(record.set_enabled("dana", true, 40), Some(true));
    assert!(
        store
            .record_project_developers(&authority, record.clone())
            .unwrap()
    );
    drop(store);

    let mut store = Store::open(&path).unwrap();
    assert!(store.only_enabled_developers("project-1"));
    assert_eq!(store.project_developers("project-1"), Some(&record));
    let ended = TaskSourceConfiguration {
        updated_at_epoch_ms: 50,
        ..everybody
    };
    store
        .replace_task_source_configuration(&authority, ended)
        .unwrap();
    let kept = store.project_developers("project-1").unwrap();
    assert_eq!(kept.everyone_on_since_epoch_ms, Some(50));
    store
        .replace_task_source_configuration(&authority, chosen)
        .unwrap();
    let kept = store.project_developers("project-1").unwrap();
    assert!(!kept.developers[0].enabled);
    // A deleted source ends it as well.
    store
        .delete_task_source_configuration(&authority, "source-1", 60)
        .unwrap();
    let kept = store.project_developers("project-1").unwrap();
    assert_eq!(kept.everyone_on_since_epoch_ms, Some(60));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_change_goes_with_its_task_and_the_developers_with_their_project() {
    let path = temp_state_path("developers-deleted");
    let (mut store, authority) = with_a_change(&path);
    store
        .record_project_developers(&authority, dana_with("task-1"))
        .unwrap();
    assert!(
        store
            .record_project_developers(&authority, dana_with("no-task"))
            .is_err()
    );
    store.delete_task(&authority, "task-1").unwrap();
    let kept = store.project_developers("project-1").unwrap();
    assert!(kept.changes.is_empty());
    assert_eq!(kept.developers[0].login, "Dana");
    store
        .delete_project_and_related_records(&authority, "project-1")
        .unwrap();
    assert!(store.project_developers("project-1").is_none());
    drop(store);
    assert!(Store::open(&path).is_ok());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_record_from_before_contacts_still_loads() {
    let path = temp_state_path("developers-before-contacts");
    let (mut store, authority) = with_a_change(&path);
    let mut record = dana_with("task-1");
    store
        .record_project_developers(&authority, record.clone())
        .unwrap();
    let old = std::fs::read_to_string(&path).unwrap();
    assert!(old.contains("Dana") && !old.contains("contacts"));
    drop(store);
    let mut store = Store::open(&path).unwrap();
    let contact = termloop_domain::DeveloperContact::new(
        "Chat",
        "Dana Kaya",
        termloop_domain::DeveloperContactSource::Found,
        Some("U0123"),
    );
    record.keep_found_contact("dana", contact.unwrap());
    store
        .record_project_developers(&authority, record.clone())
        .unwrap();
    drop(store);
    let store = Store::open(&path).unwrap();
    assert_eq!(store.project_developers("project-1"), Some(&record));
    std::fs::remove_file(path).unwrap();
}
