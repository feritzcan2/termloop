use std::sync::Arc;

use serde_json::{Value, json};
use termloop_domain::{
    REQUEST_CONVERSATION_KEPT_MS, REQUESTS_OPEN_MAX, RequestFailure, ResumeProvider, ResumeRef,
};

use super::turn::Phase;
use super::*;
use crate::runtime::playbook_evaluation::run_commands::tests::Run;
use crate::runtime::playbook_evaluation::workspace::EvaluationWorkspaceFailure;
use crate::runtime::playbook_evaluation::workspace::tests::{FakeWorkspaces, install_fake_for};
use crate::session_launch::{AgentMcpRole, PlannedEvaluator, planned_evaluator};

mod runs;

struct Chat {
    run: Run,
    workspaces: Option<Arc<FakeWorkspaces>>,
    now: u64,
    sent: usize,
}

/// One started turn. Its agent holds `token`.
struct Turn {
    id: String,
    session_id: String,
    token: String,
    planned: PlannedEvaluator,
}

fn person(name: &str) -> RequestPerson {
    RequestPerson {
        kind: RequestPersonKind::Slack,
        id: format!("U-{name}"),
        name: name.into(),
    }
}

fn admin() -> RequestPerson {
    RequestPerson {
        kind: RequestPersonKind::Admin,
        ..person("Ada")
    }
}

fn definition() -> Value {
    json!({
        "title": "Payments export",
        "goal": "Dana can export the payments of a month.",
        "acceptanceCriteria": ["The file has every payment of the chosen month."],
        "outOfScope": ["Refunds"],
    })
}

impl Chat {
    fn new() -> Self {
        let mut chat = Self::without_workspaces();
        let project = chat.run.project.clone();
        chat.workspaces = Some(install_fake_for(chat.runtime(), &project));
        chat
    }

    fn without_workspaces() -> Self {
        Self {
            run: Run::new("read"),
            workspaces: None,
            now: 1_000_000,
            sent: 0,
        }
    }

    fn runtime(&mut self) -> &mut CoreRuntime {
        &mut self.run.runtime
    }

    fn message(&mut self, thread: &str, text: &str, starts: bool) -> IncomingRequestMessage {
        self.sent += 1;
        IncomingRequestMessage {
            project_id: self.run.project.clone(),
            channel_id: "C1".into(),
            channel_name: "ideas".into(),
            thread_key: thread.into(),
            message_key: format!("key-{}", self.sent),
            permalink: Some("https://acme.example/archives/C1/p1".into()),
            person: person("Dana"),
            text: text.into(),
            starts,
            earlier: vec![],
        }
    }

    fn receive(&mut self, message: IncomingRequestMessage) -> RequestIntake {
        self.now += 1;
        let now = self.now;
        self.runtime()
            .receive_request_message(message, now)
            .unwrap()
    }

    fn say(&mut self, thread: &str, text: &str) -> RequestIntake {
        let message = self.message(thread, text, false);
        self.receive(message)
    }

    /// A mention that opens a request. Returns its id.
    fn open(&mut self, thread: &str, text: &str) -> String {
        let message = self.message(thread, text, true);
        match self.receive(message) {
            RequestIntake::Recorded { request_id } => request_id,
            other => panic!("{other:?}"),
        }
    }

    fn view(&self, id: &str) -> Value {
        self.run
            .runtime
            .get_request(json!({ "requestId": id }))
            .unwrap()["request"]
            .clone()
    }

    fn state(&self, id: &str) -> Value {
        self.view(id)["state"].clone()
    }

