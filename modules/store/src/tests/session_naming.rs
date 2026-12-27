use super::*;
use termloop_domain::SessionNaming;

struct Older {
    id: &'static str,
    template: &'static str,
    name: Option<&'static str>,
    /// One provenance field set on the record.
    extra: Option<(&'static str, serde_json::Value)>,
    expected: SessionNaming,
}

fn older(
    id: &'static str,
    template: &'static str,
    name: Option<&'static str>,
    expected: SessionNaming,
) -> Older {
    Older {
        id,
        template,
        name,
        extra: None,
        expected,
    }
}

fn older_sessions() -> Vec<Older> {
    use SessionNaming::{AgentManaged, Automatic, Fixed};
    let mut sessions = vec![
        older(
            "prompt",
            "builtin.quick-action.free-prompt",
            Some("fix the login"),
            Automatic,
        ),
        older("plain", "builtin.agent.interactive", None, Automatic),
        older("task", "builtin.agent.task-kickoff", None, Automatic),
        older(
            "profile",
            "builtin.agent-profile.test-gap-finder",
            Some("Test gaps · x"),
            AgentManaged,
        ),
        older(
            "fork",
            "builtin.agent.interactive",
            Some("fix fork-1"),
            AgentManaged,
        ),
        older(
            "steward",
            "builtin.assistant.activation",
            Some("Project Steward"),
            Fixed,
        ),
        older(
            "steward-task",
            "builtin.steward.task-assignment",
            Some("Ship it"),
            Fixed,
        ),
        older(
            "workflow",
            "builtin.agent.task-workflow",
            Some("Review -> Fix"),
            Fixed,
        ),
        older(
            "evaluator",
            "builtin.agent.playbook-evaluator",
            Some("Playbook evaluation"),
            Fixed,
        ),
        older("helper", "builtin.agent.ask-to-helper", None, Fixed),
        older(
            "named-helper",
            "builtin.agent.ask-to-helper",
            Some("Reviewer"),
            Fixed,
        ),
    ];
    for session in &mut sessions {
        session.extra = match session.id {
            "fork" => Some(("fork_source_session_id", json!("prompt"))),
            "helper" | "named-helper" => Some(("ask_to_source_session_id", json!("prompt"))),
            _ => None,
        };
    }
    sessions
}

fn record(session: &Older) -> serde_json::Value {
    let mut record = json!({
        "id": session.id,
        "project_id": "project",
        "name": session.name,
        "kind": "Agent",
        "process": {
            "program": "claude",
            "args": [],
            "cwd": "/tmp",
            "agent_id": "claude",
            "template_ref": session.template,
            "template_version": 1,
        },
        "lifecycle_state": "exited",
        "runtime_epoch": 1,
    });
    if let Some((key, value)) = &session.extra {
        record[*key] = value.clone();
    }
    record
}

#[test]
fn an_older_name_counts_as_derived_unless_it_names_a_role() {
    let path = std::env::temp_dir().join(format!(
        "termloop-store-session-naming-{}.json",
        uuid::Uuid::new_v4()
    ));
    let expected = older_sessions();
    let mut deleted = record(&expected[0]);
    deleted["id"] = json!("deleted");
    std::fs::write(
        &path,
        serde_json::to_vec(&json!({
            "schema_version": CURRENT_SCHEMA_VERSION,
            "revision": 2,
            "projects": [],
            "sessions": expected.iter().map(record).collect::<Vec<_>>(),
            "agent_conversation_readiness": expected
                .iter()
                .map(|session| json!({ "sessionId": session.id, "readiness": "resumable" }))
                .collect::<Vec<_>>(),
            "deleted_sessions": [{
                "session": deleted,
                "deleted_at_epoch_ms": 1,
                "conversation_readiness": "resumable",
            }],
        }))
        .unwrap(),
    )
    .unwrap();

    let mut store = Store::open(&path).unwrap();
    for session in &expected {
        let naming = store
            .sessions()
            .iter()
            .find(|stored| stored.id == session.id)
            .unwrap()
            .naming;
        assert_eq!(naming, session.expected, "{}", session.id);
    }
    assert_eq!(
        store.deleted_sessions()[0].session.naming,
        SessionNaming::Automatic
    );

    // The answer is written once, so a name the user gives from now on is not
    // mistaken for older state at the next start.
    store
        .rename_session(
            &issue_core_write_authority_for_composition(),
            "prompt",
            Some("Mine".into()),
            SessionNaming::Fixed,
        )
        .unwrap();
    drop(store);
    let persisted: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(
        persisted["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|session| session["naming"].is_string())
    );
    let reopened = Store::open(&path).unwrap();
    let renamed = &reopened.sessions()[0];
    assert_eq!(renamed.name.as_deref(), Some("Mine"));
    assert!(renamed.name_is_fixed());
    let _ = std::fs::remove_file(path);
}

/// A personal Agent's record needs its saved profile to load, so its template
/// is asked directly.
#[test]
fn a_personal_agent_keeps_its_name_until_it_retitles_itself() {
    let mut state = json!({ "sessions": [record(&older(
        "personal",
        "builtin.agent.personal",
        Some("Reviewer · x"),
        SessionNaming::AgentManaged,
    ))] });
    assert!(crate::session_naming::derive_missing_session_naming(&mut state).unwrap());
    assert_eq!(state["sessions"][0]["naming"], "agentManaged");
    assert!(!crate::session_naming::derive_missing_session_naming(&mut state).unwrap());
}
