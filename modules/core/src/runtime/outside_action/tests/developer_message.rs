//! An action that writes to whoever opened the change's pull request.

use termloop_providers::CommitAuthor;

use super::*;
use crate::task_source::developer_contacts::NoDeveloper;
use crate::task_source::developers::tests::{AUTHOR, only_the_author, see_seven, switch};

const ADDRESS: &str = "dana.private@acme.example";

fn sent(name: &str) -> Value {
    let message = json!({
        "service": "chat", "name": name, "id": "U0123",
        "text": format!("Told {ADDRESS}, that it arrived."),
    });
    json!({"outcome": "done", "message": message.to_string()})
}

impl Fixture {
    /// The step writes to the developer; pull request 7 is by `opener`.
    fn to_developer(opener: Option<&str>) -> Self {
        let mut fixture = Self::new();
        fixture.change_action(|action| {
            action.recipient = Some(termloop_domain::PlaybookActionRecipient::Developer);
        });
        let root = fixture.run.root.clone();
        see_seven(fixture.runtime(), &root, opener, NOW - 1);
        fixture
    }

    fn developers(&mut self) -> Value {
        let project = self.run.project.clone();
        self.runtime()
            .handle("developer.list", json!({"projectId": project}))
            .unwrap()
    }

    fn set_contact(&mut self, service: &str, name: Option<&str>) -> Result<Value, CoreError> {
        let mut params =
            json!({"projectId": self.run.project, "login": AUTHOR, "service": service});
        if let Some(name) = name {
            params["name"] = json!(name);
        }
        self.runtime().handle("developer.contactSet", params)
    }

    /// Everything that is stored and everything clients get.
    fn everything(&mut self) -> String {
        let project = self.run.project.clone();
        let developers = self.developers();
        let runtime = self.runtime();
        let view = runtime
            .playbook_runtime(json!({"projectId": project}))
            .unwrap();
        let runs = runtime.handle("agentRun.list", json!({})).unwrap();
        let details = runs["current"]
            .as_array()
            .into_iter()
            .chain(runs["entries"].as_array())
            .flatten()
            .map(|row| {
                runtime
                    .handle(
                        "agentRun.get",
                        json!({"projectId": project, "kind": "action", "id": row["id"]}),
                    )
                    .unwrap()
            })
            .collect::<Vec<_>>();
        assert!(!details.is_empty());
        let state = std::fs::read_to_string(self.run.root.join("state.json")).unwrap();
        format!("{state}{view}{runs}{developers}{details:?}")
    }
}

