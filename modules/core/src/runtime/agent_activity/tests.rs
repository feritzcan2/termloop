use termloop_agents::{AgentObservation, AgentSignal, AgentSignalSource, reduce_observation};
use termloop_domain::{ProcessDescriptor, SessionKind, SessionRecord};
use termloop_store::Store;
use termloop_terminal::TerminalService;

use super::ObservedAgentActivity;
use crate::CoreRuntime;

fn session(id: &str, kind: SessionKind) -> SessionRecord {
    SessionRecord {
        launch_selection: Default::default(),
        id: id.into(),
        project_id: "project-1".into(),
        name: None,
        kind,
        process: ProcessDescriptor {
            program: "claude".into(),
            args: vec![],
            cwd: "/tmp".into(),
            agent_id: Some("claude".into()),
            template_ref: None,
            template_version: None,
        },
        lifecycle_state: "exited".into(),
        runtime_epoch: 1,
        archived_at_epoch_ms: None,
        ask_to_source_session_id: None,
        fork_source_session_id: None,
        run_configuration_id: None,
        improver_target: None,
        ask_to_continuation: None,
        resume_ref: None,
        resume_launch_guard: None,
        resume_failure: None,
        naming: Default::default(),
        hidden_in_archive: false,
    }
}

fn open(path: &std::path::Path) -> CoreRuntime {
    CoreRuntime::new(
        Store::open(path).unwrap(),
        termloop_store::issue_core_write_authority_for_composition(),
        TerminalService::default(),
        2,
    )
    .unwrap()
}

fn runtime() -> (CoreRuntime, std::path::PathBuf) {
    let path = std::env::temp_dir().join(format!(
        "termloop-core-activity-{}-{}.json",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let authority = termloop_store::issue_core_write_authority_for_composition();
    let mut store = Store::open(&path).unwrap();
    for id in ["agent-1", "agent-2"] {
        store
            .insert_session(&authority, session(id, SessionKind::Agent))
            .unwrap();
    }
    drop(store);
    (open(&path), path)
}

fn last_activity(runtime: &CoreRuntime, session_id: &str) -> serde_json::Value {
    runtime
        .agent_status_list()
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .find(|status| status["sessionId"] == session_id)
        .unwrap()["lastActivityAtEpochMs"]
        .clone()
}

/// Feeds one signal through the status reducer, as every ingress path does.
fn signal(
    runtime: &mut CoreRuntime,
    observation: &mut Option<AgentObservation>,
    signal: AgentSignal,
    at: u64,
) -> bool {
    let previous = *observation;
    let next = reduce_observation(previous, signal, AgentSignalSource::Hook, at, at);
    *observation = Some(next);
    runtime
        .record_agent_activity("agent-1", previous, signal, next)
        .unwrap()
}

#[test]
fn prompts_and_turn_ends_are_activity_but_a_resumed_process_is_not() {
    let (mut runtime, path) = runtime();
    assert!(last_activity(&runtime, "agent-1").is_null());

    // A brand-new Agent counts from its launch until it is first used.
    let mut observation = None;
    assert!(signal(
        &mut runtime,
        &mut observation,
        AgentSignal::SessionStarted,
        10
    ));
    assert!(signal(
        &mut runtime,
        &mut observation,
        AgentSignal::PromptSubmitted,
        20
    ));
    assert!(!signal(
        &mut runtime,
        &mut observation,
        AgentSignal::ToolStarted,
        25
    ));
    assert_eq!(last_activity(&runtime, "agent-1"), 20);
    assert!(signal(
        &mut runtime,
        &mut observation,
        AgentSignal::Stopped,
        30
    ));
    assert!(!signal(
        &mut runtime,
        &mut observation,
        AgentSignal::IdleNotified,
        90
    ));
    assert_eq!(last_activity(&runtime, "agent-1"), 30);

    // The daemon restarts and resumes the Agent much later.
    drop(runtime);
    let mut runtime = open(&path);
    let mut observation = None;
    runtime.resume_reservations.insert("agent-1".into());
    assert!(!signal(
        &mut runtime,
        &mut observation,
        AgentSignal::SessionStarted,
        5_000
    ));
    runtime.resume_reservations.remove("agent-1");
    assert!(!signal(
        &mut runtime,
        &mut observation,
        AgentSignal::IdleNotified,
        6_000
    ));
    assert_eq!(last_activity(&runtime, "agent-1"), 30);

    assert!(signal(
        &mut runtime,
        &mut observation,
        AgentSignal::PromptSubmitted,
        7_000
    ));
    assert_eq!(last_activity(&runtime, "agent-1"), 7_000);
    let _ = std::fs::remove_file(path);
}

#[test]
fn resuming_an_agent_without_a_record_leaves_it_to_the_backfill() {
    let (mut runtime, path) = runtime();
    runtime.resume_reservations.insert("agent-1".into());
    let mut observation = None;
    assert!(!signal(
        &mut runtime,
        &mut observation,
        AgentSignal::SessionStarted,
        5_000
    ));
    assert!(last_activity(&runtime, "agent-1").is_null());

    let recovered = || {
        ObservedAgentActivity(vec![
            ("agent-1".into(), 40),
            ("agent-2".into(), 50),
            ("gone".into(), 60),
        ])
    };
    // Used while history was being read: its own report stays.
    assert!(signal(
        &mut runtime,
        &mut observation,
        AgentSignal::PromptSubmitted,
        6_000
    ));
    assert!(runtime.apply_agent_activity_backfill(recovered()).unwrap());
    assert_eq!(last_activity(&runtime, "agent-1"), 6_000);
    assert_eq!(last_activity(&runtime, "agent-2"), 50);
    assert!(!runtime.apply_agent_activity_backfill(recovered()).unwrap());
    let _ = std::fs::remove_file(path);
}
