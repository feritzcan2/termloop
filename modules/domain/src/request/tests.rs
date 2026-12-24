use super::*;

fn person(name: &str) -> RequestPerson {
    RequestPerson {
        kind: RequestPersonKind::Slack,
        id: format!("U-{name}"),
        name: name.into(),
    }
}

fn said(key: &str, text: &str, now: u64) -> RequestMessage {
    RequestMessage {
        id: format!("message-{key}"),
        author: RequestAuthor::Person {
            person: person("Dana"),
        },
        text: text.into(),
        before_the_request: false,
        questions: vec![],
        definition_id: None,
        sent_at_epoch_ms: now,
        delivery: None,
        started_over: false,
        message_key: Some(key.into()),
    }
}

fn request() -> RequestRecord {
    RequestRecord::new(
        "request".into(),
        "project".into(),
        RequestThread {
            channel_id: "C1".into(),
            channel_name: "ideas".into(),
            thread_key: "1".into(),
            permalink: Some("https://acme.example/1".into()),
        },
        person("Dana"),
        said("1", "\n Export payments \nas a file", 10),
        vec![],
        "turn-1".into(),
    )
}

fn answer(id: &str, given: usize, defines: bool) -> RequestAnswer {
    let definition = defines.then(|| RequestDefinition {
        id: format!("definition-{id}"),
        title: "Payments export".into(),
        goal: "Dana can export payments.".into(),
        acceptance_criteria: vec!["A file has every payment of the month.".into()],
        out_of_scope: vec![],
        notes: None,
        state: RequestDefinitionState::Open,
        decided_by: None,
        decided_at_epoch_ms: None,
    });
    RequestAnswer {
        message: RequestMessage {
            id: id.into(),
            author: RequestAuthor::Agent {
                name: "Product Owner".into(),
            },
            text: "Which month?".into(),
            definition_id: definition.as_ref().map(|definition| definition.id.clone()),
            message_key: None,
            ..said("x", "x", 20)
        },
        definition,
        given,
        conversation: None,
    }
}

#[test]
fn a_request_goes_from_an_idea_over_questions_to_an_approved_definition() {
    let mut request = request();
    assert_eq!(request.title, "Export payments");
    assert_eq!(request.state, RequestState::WaitingForAgent);
    assert!(request.is_valid());

    request.state = RequestState::Working;
    request.take_answer(answer("a1", 1, false), "post-1".into(), "unused".into());
    assert_eq!(request.state, RequestState::WaitingForPerson);
    assert!(request.turn.is_none() && request.is_valid());

    request.hear(said("2", "This month", 30), "turn-2".into());
    assert_eq!(request.state, RequestState::WaitingForAgent);
    assert_eq!(request.unanswered().count(), 1);
    request.take_answer(answer("a2", 3, true), "post-2".into(), "unused".into());
    assert_eq!(request.state, RequestState::WaitingForApproval);
    assert_eq!(request.title, "Payments export");
    assert!(request.is_valid());

    request.approve(person("Ada"), "post-3".into(), 40);
    assert_eq!(request.state, RequestState::Approved);
    assert_eq!(request.finished_at_epoch_ms, Some(40));
    assert!(request.is_valid());
    assert_eq!(request.posts.len(), 3);
}

#[test]
fn what_came_in_during_a_turn_starts_the_next_which_decides_on_its_definition() {
    let mut request = request();
    request.state = RequestState::Working;
    request.hear(said("2", "Only card payments", 15), "ignored".into());
    assert_eq!(request.state, RequestState::Working);
    assert_eq!(request.turn.as_ref().unwrap().id, "turn-1");

    request.take_answer(answer("a1", 1, true), "post-1".into(), "turn-2".into());
    assert_eq!(request.state, RequestState::WaitingForAgent);
    assert_eq!(request.turn.as_ref().unwrap().id, "turn-2");
    assert_eq!(
        request.definition.as_ref().unwrap().state,
        RequestDefinitionState::Open
    );
    // The agent's own answer is no message to it.
    assert_eq!(
        request
            .unanswered()
            .map(|message| message.id.as_str())
            .collect::<Vec<_>>(),
        ["message-2"]
    );
    assert!(request.is_valid());

    // Replaced before the thread saw it, it is not shown there any more.
    let mut asks = answer("a2", 3, false);
    asks.message.questions = vec!["Which cards?".into()];
    request.take_answer(asks, "post-2".into(), "unused".into());
    assert_eq!(request.state, RequestState::WaitingForPerson);
    assert!(request.open_definition().is_none());
    assert_eq!(request.posts.len(), 1);
    assert_eq!(request.posts[0].id, "post-2");
    assert_eq!(request.messages[2].delivery, None);
    assert!(request.is_valid());
}

#[test]
fn an_answer_without_questions_leaves_the_open_definition_standing() {
    let mut request = request();
    request.take_answer(answer("a1", 1, true), "post-1".into(), "unused".into());
    request.hear(said("2", "Thanks!", 30), "turn-2".into());
    assert_eq!(request.state, RequestState::WaitingForAgent);
    assert!(request.open_definition().is_some() && request.is_valid());
    request.take_answer(answer("a2", 3, false), "post-2".into(), "unused".into());
    assert_eq!(request.state, RequestState::WaitingForApproval);
    assert_eq!(request.open_definition().unwrap().id, "definition-a1");
    assert!(request.leaves_definition_standing(&request.messages[3]));
    assert!(!request.leaves_definition_standing(&request.messages[1]));
    assert!(request.is_valid());
}