    fn definition_id(&self, id: &str) -> String {
        self.view(id)["definition"]["id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn record(&self, id: &str) -> &RequestRecord {
        self.run.runtime.store.request(id).unwrap()
    }

    /// The server starts the only turn that is due.
    fn start(&mut self) -> Turn {
        let now = self.now;
        let (mut due, changed) = self.runtime().plan_due_requests(now);
        assert!(changed);
        assert_eq!(due.len(), 1);
        let preparation = due.remove(0);
        let id = preparation.turn_id().to_owned();
        let prepared = preparation.prepare();
        let plan = self
            .runtime()
            .settle_request_preparation(&id, prepared, now)
            .expect("the agent is planned");
        let planned = planned_evaluator(&plan);
        let token = format!("token-of-{id}");
        self.run.register_as(
            &planned.session_id,
            AgentMcpRole::ProductOwner {
                turn_id: id.clone(),
            },
            &token,
        );
        Turn {
            id,
            session_id: planned.session_id.clone(),
            token,
            planned,
        }
    }

    fn answer(&mut self, turn: &Turn, tool: &str, answer: Value) -> Value {
        self.now += 1;
        let now = self.now;
        self.runtime()
            .answer_request(&turn.token, tool, answer, now)
            .unwrap()
    }

    fn reply(&mut self, turn: &Turn) {
        let answer = self.answer(
            turn,
            "request_reply",
            json!({ "text": "One thing.", "questions": ["Which month?"] }),
        );
        assert_eq!(answer["status"], "delivered", "{answer}");
    }

    fn define(&mut self, turn: &Turn) {
        let answer = self.answer(turn, "request_define", definition());
        assert_eq!(answer["status"], "delivered", "{answer}");
    }

    /// The agent's process ends, and its Session is swept.
    fn leave(&mut self, turn: &Turn, exit_code: u32) -> bool {
        self.runtime()
            .note_request_exit(&turn.session_id, 1, exit_code);
        let runtime = self.runtime();
        runtime
            .store
            .mark_session_exited(&runtime.write_authority, &turn.session_id)
            .unwrap();
        let now = self.now;
        let ended = self.runtime().end_finished_requests(now);
        self.sweep(turn);
        ended
    }

    fn sweep(&mut self, turn: &Turn) {
        assert_eq!(
            self.runtime()
                .obsolete_playbook_evaluator_sessions()
                .unwrap(),
            [turn.session_id.as_str()]
        );
        self.runtime()
            .retire_playbook_evaluator_descriptor(&turn.session_id)
            .unwrap();
        let now = self.now;
        self.runtime().end_finished_requests(now);
        assert!(self.runtime().requests.runs.is_empty());
    }

    fn decide(&mut self, id: &str, definition: &str, decision: RequestDecision) -> RequestChange {
        self.now += 1;
        let now = self.now;
        self.runtime()
            .decide_request(id, definition, decision, admin(), now)
            .unwrap()
    }

    fn change(&mut self, method: &str, id: &str) -> Value {
        self.now += 1;
        let now = self.now;
        self.runtime()
            .change_request(method, json!({ "requestId": id }), admin(), now)
            .unwrap()
            .0
    }

    /// Everything the thread is told now, in order, as delivered.
    fn deliver_all(&mut self) -> Vec<RequestPostContent> {
        let mut told = Vec::new();
        loop {
            let now = self.now;
            let Some(post) = self.runtime().due_request_posts(now).into_iter().next() else {
                return told;
            };
            let key = format!("posted-{}", post.post_id);
            self.runtime()
                .request_post_delivered(&post.post_id, &key)
                .unwrap();
            told.push(post.content);
        }
    }

    fn restart(&mut self) {
        let path = self.run.root.join("state.json");
        self.run.runtime = CoreRuntime::new(
            termloop_store::Store::open(path).unwrap(),
            termloop_store::issue_core_write_authority_for_composition(),
            Default::default(),
            2,
        )
        .unwrap();
    }
}

fn prompt(turn: &Turn) -> &str {
    turn.planned.launch.delivered_prompt().unwrap()
}

fn conversation_argument(turn: &Turn) -> (String, String) {
    let args = turn.planned.launch.args();
    let at = args
        .iter()
        .position(|value| value == "--resume" || value == "--session-id")
        .unwrap();
    (args[at].clone(), args[at + 1].clone())
}

#[test]
fn an_agent_at_a_turn_is_at_work_and_not_left_behind() {
    let mut chat = Chat::new();
    chat.open("1", "Export payments");
    let turn = chat.start();
    let activity = chat.runtime().server_activity();
    let agent = activity
        .agents
        .iter()
        .find(|agent| agent.key.starts_with(&turn.session_id))
        .unwrap();
    assert!(agent.at_work);
    let label = agent.label.clone();
    assert_eq!(label.kind, Some(termloop_domain::AgentRunKind::Request));
    assert_eq!(label.id.as_deref(), Some(turn.id.as_str()));
    assert_eq!(label.title.as_deref(), Some("Export payments"));
    // It is still the same run while its agent finishes.
    chat.reply(&turn);
    let activity = chat.runtime().server_activity();
    assert!(activity.agents.iter().any(|agent| agent.label == label));
}

#[test]
fn an_idea_becomes_an_approved_definition_over_questions_in_its_thread() {
    let mut chat = Chat::new();
    let id = chat.open("t1", "Export payments\nplease");
    assert_eq!(chat.state(&id), "waitingForAgent");
    let first = chat.start();
    assert_eq!(chat.state(&id), "working");
    assert!(first.planned.headless);
    assert_eq!(first.planned.permission, "plan");
    assert!(!first.planned.launch.args().join(" ").contains(&first.token));
    assert!(prompt(&first).contains("Export payments"));
    chat.reply(&first);
    assert_eq!(chat.state(&id), "waitingForPerson");
    chat.leave(&first, 0);

    chat.say("t1", "The last one");
    let second = chat.start();
    chat.define(&second);
    let view = chat.view(&id);
    assert_eq!(view["state"], "waitingForApproval");
    assert_eq!(view["title"], "Payments export");
    assert_eq!(
        view["messages"][3]["definitionId"],
        view["definition"]["id"]
    );
    assert_eq!(
        view["source"],
        json!({
            "kind": "slack",
            "channelId": "C1",
            "channelName": "ideas",
            "permalink": "https://acme.example/archives/C1/p1",
        })
    );
    // What only the channel and the provider know stays here.
    let text = view.to_string();
    for private in [
        "key-1",
        "conversation",
        "nativeSessionId",
        "evaluation-pool",
    ] {
        assert!(!text.contains(private), "{private}");
    }

    let definition_id = view["definition"]["id"].as_str().unwrap().to_owned();
    assert_eq!(
        chat.decide(&id, &definition_id, RequestDecision::Approve),
        RequestChange::Made
    );
    assert_eq!(chat.state(&id), "approved");
    assert_eq!(chat.view(&id)["definition"]["decidedBy"]["name"], "Ada");
    let told = chat.deliver_all();
    assert!(
        matches!(&told[0], RequestPostContent::Reply { questions, .. } if questions == &["Which month?"])
    );
    assert!(matches!(&told[1], RequestPostContent::Definition { .. }));
    assert!(matches!(&told[2], RequestPostContent::Approved { by, .. } if by.name == "Ada"));
    assert_eq!(told.len(), 3);
    assert_eq!(chat.view(&id)["messages"][1]["delivery"], "delivered");

    // Closed for good.
    assert_eq!(chat.say("t1", "Wait"), RequestIntake::Closed);
    assert_eq!(chat.change("request.cancel", &id)["refusal"], "notOpen");
    assert_eq!(chat.change("request.retry", &id)["refusal"], "notOpen");
    assert_eq!(
        chat.decide(&id, &definition_id, RequestDecision::Approve),
        RequestChange::Refused(RequestRefusal::NotOpen)
    );
    // Approving starts nothing.
    let now = chat.now;
    assert!(chat.runtime().plan_due_requests(now).0.is_empty());
}

#[test]
fn a_message_counts_once_and_only_where_it_belongs() {
    let mut chat = Chat::new();
    assert_eq!(chat.say("t1", "Hello"), RequestIntake::NoSuchRequest);
    let mention = chat.message("t1", "Export payments", true);
    assert!(matches!(
        chat.receive(mention.clone()),
        RequestIntake::Recorded { .. }
    ));
    assert_eq!(chat.receive(mention), RequestIntake::Duplicate);
    // A second mention in the thread is a reply to the same request.
    let id = chat.open("t1", "Also refunds");
    assert_eq!(chat.view(&id)["messages"].as_array().unwrap().len(), 2);
    let mut elsewhere = chat.message("t1", "Hello", false);
    elsewhere.channel_id = "C2".into();
    assert_eq!(chat.receive(elsewhere), RequestIntake::NoSuchRequest);
    let mut nowhere = chat.message("t9", "Hello", true);
    nowhere.project_id = "gone".into();
    assert_eq!(chat.receive(nowhere), RequestIntake::NoSuchRequest);

    let open = chat.runtime().open_request_threads();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].newest_message_key, "key-3");
    // What came in is there after a restart.
    chat.restart();
    assert_eq!(chat.runtime().open_request_threads(), open);
}

