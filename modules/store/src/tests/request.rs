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

fn buildable(id: &str) -> RequestRecord {
    let mut request = request(id);
    let definition = termloop_domain::RequestDefinition {
        id: "definition".into(),
        title: "Payments export".into(),
        goal: "Export a month.".into(),
        acceptance_criteria: vec!["Every payment is there.".into()],
        out_of_scope: vec![],
        notes: None,
        state: termloop_domain::RequestDefinitionState::Open,
        decided_by: None,
        decided_at_epoch_ms: None,
    };
    request.turn = None;
    request.definition = Some(definition);
    request.build = Some(termloop_domain::RequestBuild::new(
        termloop_domain::RequestFlowBuild {
            team_agent_id: "writer".into(),
            base_branch: "main".into(),
        },
        "Writer".into(),
    ));
    request.approve(dana(), format!("approved-{id}"), 20);
    request
}

#[test]
fn a_build_and_its_work_are_stored_together_and_once() {
    let (path, mut store, authority) = temp_store("build");
    let approved = buildable("a");
    store.keep_request(&authority, approved.clone()).unwrap();
    let work = |id: &str, request: &RequestRecord| termloop_domain::AgentWorkRecord {
        project_id: "project-a".into(),
        source: termloop_domain::AgentWorkSource::Request,
        request: Some(termloop_domain::AgentWorkRequest::new(
            request.id.clone(),
            request.definition.as_ref().unwrap(),
        )),
        ..super::agent_work::work(id)
    };
    let started = |id: &str, attempts| {
        let mut next = approved.clone();
        let build = next.build.as_mut().unwrap();
        build.attempts = attempts;
        build.work = Some(termloop_domain::RequestBuildWork {
            id: id.into(),
            state: termloop_domain::AgentWorkState::Queued,
            failure: None,
            repository: None,
            pull_request_number: None,
        });
        next
    };
    // Not the work it names, not counted, or of another request.
    for (next, work) in [
        (started("w1", 1), work("w2", &approved)),
        (started("w1", 0), work("w1", &approved)),
        (started("w1", 1), work("w1", &buildable("b"))),
    ] {
        assert!(store.start_request_build(&authority, next, work).is_err());
    }
    assert!(store.agent_work().is_empty());
    store
        .start_request_build(&authority, started("w1", 1), work("w1", &approved))
        .unwrap();
    drop(store);
    let mut store = Store::open(&path).unwrap();
    assert_eq!(store.agent_work().len(), 1);
    assert!(
        store
            .start_request_build(&authority, started("w2", 2), work("w2", &approved))
            .is_err()
    );
    assert_eq!(store.agent_work().len(), 1);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_request_flow_is_kept_with_its_project_and_absent_until_it_is_set() {
    let (path, mut store, authority) = temp_store("flow");
    store
        .set_request_flow_build(&authority, "project-a", None)
        .unwrap();
    assert!(
        !std::fs::read_to_string(&path)
            .unwrap()
            .contains("request_flows")
    );
    let build = termloop_domain::RequestFlowBuild {
        team_agent_id: "writer".into(),
        base_branch: "main".into(),
    };
    for _ in 0..2 {
        store
            .set_request_flow_build(&authority, "project-a", Some(build.clone()))
            .unwrap();
    }
    assert!(
        store
            .set_request_flow_build(&authority, "elsewhere", Some(build.clone()))
            .is_err()
    );
    drop(store);
    let mut store = Store::open(&path).unwrap();
    let flow = store.request_flow("project-a").unwrap();
    assert_eq!((flow.revision, flow.build.as_ref()), (1, Some(&build)));
    store
        .set_request_flow_build(&authority, "project-a", None)
        .unwrap();
    assert_eq!(store.request_flow("project-a").unwrap().revision, 2);
    std::fs::remove_file(path).unwrap();
}
