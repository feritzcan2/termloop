use super::*;
use termloop_domain::{
    PLAYBOOK_STEP_CONVERSATIONS_PER_PROJECT_MAX, PlaybookStepAnswer, PlaybookStepConversation,
    ResumeProvider, ResumeRef,
};

fn known(task: &str, step: &str, agent: &str, at: u64) -> PlaybookStepConversation {
    PlaybookStepConversation {
        project_id: "project-cleanup".into(),
        task_id: task.into(),
        milestone_id: step.into(),
        team_agent_id: agent.into(),
        entry: 0,
        head_commit: Some("a".repeat(40)),
        answer: PlaybookStepAnswer::Yes,
        resume_ref: ResumeRef::for_provider(
            ResumeProvider::Claude,
            format!("123e4567-e89b-42d3-a456-{at:012}"),
        )
        .unwrap(),
        account_id: None,
        instructions: u64::MAX,
        finished_at_epoch_ms: at,
    }
}

#[test]
fn one_conversation_is_kept_per_step_and_agent_until_its_task_goes() {
    let path = std::env::temp_dir().join(format!(
        "termloop-store-step-conversation-{}.json",
        termloop_platform::generate_uuid_v4()
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    insert_cleanup_task(&mut store, &authority, "task");
    let has_any = || {
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("playbook_step_conversations")
    };
    // State without one is the state of before, in both directions.
    assert!(!has_any());
    for next in [
        known("task", "review", "reviewer", 1),
        known("task", "review", "other", 2),
        known("task", "review", "reviewer", 3),
    ] {
        store
            .keep_playbook_step_conversation(&authority, next)
            .unwrap();
    }
    assert!(
        store
            .keep_playbook_step_conversation(&authority, known("gone", "review", "reviewer", 4))
            .is_err()
    );
    let kept = |store: &Store| {
        store
            .playbook_step_conversations()
            .iter()
            .map(|known| known.finished_at_epoch_ms)
            .collect::<Vec<_>>()
    };
    assert_eq!(kept(&store), [2, 3]);
    drop(store);
    let mut store = Store::open(&path).unwrap();
    assert_eq!(kept(&store), [2, 3]);

    store.state.playbook_step_conversations = (0..PLAYBOOK_STEP_CONVERSATIONS_PER_PROJECT_MAX)
        .map(|index| known("task", &format!("step-{index}"), "reviewer", index as u64))
        .collect();
    store
        .keep_playbook_step_conversation(&authority, known("task", "review", "reviewer", 9_999))
        .unwrap();
    let all = kept(&store);
    assert_eq!(all.len(), PLAYBOOK_STEP_CONVERSATIONS_PER_PROJECT_MAX);
    assert!(!all.contains(&0) && all.contains(&9_999));

    store.delete_task(&authority, "task").unwrap();
    assert!(kept(&store).is_empty() && !has_any());
    std::fs::remove_file(path).unwrap();
}