#[test]
fn a_failed_request_goes_on_and_tells_only_its_newest_failure() {
    let mut request = request();
    request.fail(RequestFailure::NoAnswer, None, "post-1".into(), 20);
    assert!(request.is_valid() && request.state.is_finished());
    request.hear(said("2", "Again?", 30), "turn-2".into());
    assert_eq!(request.failure, None);
    assert_eq!(request.unanswered().count(), 2);
    request.fail(RequestFailure::TimedOut, None, "post-2".into(), 40);
    assert_eq!(request.posts.len(), 1);
    assert_eq!(request.posts[0].id, "post-2");
    assert!(request.is_valid());
}

#[test]
fn a_post_is_settled_once_and_its_message_says_so() {
    let mut request = request();
    request.take_answer(answer("a1", 1, false), "post-1".into(), "unused".into());
    assert_eq!(request.messages[1].delivery, Some(RequestDelivery::Waiting));
    assert!(request.settle_post("post-1", Some("7".into())));
    assert_eq!(
        request.messages[1].delivery,
        Some(RequestDelivery::Delivered)
    );
    assert!(request.knows_message("7"));
    assert!(!request.settle_post("post-1", None));
}

#[test]
fn a_thread_is_bounded_in_messages_and_bytes() {
    let mut request = request();
    assert!(request.has_room_for("One more"));
    while request.messages.len() < REQUEST_MESSAGES_MAX - 1 {
        let key = request.messages.len().to_string();
        request
            .messages
            .push(said(&format!("more-{key}"), "Yes", 11));
    }
    assert!(!request.has_room_for("One more"));
    request.messages.truncate(1);
    for index in 0..14 {
        let text = "x".repeat(REQUEST_TEXT_MAX_BYTES);
        request
            .messages
            .push(said(&format!("long-{index}"), &text, 11));
    }
    assert!(!request.has_room_for("One more"));
}

#[test]
fn a_record_that_contradicts_itself_is_refused() {
    let broken: [fn(&mut RequestRecord); 6] = [
        |request| request.state = RequestState::Approved,
        |request| request.turn = None,
        |request| request.failure = Some(RequestFailure::NoAnswer),
        |request| request.messages.clear(),
        |request| request.title = "two\nlines".into(),
        |request| request.thread.permalink = Some("javascript:alert(1)".into()),
    ];
    for change in broken {
        let mut request = request();
        change(&mut request);
        assert!(!request.is_valid(), "{request:?}");
    }
    let long = "ş".repeat(400);
    assert_eq!(
        request_title(&long).chars().count(),
        REQUEST_TITLE_MAX_CHARS
    );
}

fn started_with(mention: &str, earlier: Vec<RequestMessage>) -> RequestRecord {
    let base = request();
    RequestRecord::new(
        base.id,
        base.project_id,
        base.thread,
        base.requested_by,
        said("mention", mention, 100),
        earlier,
        "turn-1".into(),
    )
}

fn earlier(key: &str, text: &str) -> RequestMessage {
    RequestMessage {
        before_the_request: true,
        ..said(key, text, 5)
    }
}

#[test]
fn a_request_in_the_middle_of_a_thread_starts_with_what_was_said() {
    let request = started_with(
        "Please define this",
        vec![
            earlier("a", "Exports are slow"),
            earlier("b", "Yes, for me too"),
        ],
    );
    assert!(request.is_valid());
    assert_eq!(request.title, "Please define this");
    assert_eq!(request.newest_message_key, "mention");
    assert_eq!(request.created_at_epoch_ms, 100);
    assert_eq!(
        request
            .messages
            .iter()
            .map(|message| (message.text.as_str(), message.sent_at_epoch_ms))
            .collect::<Vec<_>>(),
        [
            ("Exports are slow", 5),
            ("Yes, for me too", 5),
            ("Please define this", 100)
        ]
    );
    assert!(request.knows_message("a"));
    assert_eq!(request.unanswered().count(), 3);

    let silent = started_with("", vec![earlier("a", "Exports are slow")]);
    assert!(silent.is_valid());
    assert_eq!(silent.title, "Exports are slow");
    let nothing = started_with("", vec![]);
    assert!(nothing.is_valid());
    assert_eq!(nothing.title, "New request");
}

#[test]
fn only_the_newest_earlier_messages_are_kept_and_each_once() {
    let mut many = (0..60)
        .map(|index| earlier(&index.to_string(), "More"))
        .collect::<Vec<_>>();
    many.push(earlier("59", "Twice"));
    many.push(earlier("mention", "The mention itself"));
    let request = started_with("Do it", many);
    assert!(request.is_valid());
    assert_eq!(request.messages.len(), REQUEST_EARLIER_MAX + 1);
    assert_eq!(request.messages[0].message_key.as_deref(), Some("10"));
    assert_eq!(request.messages[REQUEST_EARLIER_MAX - 1].text, "Twice");

    let long = (0..20)
        .map(|index| earlier(&index.to_string(), &"x".repeat(REQUEST_TEXT_MAX_BYTES)))
        .collect();
    let request = started_with("Do it", long);
    assert_eq!(request.messages.len(), 9);
    assert!(request.has_room_for("An answer"));
}
