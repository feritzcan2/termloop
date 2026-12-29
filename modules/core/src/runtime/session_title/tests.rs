use super::*;
use crate::session_launch::AgentMcpRole;
use termloop_domain::{ProcessDescriptor, ResumeProvider, ResumeRef};
use termloop_store::{Store, issue_core_write_authority_for_composition};
use termloop_terminal::TerminalService;

const SESSION_ID: &str = "claude-live";
const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const NATIVE_ID: &str = "00000000-0000-4000-8000-000000000001";

struct Fixture {
    core: CoreRuntime,
    path: std::path::PathBuf,
}

impl Fixture {
    fn new(name: Option<&str>, naming: SessionNaming, role: AgentMcpRole) -> Self {
        Self::with_source(name, naming, role, None)
    }

    fn fork(name: &str) -> Self {
        Self::with_source(
            Some(name),
            SessionNaming::AgentManaged,
            AgentMcpRole::Interactive,
            Some("source"),
        )
    }

    fn with_source(
        name: Option<&str>,
        naming: SessionNaming,
        role: AgentMcpRole,
        fork_source: Option<&str>,
    ) -> Self {
        let path =
            std::env::temp_dir().join(format!("termloop-title-{}.json", uuid::Uuid::new_v4()));
        let mut core = CoreRuntime::new(
            Store::open(&path).unwrap(),
            issue_core_write_authority_for_composition(),
            TerminalService::default(),
            7,
        )
        .unwrap();
        core.store
            .insert_session(
                &core.write_authority,
                SessionRecord {
                    id: SESSION_ID.into(),
                    project_id: "project-1".into(),
                    name: name.map(str::to_owned),
                    kind: SessionKind::Agent,
                    process: ProcessDescriptor {
                        program: "claude".into(),
                        args: vec![],
                        cwd: std::env::temp_dir().to_string_lossy().into_owned(),
                        agent_id: Some("claude".into()),
                        template_ref: None,
                        template_version: None,
                    },
                    lifecycle_state: "running".into(),
                    runtime_epoch: 7,
                    launch_selection: Default::default(),
                    archived_at_epoch_ms: None,
                    ask_to_source_session_id: None,
                    fork_source_session_id: fork_source.map(str::to_owned),
                    run_configuration_id: None,
                    improver_target: None,
                    ask_to_continuation: None,
                    resume_ref: ResumeRef::for_provider(ResumeProvider::Claude, NATIVE_ID.into()),
                    resume_launch_guard: None,
                    resume_failure: None,
                    naming,
                    hidden_in_archive: false,
                },
            )
            .unwrap();
        core.agent_observations.insert(
            SESSION_ID.into(),
            crate::AgentObservationCapability {
                token: Some("observation-token".into()),
                runtime_epoch: 7,
                last_signal: None,
                defer_generated_input_until_hook_response: false,
                last_notification_type: None,
                pending_wakes: Default::default(),
                subagents: Default::default(),
                observation: None,
                pending_generated_input: None,
            },
        );
        core.mcp_authorizer
            .register(SESSION_ID.into(), 7, role, TOKEN.into());
        Self { core, path }
    }

    fn automatic(name: Option<&str>) -> Self {
        Self::new(name, SessionNaming::Automatic, AgentMcpRole::Interactive)
    }

    fn submit_prompt(&mut self, at_epoch_ms: u64) {
        self.core
            .record_claude_turn_watch(
                "observation-token",
                SESSION_ID,
                &std::env::temp_dir().join("c.jsonl").display().to_string(),
                "prompt-1",
                at_epoch_ms,
            )
            .unwrap();
    }

    fn name(&self) -> Option<&str> {
        self.core.store.sessions()[0].name.as_deref()
    }