#[test]
fn a_mention_in_the_middle_of_a_thread_brings_what_was_said_before() {
    let mut chat = Chat::new();
    let mut mention = chat.message("t1", "", true);
    mention.earlier = (0..60)
        .map(|index| EarlierRequestMessage {
            message_key: format!("old-{index}"),
            person: person("Kim"),
            text: format!("Thought {index}"),
            sent_at_epoch_ms: 500 + index,
        })
        .collect();
    let RequestIntake::Recorded { request_id: id } = chat.receive(mention) else {
        panic!("it opens a request");
    };
    let view = chat.view(&id);
    assert_eq!(view["title"], "Thought 10");
    assert_eq!(view["messages"].as_array().unwrap().len(), 51);
    assert_eq!(view["messages"][0]["sentAtEpochMs"], 510);
    assert_eq!(view["messages"][0]["author"]["person"]["name"], "Kim");
    assert!(view["messages"][0].get("beforeTheRequest").is_none());
    let mut again = chat.message("t1", "Thought 20", false);
    again.message_key = "old-20".into();
    assert_eq!(chat.receive(again), RequestIntake::Duplicate);

    let turn = chat.start();
    assert_eq!(
        prompt(&turn)
            .matches("\"saidBeforeYouWereAsked\":true")
            .count(),
        50
    );
    chat.reply(&turn);
    chat.leave(&turn, 0);
    // Later replies need no mention, and `earlier` counts only at the start.
    let mut later = chat.message("t1", "This month", false);
    later.earlier = vec![EarlierRequestMessage {
        message_key: "late".into(),
        person: person("Kim"),
        text: "Not again".into(),
        sent_at_epoch_ms: 1,
    }];
    assert!(matches!(
        chat.receive(later),
        RequestIntake::Recorded { .. }
    ));
    let turn = chat.start();
    assert!(prompt(&turn).contains("This month"));
    assert!(!prompt(&turn).contains("Not again") && !prompt(&turn).contains("Thought"));
}

#[test]
fn a_bare_mention_opens_a_request_whose_agent_asks_what_is_wanted() {
    let mut chat = Chat::new();
    let id = chat.open("t1", "  ");
    assert_eq!(chat.view(&id)["title"], "New request");
    let turn = chat.start();
    assert!(prompt(&turn).contains("\"text\":\"\""));
    chat.reply(&turn);
}

