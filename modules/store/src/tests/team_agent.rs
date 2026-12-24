use super::*;
use termloop_domain::{BUILT_IN_TEAM_AGENT_IDS, TeamAgent, TeamAgentPermission};

fn agent(id: &str) -> TeamAgent {
    TeamAgent {
        id: id.into(),
        name: format!("Agent {id}"),
        description: "Checks a step".into(),
        instructions: "Check it.".into(),
        provider: "claude".into(),
        model: Some("sonnet".into()),
        reasoning: None,
        permission: TeamAgentPermission::Read,
        outside_tools: vec![],
        outside_services: vec![],
    }
}

#[test]
fn team_agents_survive_reopen_and_leave_untouched_state_as_it_was() {
    let path = std::env::temp_dir().join(format!(
        "termloop-team-agents-{}.json",
        termloop_platform::generate_opaque_id()
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    assert!(store.team_agents().is_unused());
    assert_eq!(
        store
            .save_team_agent(&authority, agent("checker"), 0)
            .unwrap(),
        1
    );
    let committed = store.revision();
    // The same content again commits nothing.
    assert_eq!(
        store
            .save_team_agent(&authority, agent("checker"), 1)
            .unwrap(),
        1
    );
    assert_eq!(store.revision(), committed);
    let reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.team_agents(), store.team_agents());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn stale_unknown_built_in_and_invalid_changes_are_refused() {
    let path = std::env::temp_dir().join(format!(
        "termloop-team-agents-{}.json",
        termloop_platform::generate_opaque_id()
    ));
    let authority = issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    store
        .save_team_agent(&authority, agent("checker"), 0)
        .unwrap();
    let before = store.team_agents().clone();
    assert!(matches!(
        store.save_team_agent(&authority, agent("other"), 0),
        Err(StoreError::RevisionConflict)
    ));
    assert!(matches!(
        store.delete_team_agent(&authority, "checker", 0),
        Err(StoreError::RevisionConflict)
    ));
    assert!(matches!(
        store.delete_team_agent(&authority, "missing", 1),
        Err(StoreError::NotFound)
    ));
    for id in BUILT_IN_TEAM_AGENT_IDS {
        assert!(matches!(
            store.delete_team_agent(&authority, id, 1),
            Err(StoreError::ConstraintViolation)
        ));
    }
    assert!(matches!(
        store.save_team_agent(
            &authority,
            TeamAgent {
                name: String::new(),
                ..agent("checker")
            },
            1
        ),
        Err(StoreError::ConstraintViolation)
    ));
    assert_eq!(store.team_agents(), &before);
    assert_eq!(
        store.delete_team_agent(&authority, "checker", 1).unwrap(),
        2
    );
    std::fs::remove_file(path).unwrap();
}

#[test]
fn an_agent_stored_before_outside_tools_loads_and_is_written_unchanged() {
    let stored = r#"{"id":"a","name":"A","description":"B","instructions":"C","provider":"codex","model":null,"reasoning":null,"permission":"write"}"#;
    let agent: TeamAgent = serde_json::from_str(stored).unwrap();
    assert!(agent.outside_tools.is_empty() && agent.is_valid());
    assert_eq!(serde_json::to_string(&agent).unwrap(), stored);
}