    fn naming(&self) -> SessionNaming {
        self.core.store.sessions()[0].naming
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[test]
fn an_answered_claude_prompt_returns_the_turn_to_work_before_its_tool_ends() {
    let mut fixture = Fixture::automatic(None);
    fixture
        .core
        .configure_agent_observations(
            crate::test_agent_observation_transport(std::env::temp_dir()),
        );
    fixture.submit_prompt(1);
    let observe = |core: &mut CoreRuntime, event: &str, kind: Option<&str>, at: u64| {
        core.record_agent_observation("observation-token", SESSION_ID, event, kind, None, at, at)
            .unwrap();
    };
    let status = |core: &CoreRuntime| core.agent_status_list().unwrap()[0]["status"].clone();
    observe(&mut fixture.core, "UserPromptSubmit", None, 1);
    observe(&mut fixture.core, "PreToolUse", None, 2);
    assert!(fixture.core.plan_claude_answer_checks().is_empty());

    observe(&mut fixture.core, "PermissionRequest", None, 3);
    let superseded = fixture.core.plan_claude_answer_checks().remove(0);
    // Claude repeats an unanswered prompt as a notice; it is the same prompt.
    observe(
        &mut fixture.core,
        "Notification",
        Some("permission_prompt"),
        4,
    );
    assert!(matches!(
        fixture
            .core
            .apply_claude_answer_observation(&superseded, 5, 5),
        Err(CoreError::CapabilityDenied)
    ));
    assert_eq!(status(&fixture.core), "awaitingInput");
    let check = fixture.core.plan_claude_answer_checks().remove(0);
    assert_eq!(check.awaiting_since_epoch_ms, 3);
    assert!(
        fixture
            .core
            .apply_claude_answer_observation(&check, 5, 5)
            .unwrap()
    );
    assert_eq!(status(&fixture.core), "working");
    assert!(fixture.core.plan_claude_answer_checks().is_empty());
    // The resumed turn can still be interrupted, or ask again.
    assert_eq!(fixture.core.plan_claude_interrupt_checks().len(), 1);
    observe(&mut fixture.core, "PermissionRequest", None, 6);
    assert_eq!(
        fixture.core.plan_claude_answer_checks()[0].awaiting_since_epoch_ms,
        6
    );
    observe(&mut fixture.core, "PostToolUseFailure", None, 7);
    assert_eq!(status(&fixture.core), "working");
}

#[test]
fn claude_title_replaces_the_prompt_and_follows_a_later_change() {
    for first_name in [Some("sidebar isimleri niye alakasız oluyor"), None] {
        let mut fixture = Fixture::automatic(first_name);
        assert!(fixture.core.plan_claude_title_checks(1_000).is_empty());
        fixture.submit_prompt(1_000);
        let check = fixture.core.plan_claude_title_checks(1_500).remove(0);
        assert_eq!(check.native_session_id, NATIVE_ID);
        assert!(
            fixture
                .core
                .apply_claude_title(&check, "Sidebar başlıkları")
                .unwrap()
        );
        assert_eq!(fixture.name(), Some("Sidebar başlıkları"));
        let revision = fixture.core.state_revision();
        assert!(
            !fixture
                .core
                .apply_claude_title(&check, "Sidebar başlıkları")
                .unwrap()
        );
        assert_eq!(fixture.core.state_revision(), revision);
        // Accepting a plan gives the conversation a new title.
        assert!(
            fixture
                .core
                .apply_claude_title(&check, "Plan title")
                .unwrap()
        );
        assert_eq!(fixture.naming(), SessionNaming::Automatic);
    }
}

#[test]
fn a_title_is_read_during_the_turn_and_shortly_after_a_short_one() {
    let mut fixture = Fixture::automatic(Some("prompt"));
    fixture.submit_prompt(1_000);
    let later = 1_000 + TITLE_WINDOW_MS + 1;
    assert_eq!(fixture.core.plan_claude_title_checks(later).len(), 1);
    fixture.core.claude_turn_watches.remove(SESSION_ID);
    assert_eq!(fixture.core.plan_claude_title_checks(2_000).len(), 1);
    assert!(fixture.core.plan_claude_title_checks(later).is_empty());
}

#[test]
fn a_name_the_user_gave_is_never_replaced_or_questioned() {
    let mut fixture = Fixture::automatic(Some("prompt"));
    fixture.submit_prompt(1_000);
    let planned = fixture.core.plan_claude_title_checks(1_000).remove(0);
    fixture
        .core
        .handle(
            "session.rename",
            json!({ "sessionId": SESSION_ID, "name": "Mine" }),
        )
        .unwrap();
    // The check was already on its way when the user renamed the Session.
    assert!(
        !fixture
            .core
            .apply_claude_title(&planned, "Claude's title")
            .unwrap()
    );
    assert!(fixture.core.plan_claude_title_checks(1_000).is_empty());
    assert_eq!(
        fixture
            .core
            .set_session_title(TOKEN, "Agent title")
            .unwrap(),
        json!({ "status": "kept", "title": "Mine" })
    );
    for _ in 0..PROMPTS_PER_TITLE_CHECK * 2 {
        assert!(
            fixture
                .core
                .session_title_check_for_prompt(SESSION_ID)
                .is_none()
        );
    }
    assert_eq!(fixture.name(), Some("Mine"));
}

#[test]
fn a_title_the_agent_set_outranks_the_provider_title() {
    let mut fixture = Fixture::automatic(Some("prompt"));
    fixture.submit_prompt(1_000);
    let check = fixture.core.plan_claude_title_checks(1_000).remove(0);
    assert_eq!(
        fixture.core.set_session_title(TOKEN, " New work ").unwrap(),
        json!({ "status": "updated", "title": "New work" })
    );
    assert_eq!(fixture.naming(), SessionNaming::AgentManaged);
    assert!(!fixture.core.apply_claude_title(&check, "First").unwrap());
    assert_eq!(
        fixture.core.set_session_title(TOKEN, "New work").unwrap()["status"],
        "unchanged"
    );
    for invalid in ["", "  ", "two\nlines", &"x".repeat(81)] {
        assert!(matches!(
            fixture.core.set_session_title(TOKEN, invalid),
            Err(CoreError::InvalidParams(field)) if field == "title"
        ));
    }
    assert!(fixture.core.set_session_title("other", "New work").is_err());
    assert_eq!(fixture.name(), Some("New work"));
}

#[test]
fn every_tenth_prompt_asks_whether_the_title_still_fits() {
    let mut fixture = Fixture::automatic(Some("Login fix"));
    let ask = |fixture: &mut Fixture| {
        fixture
            .core
            .session_title_check_for_prompt(SESSION_ID)
            .is_some_and(|context| context.contains("Login fix"))
    };
    let asked = (0..20).map(|_| ask(&mut fixture)).collect::<Vec<_>>();
    assert_eq!(
        asked
            .iter()
            .enumerate()
            .filter_map(|(index, asked)| asked.then_some(index + 1))
            .collect::<Vec<_>>(),
        [10, 20]
    );
    // A title the Agent just set starts the count again.
    for _ in 0..9 {
        assert!(!ask(&mut fixture));
    }
    fixture.core.set_session_title(TOKEN, "Login fix").unwrap();
    assert!(!ask(&mut fixture));
}

#[test]
fn a_fork_is_asked_at_its_first_prompt_while_it_shows_its_source_name() {
    let asked = |fixture: &mut Fixture, prompts: u32| {
        (1..=prompts)
            .filter(|_| {
                fixture
                    .core
                    .session_title_check_for_prompt(SESSION_ID)
                    .is_some()
            })
            .count()
    };
    let mut fork = Fixture::fork("Login fix fork-1");
    assert_eq!(asked(&mut fork, 1), 1);
    assert_eq!(asked(&mut fork, PROMPTS_PER_TITLE_CHECK - 1), 0);
    assert_eq!(asked(&mut fork, 1), 1);

    // Keeping the name is an answer too, so the next prompt does not ask again.
    let mut kept = Fixture::fork("Login fix fork-1");
    assert_eq!(asked(&mut kept, 1), 1);
    kept.core
        .set_session_title(TOKEN, "Login fix fork-1")
        .unwrap();
    assert_eq!(asked(&mut kept, PROMPTS_PER_TITLE_CHECK - 1), 0);

    let mut retitled = Fixture::fork("Pasta recipes");
    assert_eq!(asked(&mut retitled, PROMPTS_PER_TITLE_CHECK - 1), 0);
    // The same words on a Session that is no fork are just its name.
    let mut named = Fixture::automatic(Some("Compare fork-1"));
    assert_eq!(asked(&mut named, PROMPTS_PER_TITLE_CHECK - 1), 0);
}

#[test]
fn only_an_interactive_agent_may_retitle_itself() {
    let mut fixture = Fixture::new(
        Some("Helper"),
        SessionNaming::Automatic,
        AgentMcpRole::Helper { request_id: None },
    );
    assert!(matches!(
        fixture.core.set_session_title(TOKEN, "Other"),
        Err(CoreError::CapabilityDenied)
    ));
    for _ in 0..PROMPTS_PER_TITLE_CHECK {
        assert!(
            fixture
                .core
                .session_title_check_for_prompt(SESSION_ID)
                .is_none()
        );
    }
}

#[test]
fn an_older_nameless_session_may_still_be_titled_by_its_agent() {
    let mut fixture = Fixture::new(None, SessionNaming::Fixed, AgentMcpRole::Interactive);
    assert_eq!(
        fixture.core.set_session_title(TOKEN, "New work").unwrap(),
        json!({ "status": "updated", "title": "New work" })
    );
    assert_eq!(fixture.naming(), SessionNaming::AgentManaged);
}

#[test]
fn a_resumed_conversation_is_titled_without_a_new_prompt() {
    let start = |fixture: &mut Fixture, transcript: String| {
        fixture.core.observation_transport =
            Some(crate::test_agent_observation_transport(std::env::temp_dir()));
        fixture
            .core
            .record_provider_hook_observation(
                "observation-token",
                SESSION_ID,
                crate::ProviderHookObservationInput {
                    event_name: "SessionStart".into(),
                    notification_type: None,
                    native_session_id: Some(NATIVE_ID.into()),
                    start_source: None,
                    provider_model_id: None,
                    permission_mode: None,
                    reasoning_level: None,
                    transcript_path: Some(transcript),
                    prompt_id: None,
                    plan: None,
                    pending_wakes: None,
                    subagent: None,
                },
                1,
                1_000,
            )
            .unwrap();
    };
    let transcript = std::env::temp_dir().join("c.jsonl").display().to_string();

    let mut fixture = Fixture::automatic(Some("the raw first prompt"));
    start(&mut fixture, transcript.clone());
    let check = fixture.core.plan_claude_title_checks(1_000).remove(0);
    assert!(
        fixture
            .core
            .apply_claude_title(&check, "Login fix")
            .unwrap()
    );
    assert_eq!(fixture.name(), Some("Login fix"));
    assert!(
        fixture
            .core
            .plan_claude_title_checks(1_000 + TITLE_WINDOW_MS + 1)
            .is_empty()
    );

    let mut named = Fixture::new(
        Some("Mine"),
        SessionNaming::Fixed,
        AgentMcpRole::Interactive,
    );
    start(&mut named, transcript);
    assert!(named.core.plan_claude_title_checks(1_000).is_empty());

    let mut relative = Fixture::automatic(Some("prompt"));
    start(&mut relative, "c.jsonl".into());
    assert!(relative.core.plan_claude_title_checks(1_000).is_empty());
}