#[test]
fn the_next_turn_continues_the_conversation_with_only_what_is_new() {
    let mut chat = Chat::new();
    let id = chat.open("t1", "Export payments");
    let first = chat.start();
    let (flag, conversation) = conversation_argument(&first);
    assert_eq!(flag, "--session-id");
    chat.reply(&first);
    // Until its agent has left, nobody continues the conversation.
    chat.say("t1", "This month");
    chat.say("t1", "Card payments only");
    let now = chat.now;
    assert!(chat.runtime().plan_due_requests(now).0.is_empty());
    chat.leave(&first, 0);

    let second = chat.start();
    assert_eq!(
        conversation_argument(&second),
        ("--resume".into(), conversation)
    );
    assert!(prompt(&second).contains("This month"));
    assert!(prompt(&second).contains("Card payments only"));
    assert!(!prompt(&second).contains("Export payments"));
    assert!(prompt(&second).contains("\"changed\":false"));
    chat.reply(&second);
    let view = chat.view(&id);
    let answers = view["messages"].as_array().unwrap();
    assert!(answers.iter().all(|row| row.get("startedOver").is_none()));
    assert_eq!(chat.record(&id).conversation.as_ref().unwrap().turns, 2);
}

#[test]
fn a_conversation_that_cannot_go_on_is_started_over_once_and_says_so() {
    for exits in [true, false] {
        let mut chat = Chat::new();
        let id = chat.open("t1", "Export payments");
        let first = chat.start();
        chat.reply(&first);
        chat.leave(&first, 0);
        chat.say("t1", "This month");
        let resumed = chat.start();
        assert_eq!(conversation_argument(&resumed).0, "--resume");
        if exits {
            chat.leave(&resumed, 1);
        } else {
            // It never shows a sign of work.
            chat.now += 121_000;
            let now = chat.now;
            chat.runtime().end_finished_requests(now);
            chat.sweep(&resumed);
        }
        assert_eq!(chat.state(&id), "waitingForAgent");

        let fresh = chat.start();
        assert_eq!(conversation_argument(&fresh).0, "--session-id");
        for told in [
            "Export payments",
            "One thing.",
            "Which month?",
            "This month",
        ] {
            assert!(prompt(&fresh).contains(told), "{told}");
        }
        if exits {
            chat.define(&fresh);
            assert_eq!(chat.view(&id)["messages"][3]["startedOver"], true);
        } else {
            // The second failure is one.
            chat.leave(&fresh, 1);
            let view = chat.view(&id);
            assert_eq!(view["state"], "failed");
            assert_eq!(view["failure"], "agentStopped");
        }
    }
}

#[test]
fn another_account_directory_or_a_long_conversation_starts_over() {
    let changes: [fn(&mut termloop_domain::RequestConversation); 3] = [
        |known| known.account_id = Some("another".into()),
        |known| known.directory = "/elsewhere".into(),
        |known| known.turns = REQUEST_CONVERSATION_TURNS,
    ];
    for change in changes {
        let mut chat = Chat::new();
        let id = chat.open("t1", "Export payments");
        let first = chat.start();
        chat.reply(&first);
        chat.leave(&first, 0);
        let mut request = chat.record(&id).clone();
        change(request.conversation.as_mut().unwrap());
        chat.runtime().keep_request(request).unwrap();
        chat.say("t1", "This month");
        let next = chat.start();
        assert_eq!(conversation_argument(&next).0, "--session-id");
        assert!(prompt(&next).contains("Export payments"));
        chat.reply(&next);
        assert_eq!(chat.view(&id)["messages"][3]["startedOver"], true);
        assert_eq!(chat.record(&id).conversation.as_ref().unwrap().turns, 1);
    }
}
const REQUEST_CONVERSATION_TURNS: u32 = termloop_domain::REQUEST_CONVERSATION_TURNS_MAX;

#[test]
fn a_conversation_goes_where_the_session_says_it_is() {
    let mut chat = Chat::new();
    let id = chat.open("t1", "Export payments");
    let turn = chat.start();
    let reported = ResumeRef::for_provider(
        ResumeProvider::Claude,
        "9f4d0c1e-52a1-4a3f-8d0c-7f3f6a1b2c3d".into(),
    )
    .unwrap();
    let runtime = chat.runtime();
    runtime
        .store
        .establish_session_resume_ref(&runtime.write_authority, &turn.session_id, reported.clone())
        .unwrap();
    chat.reply(&turn);
    assert_eq!(
        chat.record(&id).conversation.as_ref().unwrap().reference,
        reported
    );
}

#[test]
fn a_restart_lets_an_unfinished_turn_wait_and_keeps_its_conversation() {
    let mut chat = Chat::new();
    let id = chat.open("t1", "Export payments");
    let first = chat.start();
    chat.reply(&first);
    chat.leave(&first, 0);
    let known = chat.record(&id).conversation.clone();
    chat.say("t1", "This month");
    chat.start();
    assert_eq!(chat.state(&id), "working");
    chat.restart();
    assert_eq!(chat.state(&id), "waitingForAgent");
    assert_eq!(chat.record(&id).conversation, known);
    assert_eq!(chat.record(&id).unanswered().count(), 1);
    // What the thread was not told yet still goes out.
    assert_eq!(chat.deliver_all().len(), 1);
}

/// A request whose definition the thread was shown. Returns both ids.
fn defined(chat: &mut Chat) -> (String, String) {
    let id = chat.open("t1", "Export payments");
    let turn = chat.start();
    chat.define(&turn);
    chat.leave(&turn, 0);
    assert_eq!(chat.deliver_all().len(), 1);
    let shown = chat.definition_id(&id);
    (id, shown)
}

