use super::task_source::{store_with_project, temp_state_path};
use super::*;
use termloop_domain::{SlackApprover, SlackLink, SlackLinks};

fn links_for(project_id: &str) -> SlackLinks {
    let mut links = SlackLinks::default();
    let link = SlackLink {
        project_id: project_id.into(),
        channel_id: "C1".into(),
        channel_name: "payments".into(),
        private: true,
        approvers: vec![SlackApprover {
            id: "U1".into(),
            name: "Dana".into(),
        }],
        linked_at_epoch_ms: 5,
        turned_down: vec![],
    };
    links.put("T1", link).unwrap();
    links
}

#[test]
fn state_without_a_link_stays_as_it_was_and_older_state_has_none() {
    let path = temp_state_path("slack-links-none");
    let (mut store, authority) = store_with_project(&path);
    let before = std::fs::read(&path).unwrap();
    assert!(!String::from_utf8(before.clone()).unwrap().contains("slack"));
    assert!(
        !store
            .record_slack_links(&authority, SlackLinks::default())
            .unwrap()
    );
    drop(store);
    let mut store = Store::open(&path).unwrap();
    assert!(store.slack_links().is_empty());
    // Taking the last link away leaves no trace either.
    let links = links_for("project-1");
    assert!(store.record_slack_links(&authority, links).unwrap());
    store
        .record_slack_links(&authority, SlackLinks::default())
        .unwrap();
    assert!(!std::fs::read_to_string(&path).unwrap().contains("slack"));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn links_survive_a_restart_and_go_with_their_project() {
    let path = temp_state_path("slack-links");
    let (mut store, authority) = store_with_project(&path);
    assert!(
        store
            .record_slack_links(&authority, links_for("no-project"))
            .is_err()
    );
    let mut links = links_for("project-1");
    assert!(store.record_slack_links(&authority, links.clone()).unwrap());
    links.turn_down("C1", "1700000000.000100", 1_700_000_000_000);
    assert!(store.record_slack_links(&authority, links.clone()).unwrap());
    assert!(!store.record_slack_links(&authority, links.clone()).unwrap());
    drop(store);
    let mut store = Store::open(&path).unwrap();
    assert_eq!(store.slack_links(), &links);
    store
        .delete_project_and_related_records(&authority, "project-1")
        .unwrap();
    assert!(store.slack_links().is_empty());
    drop(store);
    assert!(Store::open(&path).is_ok());
    std::fs::remove_file(path).unwrap();
}
