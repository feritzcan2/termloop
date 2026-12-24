use super::*;
use termloop_domain::{
    PlaybookDecisionActor, WorkflowAssistantAuthor, WorkflowAssistantConversation,
    WorkflowAssistantFailure, WorkflowAssistantMessage, WorkflowAssistantTurn,
    WorkflowAssistantTurnState,
};

fn temp_store(label: &str) -> (std::path::PathBuf, Store, CoreWriteAuthority) {
    let path = std::env::temp_dir().join(format!(
        "termloop-store-assistant-{label}-{}-{}.json",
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
    (path, store, authority)
}

fn project(id: &str) -> ProjectRecord {
    ProjectRecord {
        id: id.into(),
        name: id.into(),
        folder_path: format!("/tmp/{id}"),
    }
}

fn working() -> WorkflowAssistantConversation {
    let mut conversation = WorkflowAssistantConversation::new("project-a".into());
    conversation.say(WorkflowAssistantMessage {
        id: "message".into(),
        author: WorkflowAssistantAuthor::Admin {
            actor: PlaybookDecisionActor::Device {
                device_id: "0a".repeat(16),
                device_name: "Ada".into(),
            },
        },
        text: "Ask about tests".into(),
        sent_at_epoch_ms: 1,
        subject: None,
        proposal_id: None,
    });
    conversation.turn = Some(WorkflowAssistantTurn {
        id: "turn".into(),
        message_id: "message".into(),
        state: WorkflowAssistantTurnState::Working,
        counts_changes: false,
        count_failure: None,
        ran_under_project_id: None,
        corrections: 0,
        started_at_epoch_ms: Some(2),
        failure: None,
        detail: None,
    });
    conversation
}

#[test]
fn an_answer_a_restart_interrupted_fails_with_its_reason() {
    let (path, mut store, authority) = temp_store("restart");
    store
        .advance_workflow_assistant_conversation(&authority, working())
        .unwrap();
    // The conversation moved on, so an older copy of it is refused.
    assert!(
        store
            .advance_workflow_assistant_conversation(&authority, working())
            .is_err()
    );
    drop(store);

    let mut store = Store::open(&path).unwrap();
    store
        .settle_workflow_assistant_on_restart(&authority)
        .unwrap();
    let conversation = store.workflow_assistant_conversation("project-a").unwrap();
    assert_eq!(conversation.messages.len(), 1);
    let turn = conversation.turn.as_ref().unwrap();
    assert_eq!(turn.state, WorkflowAssistantTurnState::Failed);
    assert_eq!(
        turn.failure,
        Some(WorkflowAssistantFailure::ServerRestarted)
    );
    let revision = store.revision();
    store
        .settle_workflow_assistant_on_restart(&authority)
        .unwrap();
    assert_eq!(store.revision(), revision);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_transaction_is_written_whole_or_leaves_nothing() {
    let (path, mut store, authority) = temp_store("transaction");
    let on_disk = std::fs::read(&path).unwrap();
    let revision = store.revision();

    let transaction = store.begin_transaction(&authority).unwrap();
    assert!(store.begin_transaction(&authority).is_err());
    store
        .insert_project(&authority, project("project-b"))
        .unwrap();
    assert_eq!(store.projects().len(), 2);
    // A write's own rules hold inside.
    assert!(
        store
            .insert_project(&authority, project("project-b"))
            .is_err()
    );
    assert_eq!(std::fs::read(&path).unwrap(), on_disk);
    store.roll_back_transaction(&authority, transaction);
    assert_eq!((store.projects().len(), store.revision()), (1, revision));

    let transaction = store.begin_transaction(&authority).unwrap();
    store
        .insert_project(&authority, project("project-b"))
        .unwrap();
    store
        .insert_project(&authority, project("project-c"))
        .unwrap();
    store.commit_transaction(&authority, transaction).unwrap();
    drop(store);
    assert_eq!(Store::open(&path).unwrap().projects().len(), 3);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn the_providers_conversation_survives_a_restart_and_older_state_has_none() {
    let (path, mut store, authority) = temp_store("continuation");
    let mut conversation = working();
    let older = serde_json::to_string(&conversation).unwrap();
    assert!(!older.contains("continuation"));
    assert_eq!(
        serde_json::from_str::<WorkflowAssistantConversation>(&older).unwrap(),
        conversation
    );
    conversation.continuation = Some(termloop_domain::WorkflowAssistantContinuation {
        resume_ref: termloop_domain::ResumeRef {
            provider: termloop_domain::ResumeProvider::Claude,
            native_session_id: "123e4567-e89b-42d3-a456-426614174000".into(),
        },
        account_id: Some("default".into()),
        instructions_version: 3,
    });
    store
        .advance_workflow_assistant_conversation(&authority, conversation.clone())
        .unwrap();
    drop(store);
    let mut store = Store::open(&path).unwrap();
    store
        .settle_workflow_assistant_on_restart(&authority)
        .unwrap();
    let kept = store.workflow_assistant_conversation("project-a").unwrap();
    assert_eq!(kept.continuation, conversation.continuation);
    // A reference no provider could have given is not kept.
    let mut wrong = kept.clone();
    wrong
        .continuation
        .as_mut()
        .unwrap()
        .resume_ref
        .native_session_id = "--resume".into();
    assert!(
        store
            .advance_workflow_assistant_conversation(&authority, wrong)
            .is_err()
    );
    std::fs::remove_file(path).unwrap();
}

#[test]
fn an_answer_about_the_container_engine_is_kept_with_the_runs_of_a_project() {
    let (path, mut store, authority) = temp_store("container-help");
    let mut conversation = working();
    conversation.project_id = termloop_domain::CONTAINER_ASSISTANT_CONVERSATION_ID.into();
    let turn = conversation.turn.as_mut().unwrap();
    turn.ran_under_project_id = Some("project-a".into());
    store
        .advance_workflow_assistant_conversation(&authority, conversation)
        .unwrap();
    drop(store);
    // The server stopped in the middle of it: that is how this one ended.
    let mut store = Store::open(&path).unwrap();
    store.keep_run_history(&authority, true);
    store
        .settle_workflow_assistant_on_restart(&authority)
        .unwrap();
    let conversation =
        store.workflow_assistant_conversation(termloop_domain::CONTAINER_ASSISTANT_CONVERSATION_ID);
    let turn = conversation.unwrap().turn.as_ref().unwrap();
    assert_eq!(turn.state, WorkflowAssistantTurnState::Failed);
    let _ = std::fs::remove_file(path);
}