#[test]
fn thanks_for_a_definition_leaves_it_standing_and_the_thread_is_told() {
    let mut chat = Chat::new();
    let (id, shown) = defined(&mut chat);
    chat.say("t1", "Thanks, looks good!");
    // Until the agent answered, nobody approves.
    let approve = |chat: &mut Chat| chat.decide(&id, &shown, RequestDecision::Approve);
    assert_eq!(
        approve(&mut chat),
        RequestChange::Refused(RequestRefusal::Busy)
    );
    let turn = chat.start();
    assert_eq!(
        approve(&mut chat),
        RequestChange::Refused(RequestRefusal::Busy)
    );
    assert_eq!(chat.view(&id)["definition"]["state"], "open");
    assert!(prompt(&turn).contains("{\"openDefinition\":true}"));

    let text = "Glad to hear it. Please press Approve.";
    chat.answer(&turn, "request_reply", json!({ "text": text }));
    assert_eq!(chat.state(&id), "waitingForApproval");
    assert_eq!(chat.definition_id(&id), shown);
    assert!(matches!(
        &chat.deliver_all()[..],
        [RequestPostContent::Reply { definition_stands: true, text: told, .. }] if told == text
    ));
    assert_eq!(approve(&mut chat), RequestChange::Made);
    assert_eq!(chat.state(&id), "approved");
}

#[test]
fn a_question_or_another_definition_replaces_the_one_before() {
    for asks in [true, false] {
        let mut chat = Chat::new();
        let (id, shown) = defined(&mut chat);
        chat.say("t1", "Only card payments");
        let turn = chat.start();
        if asks {
            chat.reply(&turn);
            assert_eq!(chat.state(&id), "waitingForPerson");
            assert_eq!(chat.view(&id)["definition"]["state"], "replaced");
        } else {
            chat.define(&turn);
            assert_eq!(chat.state(&id), "waitingForApproval");
            assert_ne!(chat.definition_id(&id), shown);
        }
        assert!(!matches!(
            &chat.deliver_all()[..],
            [RequestPostContent::Reply {
                definition_stands: true,
                ..
            }]
        ));
        assert_eq!(
            chat.decide(&id, &shown, RequestDecision::Approve),
            RequestChange::Refused(RequestRefusal::DefinitionReplaced)
        );
    }
}

#[test]
fn a_failed_or_restarted_turn_neither_loses_nor_approves_the_definition() {
    let mut chat = Chat::new();
    let (id, shown) = defined(&mut chat);
    chat.say("t1", "Thanks!");
    let turn = chat.start();
    chat.restart();
    assert_eq!(chat.state(&id), "waitingForAgent");
    assert_eq!(chat.definition_id(&id), shown);
    assert_eq!(
        chat.decide(&id, &shown, RequestDecision::Approve),
        RequestChange::Refused(RequestRefusal::Busy)
    );
    drop(turn);

    let mut chat = Chat::new();
    let (id, shown) = defined(&mut chat);
    chat.say("t1", "Thanks!");
    // The continued agent and the one that starts over both end silently.
    for _ in 0..2 {
        let turn = chat.start();
        chat.leave(&turn, 1);
    }
    let view = chat.view(&id);
    assert_eq!(view["state"], "failed");
    assert_eq!(view["definition"]["state"], "open");
    let change = RequestDecision::Change {
        text: "Smaller".into(),
    };
    for decision in [RequestDecision::Approve, change] {
        assert_eq!(
            chat.decide(&id, &shown, decision),
            RequestChange::Refused(RequestRefusal::NotOpen)
        );
    }
    chat.change("request.retry", &id);
    let turn = chat.start();
    chat.answer(&turn, "request_reply", json!({ "text": "It stands." }));
    assert_eq!(
        chat.decide(&id, &shown, RequestDecision::Approve),
        RequestChange::Made
    );
}

#[test]
fn asking_for_a_change_replaces_the_definition_at_once_even_during_a_turn() {
    let mut chat = Chat::new();
    let (id, shown) = defined(&mut chat);
    chat.say("t1", "Thanks!");
    let turn = chat.start();
    let change = RequestDecision::Change {
        text: "As a spreadsheet".into(),
    };
    assert_eq!(chat.decide(&id, &shown, change), RequestChange::Made);
    assert_eq!(chat.view(&id)["definition"]["state"], "replaced");
    // The agent did not know yet and cannot bring it back.
    chat.answer(&turn, "request_reply", json!({ "text": "It stands." }));
    assert_eq!(chat.state(&id), "waitingForAgent");
    assert_eq!(chat.view(&id)["definition"]["state"], "replaced");
    assert!(chat.deliver_all().iter().all(|post| matches!(
        post,
        RequestPostContent::Reply {
            definition_stands: false,
            ..
        }
    )));
    chat.leave(&turn, 0);
    let next = chat.start();
    assert!(prompt(&next).contains("As a spreadsheet"));
    assert!(prompt(&next).contains("{\"openDefinition\":false}"));
}