#[test]
fn it_looks_the_developer_up_once_and_keeps_whom_it_found() {
    let mut fixture = Fixture::to_developer(Some(AUTHOR));
    fixture.runtime().keep_run_history(true);
    fixture.answer(PlaybookStepVerdict::Passed, NOW);
    // GitHub is asked how they sign their commits first, once.
    assert!(fixture.nothing_starts(NOW));
    let lookups = fixture.runtime().take_commit_author_lookups();
    assert_eq!(lookups.len(), 1);
    assert!(fixture.nothing_starts(NOW));
    assert!(fixture.runtime().take_commit_author_lookups().is_empty());
    let run_id = lookups[0].run_id().to_owned();
    fixture.runtime().note_commit_author(
        &run_id,
        Some(CommitAuthor {
            name: Some("Dana Kaya".into()),
            address: Some(ADDRESS.into()),
        }),
    );
    let (_, planned) = fixture.start(NOW);
    let prompt = planned.launch.delivered_prompt().unwrap();
    assert!(
        prompt.contains(&format!(r#""login":"{AUTHOR}""#)),
        "{prompt}"
    );
    assert!(prompt.contains(ADDRESS) && prompt.contains(r#""services":["Chat"]"#));
    assert!(!fixture.everything().contains(ADDRESS));

    // What it has to say has a form, and a refused report ends nothing.
    for wrong in [
        json!({"outcome": "done", "message": "Wrote Dana."}),
        sent(ADDRESS),
        json!({"outcome": "done",
            "message": json!({"service": "Mail", "name": "Dana", "text": "Told."}).to_string()}),
    ] {
        assert!(refusal(fixture.report(wrong, NOW + 1)).contains("message"));
    }
    assert_eq!(fixture.view()["state"], "running");
    fixture.report(sent("Dana Kaya"), NOW + 2).unwrap();
    let view = fixture.view();
    assert_eq!(view["state"], "done");
    assert_eq!(view["message"], "Told [address] that it arrived.");
    assert_eq!(
        view["sentTo"],
        json!({"login": AUTHOR, "name": "Dana Kaya", "service": "Chat"})
    );
    let developers = fixture.developers();
    assert_eq!(
        developers["developers"][0]["contacts"],
        json!([{"service": "Chat", "name": "Dana Kaya", "source": "found"}])
    );
    assert!(!fixture.everything().contains(ADDRESS));

    // The next one goes to the same person without another look.
    let root = fixture.run.root.clone();
    refresh_pull_request_seven(fixture.runtime(), &root, Some(HEAD_B), 2_000, NOW + 10);
    let run = fixture.run.runtime.store.playbook_action_runs()[0].clone();
    let (recipient, _) = fixture
        .runtime()
        .message_recipient(
            &PlaybookActionRun {
                head_commit: HEAD_B.into(),
                ..run
            },
            &[SEND.into()],
            false,
        )
        .ok()
        .flatten()
        .expect("the contact is known");
    assert_eq!(recipient.contacts[0].user_id.as_deref(), Some("U0123"));
    assert_eq!(recipient.commit_author, None);
}

#[test]
fn a_contact_an_admin_set_wins() {
    let mut fixture = Fixture::to_developer(Some(AUTHOR));
    let set = fixture.set_contact("Chat", Some("Dana the First")).unwrap();
    assert_eq!(set["developers"][0]["contacts"][0]["source"], "admin");
    for wrong in ["", ADDRESS, "a\nb"] {
        assert!(fixture.set_contact("Chat", Some(wrong)).is_err());
    }
    fixture.answer(PlaybookStepVerdict::Passed, NOW);
    let (_, planned) = fixture.start(NOW);
    assert!(
        planned
            .launch
            .delivered_prompt()
            .unwrap()
            .contains("Dana the First")
    );
    fixture.report(sent("Somebody Else"), NOW + 1).unwrap();
    let kept = fixture.developers()["developers"][0]["contacts"].clone();
    assert_eq!(kept[0]["name"], "Dana the First");
    let cleared = fixture.set_contact("chat", None).unwrap();
    assert!(cleared["developers"][0].get("contacts").is_none());
}

#[test]
fn nobody_is_written_to_when_the_developer_is_a_bot_or_not_known() {
    for (opener, problem, said) in [
        (Some("helper[bot]"), NoDeveloper::Bot, "A bot opened"),
        (None, NoDeveloper::Unknown, "not known who opened"),
    ] {
        let mut fixture = Fixture::to_developer(opener);
        assert_eq!(
            fixture.runtime().developer_of_change("pr-task").err(),
            Some(problem)
        );
        fixture.answer(PlaybookStepVerdict::Passed, NOW);
        assert!(fixture.nothing_starts(NOW));
        assert!(fixture.runtime().take_commit_author_lookups().is_empty());
        let view = fixture.view();
        assert_eq!(
            (&view["state"], &view["reason"]),
            (&json!("failed"), &json!("agentCouldNotStart"))
        );
        assert!(view["message"].as_str().unwrap().contains(said), "{view}");
    }
}

#[test]
fn a_person_that_is_not_found_is_a_failure_and_nothing_is_kept() {
    let mut fixture = Fixture::to_developer(Some(AUTHOR));
    fixture.answer(PlaybookStepVerdict::Passed, NOW);
    assert!(fixture.nothing_starts(NOW));
    let run_id = fixture.runtime().take_commit_author_lookups()[0]
        .run_id()
        .to_owned();
    // GitHub did not answer: the login alone has to do.
    fixture.runtime().note_commit_author(&run_id, None);
    fixture.start(NOW);
    fixture
        .report(
            json!({"outcome": "failed", "message": format!("Could not find {ADDRESS} in Chat")}),
            NOW + 1,
        )
        .unwrap();
    let view = fixture.view();
    assert_eq!(view["reason"], "agentReportedFailure");
    assert_eq!(view["message"], "Could not find [address] in Chat");
    assert!(view.get("sentTo").is_none());
    assert!(
        fixture.developers()["developers"][0]
            .get("contacts")
            .is_none()
    );
}

#[test]
fn a_developer_who_is_off_gets_nothing() {
    let mut fixture = Fixture::to_developer(Some(AUTHOR));
    let root = fixture.run.root.clone();
    only_the_author(fixture.runtime(), &root, NOW);
    fixture.answer(PlaybookStepVerdict::Passed, NOW + HOUR);
    switch(fixture.runtime(), AUTHOR, false, NOW + 2 * HOUR);
    assert!(fixture.nothing_starts(NOW + 3 * HOUR));
    assert!(fixture.runtime().take_commit_author_lookups().is_empty());
    assert_eq!(fixture.view()["reason"], "noLongerNeeded");
}
