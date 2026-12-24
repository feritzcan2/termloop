use super::*;

impl Talk {
    fn known(&self) -> Option<termloop_domain::WorkflowAssistantContinuation> {
        self.run
            .runtime
            .store
            .workflow_assistant_conversation(&self.run.project)
            .unwrap()
            .continuation
            .clone()
    }

    /// The answered run's process ends.
    fn ends(&mut self, session: &str, code: u32) {
        let runtime = self.runtime();
        let epoch = runtime.runtime_epoch;
        runtime.note_workflow_assistant_exit(session, epoch, code);
        runtime
            .store
            .mark_session_exited(&runtime.write_authority, session)
            .unwrap();
    }

    /// One message, answered, whose process is gone.
    fn answered(text: &str) -> (Self, PlannedEvaluator) {
        let mut talk = Self::new();
        talk.send(text);
        let first = talk.start();
        talk.read();
        talk.answer(json!({"reply": "Done."}));
        talk.ends(&first.session_id, 0);
        (talk, first)
    }

    fn next(&mut self, text: &str) -> PlannedEvaluator {
        assert_eq!(self.send(text)["accepted"], true);
        self.start()
    }
}

/// The value after `flag`.
fn after(planned: &PlannedEvaluator, flag: &str) -> Option<String> {
    let args = planned.launch.args();
    let at = args.iter().position(|argument| argument == flag)?;
    args.get(at + 1).cloned()
}

fn prompt(planned: &PlannedEvaluator) -> String {
    planned.launch.delivered_prompt().unwrap().to_owned()
}

/// The limits a launch gives its agent.
fn limits(planned: &PlannedEvaluator) -> Vec<Option<String>> {
    let mut limits = [
        "--permission-mode",
        "--permission-prompts",
        "--tools",
        "--allowedTools",
        "--disallowedTools",
    ]
    .map(|flag| after(planned, flag))
    .to_vec();
    assert!(limits.iter().all(Option::is_some));
    for flag in ["--strict-mcp-config", "--restricted"] {
        assert!(
            planned
                .launch
                .args()
                .iter()
                .any(|argument| argument == flag)
        );
    }
    limits.push(Some(planned.permission.clone()));
    limits
}

#[test]
fn the_next_message_goes_on_with_the_same_conversation_until_clear() {
    let (mut talk, first) = Talk::answered("Ask about tests");
    let began = after(&first, "--session-id").unwrap();
    let second = talk.next("And about docs");
    assert_eq!(after(&second, "--resume"), Some(began.clone()));
    assert_eq!(after(&second, "--session-id"), None);
    assert_ne!(second.session_id, first.session_id);
    assert_eq!(limits(&second), limits(&first));
    assert!(prompt(&second).len() < prompt(&first).len() / 4);
    // Nothing a client or the agent reads names it.
    let told = format!("{}{}", talk.view(), talk.read());
    assert!(!told.contains(&began) && !told.contains("continuation"));

    talk.answer(json!({"reply": "Done."}));
    talk.ends(&second.session_id, 0);
    let params = json!({"projectId": talk.run.project});
    talk.runtime().clear_workflow_assistant(params).unwrap();
    assert_eq!(talk.known(), None);
    let third = talk.next("Something else");
    assert_eq!(after(&third, "--resume"), None);
    assert_ne!(after(&third, "--session-id"), Some(began));
    assert_eq!(prompt(&third), prompt(&first));
}

#[test]
fn other_instructions_or_another_account_start_a_new_conversation() {
    let changes: [fn(&mut termloop_domain::WorkflowAssistantContinuation); 2] = [
        |known| known.instructions_version += 1,
        |known| known.account_id = Some("another".into()),
    ];
    for change in changes {
        let (mut talk, first) = Talk::answered("Ask about tests");
        let mut conversation = talk
            .run
            .runtime
            .assistant_conversation(&talk.run.project)
            .unwrap();
        change(conversation.continuation.as_mut().unwrap());
        talk.runtime().keep_conversation(conversation).unwrap();
        let second = talk.next("And about docs");
        assert_eq!(after(&second, "--resume"), None);
        assert_eq!(prompt(&second), prompt(&first));
        // The new one is what the next message goes on with.
        assert_eq!(
            Some(talk.known().unwrap().resume_ref.native_session_id),
            after(&second, "--session-id")
        );
    }
}

#[test]
fn a_conversation_that_cannot_go_on_is_answered_by_one_fresh_agent() {
    // Its process ended, or it never started.
    for starts in [true, false] {
        let (mut talk, first) = Talk::answered("Ask about tests");
        let second = talk.next("And about docs");
        let turn = talk.view()["turn"]["id"].as_str().unwrap().to_owned();
        if starts {
            talk.ends(&second.session_id, 1);
            assert!(talk.runtime().end_finished_workflow_assistant(now()));
        } else {
            talk.runtime().fail_workflow_assistant_launch(&turn);
        }
        // The admin sees it wait, not fail, and the gone agent can say nothing.
        assert_eq!(talk.view()["turn"]["state"], "waiting");
        assert!(talk.runtime().read_workflow_assistant(TOKEN).is_err());

        let third = talk.start();
        assert_eq!(talk.view()["turn"]["id"], json!(turn));
        assert_eq!(after(&third, "--resume"), None);
        assert_eq!(prompt(&third), prompt(&first));
        // Once: the fresh one's end is the message's.
        talk.ends(&third.session_id, 1);
        assert!(talk.runtime().end_finished_workflow_assistant(now()));
        assert_eq!(talk.view()["turn"]["failure"], "agentStopped");
        assert!(
            talk.runtime()
                .plan_due_workflow_assistant(now())
                .0
                .is_empty()
        );
    }
}

#[test]
fn an_answered_message_is_never_answered_again() {
    let (mut talk, _) = Talk::answered("Ask about tests");
    let second = talk.next("And about docs");
    talk.read();
    talk.answer(json!({"reply": "Docs too."}));
    talk.ends(&second.session_id, 1);
    assert!(!talk.runtime().end_finished_workflow_assistant(now()));
    assert!(
        talk.runtime()
            .plan_due_workflow_assistant(now())
            .0
            .is_empty()
    );
    assert_eq!(talk.view()["turn"]["state"], "answered");
    assert_eq!(talk.view()["messages"].as_array().unwrap().len(), 4);
}

#[test]
fn a_message_waits_for_the_last_process_and_goes_on_after_a_cancel() {
    let mut talk = Talk::new();
    talk.send("Ask about tests");
    let first = talk.start();
    let began = after(&first, "--session-id").unwrap();
    // The Session as its launch records it.
    let known = talk.known().unwrap().resume_ref;
    let runtime = talk.runtime();
    runtime
        .store
        .establish_session_resume_ref(&runtime.write_authority, &first.session_id, known)
        .unwrap();
    let params = json!({"projectId": talk.run.project, "turnId": talk.view()["turn"]["id"]});
    talk.runtime().cancel_workflow_assistant(params).unwrap();

    talk.send("And about docs");
    assert!(talk.runtime().waits_for_an_ending_assistant_run());
    assert!(
        talk.runtime()
            .plan_due_workflow_assistant(now())
            .0
            .is_empty()
    );
    assert!(
        talk.runtime()
            .next_workflow_assistant_due_epoch_ms()
            .is_some()
    );
    talk.ends(&first.session_id, 143);
    assert!(!talk.runtime().waits_for_an_ending_assistant_run());
    assert_eq!(after(&talk.start(), "--resume"), Some(began));
}