#[test]
fn what_is_said_during_a_turn_is_answered_next_before_its_definition_can_be_approved() {
    let mut chat = Chat::new();
    let id = chat.open("t1", "Export payments");
    let turn = chat.start();
    chat.say("t1", "Only of this year");
    chat.say("t1", "And refunds");
    assert_eq!(chat.state(&id), "working");
    chat.define(&turn);
    assert_eq!(chat.state(&id), "waitingForAgent");
    let made = chat.definition_id(&id);
    assert_eq!(
        chat.decide(&id, &made, RequestDecision::Approve),
        RequestChange::Refused(RequestRefusal::Busy)
    );
    // The thread sees it, as the next answer may only say that it stands.
    assert!(matches!(
        &chat.deliver_all()[..],
        [RequestPostContent::Definition { .. }]
    ));
    chat.leave(&turn, 0);
    let next = chat.start();
    assert!(prompt(&next).contains("Only of this year") && prompt(&next).contains("And refunds"));
}

#[test]
fn only_the_definition_that_was_shown_can_be_approved_or_changed() {
    let mut chat = Chat::new();
    let id = chat.open("t1", "Export payments");
    assert_eq!(
        chat.decide(&id, "any", RequestDecision::Approve),
        RequestChange::Refused(RequestRefusal::NotOpen)
    );
    let turn = chat.start();
    chat.define(&turn);
    chat.leave(&turn, 0);
    chat.deliver_all();
    let shown = chat.definition_id(&id);
    assert_eq!(
        chat.decide(&id, "another", RequestDecision::Approve),
        RequestChange::Refused(RequestRefusal::DefinitionReplaced)
    );
    let empty = RequestDecision::Change { text: " ".into() };
    assert!(
        chat.run
            .runtime
            .decide_request(&id, &shown, empty, admin(), 1)
            .is_err()
    );
    let change = RequestDecision::Change {
        text: "As a spreadsheet".into(),
    };
    assert_eq!(chat.decide(&id, &shown, change), RequestChange::Made);
    assert_eq!(chat.state(&id), "waitingForAgent");
    // The thread sees what the admin wrote at the dashboard.
    let told = chat.deliver_all();
    assert!(matches!(
        &told[..],
        [RequestPostContent::Reply { author: RequestAuthor::Person { person }, text, .. }]
            if person.name == "Ada" && text == "As a spreadsheet"
    ));
    let turn = chat.start();
    assert!(prompt(&turn).contains("As a spreadsheet"));
    chat.define(&turn);
    assert_eq!(
        chat.decide(&id, &shown, RequestDecision::Approve),
        RequestChange::Refused(RequestRefusal::DefinitionReplaced)
    );
}

#[test]
fn an_answer_that_breaks_a_rule_is_corrected_at_most_twice() {
    let mut chat = Chat::new();
    let id = chat.open("t1", "Export payments");
    let turn = chat.start();
    let four = json!({ "text": "Hm", "questions": ["a?", "b?", "c?", "d?"] });
    let first = chat.answer(&turn, "request_reply", four);
    assert_eq!(first["status"], "refused");
    assert_eq!(first["correctionsLeft"], 2);
    assert_eq!(first["reason"], "questions: name 0 to 3");
    let mut secret = definition();
    secret["notes"] = json!("Ask dana@acme.example");
    let second = chat.answer(&turn, "request_define", secret);
    assert_eq!(second["correctionsLeft"], 1);
    assert!(second["reason"].as_str().unwrap().starts_with("notes:"));
    let mut empty = definition();
    empty["acceptanceCriteria"] = json!([]);
    let last = chat.answer(&turn, "request_define", empty);
    assert_eq!(last["correctionsLeft"], 0);
    let view = chat.view(&id);
    assert_eq!(view["failure"], "noAnswer");
    assert_eq!(view["detail"], last["reason"]);
    let now = chat.now;
    let again = json!({ "text": "Late" });
    assert!(
        chat.runtime()
            .answer_request(&turn.token, "request_reply", again, now)
            .is_err()
    );

    // A message tries again, and so does an admin.
    chat.sweep(&turn);
    chat.say("t1", "Please try again");
    assert_eq!(chat.state(&id), "waitingForAgent");
    assert!(chat.deliver_all().is_empty());
    let turn = chat.start();
    chat.leave(&turn, 0);
    assert_eq!(chat.view(&id)["failure"], "noAnswer");
    assert_eq!(
        chat.change("request.retry", &id)["request"]["state"],
        "waitingForAgent"
    );
    assert_eq!(chat.change("request.retry", &id)["refusal"], "busy");
    let turn = chat.start();
    assert!(prompt(&turn).contains("Please try again"));
    chat.define(&turn);
}

