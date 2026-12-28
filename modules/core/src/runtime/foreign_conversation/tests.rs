use super::*;
use crate::{AgentObservationCapability, ProviderHookObservationInput};
use termloop_domain::{ResumeProvider, ResumeRef};
use termloop_store::{Store, issue_core_write_authority_for_composition};
use termloop_terminal::TerminalService;

const SESSION_ID: &str = "claude-live";
const TOKEN: &str = "observation-token";
const SHOWN: &str = "00000000-0000-4000-8000-000000000001";
const OTHER: &str = "00000000-0000-4000-8000-000000000002";

struct Fixture {
    core: CoreRuntime,
    path: std::path::PathBuf,
    sequence: u64,
}

impl Fixture {
    /// A running Claude Session that rests on `SHOWN` after one turn.
    fn new() -> Self {
        let path =
            std::env::temp_dir().join(format!("termloop-foreign-{}.json", uuid::Uuid::new_v4()));
        let mut core = CoreRuntime::new(
            Store::open(&path).unwrap(),
            issue_core_write_authority_for_composition(),
            TerminalService::default(),
            1,
        )
        .unwrap();
        core.configure_agent_observations(crate::test_agent_observation_transport(
            std::env::temp_dir(),
        ));
        core.store
            .insert_session(
                &core.write_authority,
                termloop_domain::SessionRecord {
                    launch_selection: Default::default(),
                    id: SESSION_ID.into(),
                    project_id: "project-1".into(),
                    name: None,
                    kind: termloop_domain::SessionKind::Agent,
                    process: termloop_domain::ProcessDescriptor {
                        program: "claude".into(),
                        args: vec![],
                        cwd: std::env::temp_dir().to_string_lossy().into_owned(),
                        agent_id: Some("claude".into()),
                        template_ref: None,
                        template_version: None,
                    },
                    lifecycle_state: "running".into(),
                    runtime_epoch: 1,
                    archived_at_epoch_ms: None,
                    ask_to_source_session_id: None,
                    fork_source_session_id: None,
                    run_configuration_id: None,
                    improver_target: None,
                    ask_to_continuation: None,
                    resume_ref: ResumeRef::for_provider(ResumeProvider::Claude, SHOWN.into()),
                    resume_launch_guard: None,
                    resume_failure: None,
                    naming: Default::default(),
                    hidden_in_archive: false,
                },
            )
            .unwrap();
        core.agent_observations.insert(
            SESSION_ID.into(),
            AgentObservationCapability {
                token: Some(TOKEN.into()),
                runtime_epoch: 1,
                last_signal: None,
                defer_generated_input_until_hook_response: false,
                last_notification_type: None,
                pending_wakes: Default::default(),
                subagents: Default::default(),
                observation: None,
                pending_generated_input: None,
            },
        );
        let mut fixture = Self {
            core,
            path,
            sequence: 0,
        };
        fixture.observe("UserPromptSubmit", SHOWN, None);
        fixture.observe("Stop", SHOWN, None);
        assert_eq!(fixture.shown(), ("idle".into(), SHOWN.into()));
        fixture
    }

    fn observe(&mut self, event: &str, conversation: &str, source: Option<&str>) {
        self.sequence += 1;
        self.core
            .record_provider_hook_observation(
                TOKEN,
                SESSION_ID,
                ProviderHookObservationInput {
                    event_name: event.into(),
                    notification_type: None,
                    native_session_id: Some(conversation.into()),
                    start_source: source.map(str::to_owned),
                    provider_model_id: None,
                    permission_mode: None,
                    reasoning_level: None,
                    transcript_path: None,
                    prompt_id: None,
                    plan: None,
                    pending_wakes: None,
                    subagent: None,
                },
                self.sequence,
                self.sequence,
            )
            .unwrap();
    }

    /// The projected status and the conversation a restart would resume.
    fn shown(&self) -> (String, String) {
        let status = self.core.agent_status_list().unwrap()[0]["status"]
            .as_str()
            .unwrap()
            .to_owned();
        let resume_ref = self.core.store.sessions()[0].resume_ref.clone().unwrap();
        (status, resume_ref.native_session_id)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[test]
fn a_spare_background_conversation_neither_replaces_nor_ends_the_one_on_show() {
    let mut fixture = Fixture::new();
    fixture.observe("SessionStart", OTHER, Some("startup"));
    assert_eq!(fixture.shown(), ("idle".into(), SHOWN.into()));
    fixture.observe("UserPromptSubmit", OTHER, None);
    fixture.observe("PreToolUse", OTHER, None);
    assert_eq!(fixture.shown(), ("idle".into(), SHOWN.into()));
    fixture.observe("SessionEnd", OTHER, None);
    assert_eq!(fixture.shown(), ("idle".into(), SHOWN.into()));

    // The Session's own conversation is still observed afterwards.
    fixture.observe("UserPromptSubmit", SHOWN, None);
    assert_eq!(fixture.shown(), ("working".into(), SHOWN.into()));
}

#[test]
fn only_the_conversation_on_show_ends_the_session() {
    let mut fixture = Fixture::new();
    fixture.observe("SessionEnd", OTHER, None);
    assert_eq!(fixture.shown(), ("idle".into(), SHOWN.into()));
    fixture.observe("SessionEnd", SHOWN, None);
    assert_eq!(fixture.shown(), ("exited".into(), SHOWN.into()));
}

#[test]
fn clear_resume_and_fork_still_move_the_session_to_the_new_conversation() {
    for source in ["clear", "resume", "fork"] {
        let mut fixture = Fixture::new();
        fixture.observe("SessionEnd", SHOWN, None);
        fixture.observe("SessionStart", OTHER, Some(source));
        assert_eq!(fixture.shown(), ("idle".into(), OTHER.into()), "{source}");
        // The previous conversation can report its end late.
        fixture.observe("SessionEnd", SHOWN, None);
        assert_eq!(fixture.shown(), ("idle".into(), OTHER.into()), "{source}");
    }
}

#[test]
fn a_conversation_sent_to_the_background_keeps_driving_the_session() {
    // Claude continues it under a new identity and announces no start.
    let mut fixture = Fixture::new();
    fixture.observe("PreToolUse", OTHER, None);
    assert_eq!(fixture.shown(), ("working".into(), OTHER.into()));
}

#[test]
fn a_foreign_conversation_the_user_resumes_becomes_the_sessions_own() {
    let mut fixture = Fixture::new();
    fixture.observe("SessionStart", OTHER, Some("startup"));
    fixture.observe("SessionStart", OTHER, Some("resume"));
    fixture.observe("UserPromptSubmit", OTHER, None);
    assert_eq!(fixture.shown(), ("working".into(), OTHER.into()));
}

#[test]
fn remembered_foreign_conversations_stay_bounded() {
    let mut known = ForeignConversations::default();
    for index in 0..=MAX_FOREIGN_CONVERSATIONS_PER_SESSION {
        known.remember(SESSION_ID, &index.to_string());
    }
    assert_eq!(
        known.0[SESSION_ID].len(),
        MAX_FOREIGN_CONVERSATIONS_PER_SESSION
    );
    assert!(!known.contains(SESSION_ID, "0"));
}
