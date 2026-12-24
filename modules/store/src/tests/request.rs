use super::*;
use termloop_domain::{
    REQUEST_CONVERSATION_KEPT_MS, REQUESTS_FINISHED_MAX, REQUESTS_OPEN_MAX, RequestAuthor,
    RequestConversation, RequestMessage, RequestPerson, RequestPersonKind, RequestRecord,
    RequestState, RequestThread,
};

fn temp_store(label: &str) -> (std::path::PathBuf, Store, CoreWriteAuthority) {
    let path = std::env::temp_dir().join(format!(
        "termloop-store-request-{label}-{}-{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    for id in ["project-a", "project-b"] {
        let project = ProjectRecord {
            id: id.into(),
            name: id.into(),
            folder_path: format!("/tmp/{id}"),
        };
        store.insert_project(&authority, project).unwrap();
    }
    (path, store, authority)
}

fn dana() -> RequestPerson {
    RequestPerson {
        kind: RequestPersonKind::Slack,
        id: "U1".into(),
        name: "Dana".into(),
    }
}

pub(crate) fn request(id: &str) -> RequestRecord {
    let message = RequestMessage {
        id: format!("message-{id}"),
        author: RequestAuthor::Person { person: dana() },
        text: "Export payments".into(),
        before_the_request: false,
        questions: vec![],
        definition_id: None,
        sent_at_epoch_ms: 10,
        delivery: None,
        started_over: false,
        message_key: Some(id.into()),
    };
    RequestRecord::new(
        id.into(),
        "project-a".into(),
        RequestThread {
            channel_id: "C1".into(),
            channel_name: "ideas".into(),
            thread_key: id.into(),
            permalink: None,
        },
        dana(),
        message,
        vec![],
        format!("turn-{id}"),
    )
}

#[test]
fn state_without_requests_stays_as_it_was_and_older_state_loads() {
    let (path, mut store, authority) = temp_store("older");
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(!written.contains("\"requests\""));
    store.keep_request(&authority, request("a")).unwrap();
    drop(store);
    assert_eq!(Store::open(&path).unwrap().requests(), [request("a")]);
    // What an older daemon wrote.
    std::fs::write(&path, written).unwrap();
    let store = Store::open(&path).unwrap();
    assert!(store.requests().is_empty());
    assert_eq!(store.projects().len(), 2);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_turn_a_restart_interrupted_waits_again() {
    let (path, mut store, authority) = temp_store("restart");
    let mut working = request("a");
    working.state = RequestState::Working;
    working.turn.as_mut().unwrap().corrections = 1;
    store.keep_request(&authority, working).unwrap();
    drop(store);
    let mut store = Store::open(&path).unwrap();
    store.settle_requests_on_restart(&authority).unwrap();
    assert_eq!(store.requests(), [request("a")]);
    let revision = store.revision();
    store.settle_requests_on_restart(&authority).unwrap();
    assert_eq!(store.revision(), revision);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_project_has_few_open_requests_and_drops_its_oldest_finished() {
    let (path, mut store, authority) = temp_store("bounds");
    for index in 0..REQUESTS_OPEN_MAX {
        store
            .keep_request(&authority, request(&format!("open-{index}")))
            .unwrap();
    }
    assert!(store.keep_request(&authority, request("more")).is_err());
    for index in 0..=REQUESTS_FINISHED_MAX {
        let mut finished = request(&format!("done-{index}"));
        finished.cancel(dana(), "post".into(), 100 + index as u64);
        store.keep_request(&authority, finished).unwrap();
    }
    assert_eq!(
        store.requests().len(),
        REQUESTS_OPEN_MAX + REQUESTS_FINISHED_MAX
    );
    assert!(store.request("done-0").is_none());
    assert!(store.request("done-1").is_some());
    // A closed one never opens again.
    assert!(store.keep_request(&authority, request("done-1")).is_err());
    // Nor is there a second request of one thread.
    let mut twin = request("twin");
    twin.thread.thread_key = "done-1".into();
    twin.cancel(dana(), "post".into(), 900);
    assert!(store.keep_request(&authority, twin).is_err());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_conversation_is_forgotten_two_weeks_after_the_end() {
    let (path, mut store, authority) = temp_store("forget");
    let mut finished = request("a");
    finished.conversation = Some(RequestConversation {
        reference: ResumeRef::for_provider(
            ResumeProvider::Claude,
            "123e4567-e89b-42d3-a456-426614174000".into(),
        )
        .unwrap(),
        account_id: None,
        directory: "/tmp/checkout".into(),
        commit: None,
        turns: 1,
    });
    finished.cancel(dana(), "post".into(), 100);
    store.keep_request(&authority, finished).unwrap();
    let end = 100 + REQUEST_CONVERSATION_KEPT_MS;
    store
        .forget_old_request_conversations(&authority, end - 1)
        .unwrap();
    assert!(store.request("a").unwrap().conversation.is_some());
    store
        .forget_old_request_conversations(&authority, end)
        .unwrap();
    assert!(store.request("a").unwrap().conversation.is_none());
    store
        .delete_project_and_related_records(&authority, "project-a")
        .unwrap();
    assert!(store.requests().is_empty());
    std::fs::remove_file(path).unwrap();
}