#[test]
fn a_turn_ends_with_the_reason_its_agent_did_not_answer() {
    let start = |chat: &mut Chat| {
        let id = chat.open("t1", "Export payments");
        (id, chat.start())
    };
    let mut chat = Chat::new();
    let (id, turn) = start(&mut chat);
    chat.leave(&turn, 3);
    assert_eq!(chat.view(&id)["failure"], "agentStopped");

    let mut chat = Chat::new();
    let (id, _) = start(&mut chat);
    let due = chat.run.runtime.next_request_due_epoch_ms(0).unwrap();
    assert!(!chat.runtime().end_finished_requests(due - 1));
    assert!(chat.runtime().end_finished_requests(due));
    assert_eq!(chat.view(&id)["failure"], "signInMissing");

    let mut chat = Chat::new();
    let (id, turn) = start(&mut chat);
    chat.runtime()
        .observe_request_turn(&turn.session_id, 1, termloop_agents::AgentState::Working);
    let due = chat.run.runtime.next_request_due_epoch_ms(0).unwrap();
    assert_eq!(due, chat.now + 600_000);
    assert!(chat.runtime().end_finished_requests(due));
    assert_eq!(chat.view(&id)["failure"], "timedOut");
    assert_eq!(chat.deliver_all().len(), 1);

    let mut chat = Chat::new();
    let (id, turn) = start(&mut chat);
    let now = chat.now;
    chat.runtime().fail_request_launch(&turn.id, now);
    assert_eq!(chat.view(&id)["failure"], "agentCouldNotStart");

    let mut chat = Chat::new();
    let id = chat.open("t1", "Export payments");
    *chat.workspaces.as_ref().unwrap().failure.lock().unwrap() =
        Some(EvaluationWorkspaceFailure::RemoteUnavailable);
    let (mut due, _) = chat.run.runtime.plan_due_requests(chat.now);
    let preparation = due.remove(0);
    let turn_id = preparation.turn_id().to_owned();
    let prepared = preparation.prepare();
    let now = chat.now;
    assert!(
        chat.runtime()
            .settle_request_preparation(&turn_id, prepared, now)
            .is_none()
    );
    let view = chat.view(&id);
    assert_eq!(view["failure"], "agentCouldNotStart");
    assert!(view["detail"].as_str().unwrap().contains("remote"));
}

#[test]
fn cancelling_stops_the_agent_even_while_its_checkout_is_prepared() {
    let mut chat = Chat::new();
    let id = chat.open("t1", "Export payments");
    let turn = chat.start();
    let answer = chat.change("request.cancel", &id);
    assert_eq!(answer["request"]["state"], "cancelled");
    assert!(answer.get("refusal").is_none());
    assert!(
        !chat
            .runtime()
            .request_turn_may_start(&turn.id, &turn.session_id)
    );
    chat.sweep(&turn);
    assert!(matches!(
        &chat.deliver_all()[..],
        [RequestPostContent::Cancelled { by }] if by.name == "Ada"
    ));

    let id = chat.open("t2", "Another");
    let now = chat.now;
    let (mut due, _) = chat.runtime().plan_due_requests(now);
    chat.change("request.cancel", &id);
    // Its workspace is in use until Git is done.
    assert!(
        chat.run
            .runtime
            .requests
            .runs
            .values()
            .all(|run| run.phase == Phase::Preparing { is_over: true })
    );
    let preparation = due.remove(0);
    let turn_id = preparation.turn_id().to_owned();
    let prepared = preparation.prepare();
    assert!(
        chat.runtime()
            .settle_request_preparation(&turn_id, prepared, now)
            .is_none()
    );
    assert!(chat.runtime().requests.runs.is_empty());
    assert_eq!(chat.state(&id), "cancelled");
}

#[test]
fn two_turns_run_at_once_each_in_its_own_workspace_that_stays_its_own() {
    let mut chat = Chat::new();
    let ids = ["t1", "t2", "t3"].map(|thread| chat.open(thread, "Export payments"));
    let now = chat.now;
    let (due, _) = chat.runtime().plan_due_requests(now);
    assert_eq!(due.len(), 2);
    let waiting = |chat: &Chat, id: &str| chat.state(id) == "waitingForAgent";
    assert!(!waiting(&chat, &ids[0]) && !waiting(&chat, &ids[1]) && waiting(&chat, &ids[2]));
    // After the evaluators' two.
    assert_eq!(chat.record(&ids[0]).workspace, Some(2));
    assert_eq!(chat.record(&ids[1]).workspace, Some(3));

    // One whose workspace another one reads in waits for it.
    let mut taken = chat.record(&ids[2]).clone();
    taken.workspace = Some(2);
    chat.runtime().keep_request(taken).unwrap();
    let second = chat.record(&ids[1]).turn.clone().unwrap().id;
    chat.runtime().requests.runs.remove(&second);
    assert!(chat.runtime().plan_due_requests(now).0.is_empty());
    let first = chat.record(&ids[0]).turn.clone().unwrap().id;
    chat.runtime().requests.runs.remove(&first);
    assert_eq!(chat.runtime().plan_due_requests(now).0.len(), 1);
}

#[test]
fn a_project_that_follows_no_branch_is_read_as_the_server_has_it() {
    let mut chat = Chat::without_workspaces();
    let id = chat.open("t1", "Export payments");
    let turn = chat.start();
    assert_eq!(chat.record(&id).workspace, None);
    assert!(prompt(&turn).contains("\"newest\":false"));
    chat.reply(&turn);
}

#[test]
fn a_product_owner_that_cannot_run_here_takes_no_request() {
    let mut chat = Chat::new();
    let id = chat.open("t1", "Export payments");
    let library = chat.runtime().list_team_agents();
    chat.runtime()
        .handle(
            "teamAgent.update",
            json!({
                "id": "product-owner",
                "name": "Product Owner",
                "description": "Defines",
                "instructions": "Ask little.",
                "provider": "codex",
                "permission": "read",
                "expectedRevision": library["revision"],
            }),
        )
        .unwrap();
    let mention = chat.message("t2", "Another", true);
    assert_eq!(chat.receive(mention), RequestIntake::AgentUnavailable);
    let now = chat.now;
    let (due, changed) = chat.runtime().plan_due_requests(now);
    assert!(due.is_empty() && changed);
    assert_eq!(chat.view(&id)["failure"], "agentUnavailable");
    assert_eq!(
        chat.change("request.retry", &id)["refusal"],
        "agentUnavailable"
    );
}

#[test]
fn posts_of_a_thread_keep_their_order_and_wait_for_the_one_before() {
    let mut chat = Chat::new();
    let id = chat.open("t1", "Export payments");
    let turn = chat.start();
    chat.reply(&turn);
    chat.change("request.cancel", &id);
    let now = chat.now;
    let due = chat.runtime().due_request_posts(now);
    assert_eq!(due.len(), 1);
    assert_eq!(
        (due[0].channel_id.as_str(), due[0].thread_key.as_str()),
        ("C1", "t1")
    );
    let first = due[0].post_id.clone();
    chat.runtime()
        .request_post_failed(&first, RequestPostRetry::At(now + 10))
        .unwrap();
    assert!(chat.runtime().due_request_posts(now + 9).is_empty());
    assert_eq!(chat.runtime().due_request_posts(now + 10), due);
    chat.runtime()
        .request_post_failed(&first, RequestPostRetry::Never)
        .unwrap();
    assert_eq!(chat.view(&id)["messages"][1]["delivery"], "failed");
    let next = chat.runtime().due_request_posts(now);
    assert!(matches!(
        next[0].content,
        RequestPostContent::Cancelled { .. }
    ));
    // Reported late or twice, it changes nothing.
    let revision = chat.runtime().state_revision();
    chat.runtime().request_post_delivered(&first, "9").unwrap();
    assert_eq!(chat.runtime().state_revision(), revision);
}

#[test]
fn a_project_takes_only_so_many_open_requests() {
    let mut chat = Chat::new();
    let first = chat.open("t0", "Export payments");
    for index in 1..REQUESTS_OPEN_MAX {
        chat.open(&format!("t{index}"), "Export payments");
    }
    let mention = chat.message("more", "Another", true);
    assert_eq!(chat.receive(mention), RequestIntake::TooManyOpen);
    let turn = {
        let now = chat.now;
        let (due, _) = chat.runtime().plan_due_requests(now);
        due[0].turn_id().to_owned()
    };
    let now = chat.now;
    chat.runtime()
        .end_request_run(&turn, RequestFailure::AgentStopped, None, now);
    assert_eq!(chat.state(&first), "failed");
    chat.open("more", "Another");
    // The failed one cannot take a place that is gone.
    assert_eq!(chat.say("t0", "Again"), RequestIntake::TooManyOpen);
    assert_eq!(chat.change("request.retry", &first)["refusal"], "busy");

    let list = |chat: &Chat, params: Value| {
        chat.run.runtime.list_requests(params).map(|list| {
            list["requests"]
                .as_array()
                .unwrap()
                .iter()
                .map(|row| row["updatedAtEpochMs"].as_u64().unwrap())
                .collect::<Vec<_>>()
        })
    };
    let newest = list(&chat, json!({ "limit": 5 })).unwrap();
    assert_eq!(newest.len(), 5);
    assert!(newest.is_sorted_by(|left, right| left >= right));
    assert!(
        list(&chat, json!({ "projectId": "gone" }))
            .unwrap()
            .is_empty()
    );
    assert!(list(&chat, json!({ "limit": 0 })).is_err());
    assert!(list(&chat, json!({ "limit": 201 })).is_err());
}

#[test]
fn an_ended_request_forgets_its_conversation_after_two_weeks() {
    let mut chat = Chat::new();
    let id = chat.open("t1", "Export payments");
    let turn = chat.start();
    chat.reply(&turn);
    chat.change("request.cancel", &id);
    let end = chat.now + REQUEST_CONVERSATION_KEPT_MS;
    chat.runtime()
        .forget_old_request_conversations(end - 1)
        .unwrap();
    assert!(chat.record(&id).conversation.is_some());
    chat.runtime()
        .forget_old_request_conversations(end)
        .unwrap();
    assert!(chat.record(&id).conversation.is_none());
}

#[test]
fn a_refused_answers_secret_reaches_neither_the_thread_nor_a_client() {
    let mut chat = Chat::new();
    let id = chat.open("t1", "Export payments");
    let turn = chat.start();
    let secret = "ghp_0123456789abcdefghij0123456789abcdef";
    for _ in 0..3 {
        let wrong = json!({ "text": "Hm", "questions": secret });
        chat.answer(&turn, "request_reply", wrong);
    }
    let view = chat.view(&id);
    assert_eq!(view["failure"], "noAnswer");
    assert!(!view.to_string().contains(secret));
    assert!(!format!("{:?}", chat.deliver_all()).contains(secret));
}
