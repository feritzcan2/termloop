use super::*;

impl Chat {
    fn recorded() -> Self {
        let mut chat = Self::new();
        chat.runtime().keep_run_history(true);
        chat
    }

    fn runs(&mut self, params: Value) -> Value {
        self.runtime().handle("agentRun.list", params).unwrap()
    }

    fn run_of(&mut self, id: &Value) -> Value {
        let project = self.run.project.clone();
        self.runtime()
            .handle(
                "agentRun.get",
                json!({ "projectId": project, "kind": "request", "id": id }),
            )
            .unwrap()
    }
}

fn outcomes(rows: &Value) -> Vec<(&str, &str)> {
    rows.as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["result"].as_str().unwrap(),
                row["outcome"].as_str().unwrap(),
            )
        })
        .collect()
}

#[test]
fn every_turn_is_a_run_from_the_moment_it_waits() {
    let mut chat = Chat::recorded();
    let id = chat.open("t1", "Export payments");
    let page = chat.runs(json!({}));
    let waiting = &page["current"][0];
    assert_eq!(outcomes(&page["current"]), [("waiting", "queued")]);
    assert_eq!(waiting["kind"], "request");
    assert_eq!(waiting["requestId"], id);
    assert_eq!(waiting["channelName"], "ideas");
    assert_eq!(waiting["title"], "Export payments");
    assert_eq!(waiting["provider"], "claude");
    assert!(waiting.get("startedAtEpochMs").is_none());

    let first = chat.start();
    let page = chat.runs(json!({}));
    assert_eq!(outcomes(&page["current"]), [("running", "running")]);
    assert_eq!(page["current"][0]["id"], first.id);
    assert_eq!(page["entries"], json!([]));
    chat.reply(&first);
    chat.leave(&first, 0);
    chat.say("t1", "The last one");
    let second = chat.start();
    chat.define(&second);
    chat.leave(&second, 0);

    let page = chat.runs(json!({}));
    assert_eq!(page["current"], json!([]));
    let rows = &page["entries"];
    assert_eq!(
        outcomes(rows),
        [("waiting", "defined"), ("waiting", "asked")]
    );
    assert_eq!(rows[0]["title"], "Payments export");
    assert_eq!(rows[1]["title"], "Export payments");
    assert_eq!(rows[1]["id"], first.id);
    assert_eq!(rows[1]["agentName"], "Product Owner");
    assert!(rows[1]["startedAtEpochMs"].as_u64() < rows[1]["finishedAtEpochMs"].as_u64());
    assert_eq!(chat.run_of(&rows[0]["id"])["conversation"], "continued");
    assert!(
        chat.run_of(&rows[1]["id"])
            .as_object()
            .unwrap()
            .get("conversation")
            .is_none()
    );

    // The filters know them.
    let count =
        |chat: &mut Chat, params: Value| chat.runs(params)["entries"].as_array().unwrap().len();
    let project = chat.run.project.clone();
    assert_eq!(count(&mut chat, json!({ "projectId": project })), 2);
    assert_eq!(count(&mut chat, json!({ "result": "waiting" })), 2);
    assert_eq!(count(&mut chat, json!({ "result": "yes" })), 0);
    assert_eq!(count(&mut chat, json!({ "taskId": "pr-task" })), 0);
    assert_eq!(
        count(
            &mut chat,
            json!({ "teamAgentId": TEAM_AGENT_PRODUCT_OWNER_ID })
        ),
        2
    );
    let page = chat.runs(json!({ "limit": 1 }));
    let older = chat.runs(json!({ "limit": 1, "cursor": page["nextCursor"] }));
    assert_eq!(older["entries"][0], rows[1]);

    // Nothing anybody wrote is kept but the title, nor where the agent's own
    // conversation is; and it is all there after a restart.
    let file = chat
        .run
        .root
        .join("agent-runs.v1")
        .join(format!("{project}.jsonl"));
    let kept = std::fs::read_to_string(file).unwrap();
    let conversation = conversation_argument(&second).1;
    for private in ["Which month?", "The last one", "key-1", &conversation] {
        assert!(!kept.contains(private), "{private}");
        assert!(!rows.to_string().contains(private), "{private}");
    }
    chat.restart();
    chat.runtime().keep_run_history(true);
    assert_eq!(chat.runs(json!({}))["entries"], *rows);
}

#[test]
fn a_turn_without_an_answer_says_why_and_a_retry_is_another_run() {
    let mut chat = Chat::recorded();
    let id = chat.open("t1", "Export payments");
    let turn = chat.start();
    chat.now += 5_000;
    chat.leave(&turn, 1);
    let page = chat.runs(json!({ "result": "failed" }));
    let failed = &page["entries"][0];
    assert_eq!(failed["outcome"], "failed");
    assert_eq!(failed["requestFailure"], "agentStopped");
    assert_eq!(
        failed["finishedAtEpochMs"].as_u64().unwrap()
            - failed["startedAtEpochMs"].as_u64().unwrap(),
        5_000
    );

    // Cancelled while it waits, so it never started.
    chat.change("request.retry", &id);
    chat.change("request.cancel", &id);
    let page = chat.runs(json!({}));
    assert_eq!(page["current"], json!([]));
    assert_eq!(
        outcomes(&page["entries"]),
        [("failed", "cancelled"), ("failed", "failed")]
    );
    assert!(page["entries"][0].get("startedAtEpochMs").is_none());
    assert!(page["entries"][0].get("requestFailure").is_none());
}

#[test]
fn a_turn_cancelled_at_work_or_without_its_checkout_kept_when_it_started() {
    let mut chat = Chat::recorded();
    let id = chat.open("t1", "Export payments");
    let turn = chat.start();
    chat.change("request.cancel", &id);
    chat.leave(&turn, 0);
    chat.open("t2", "Import payments");
    let now = chat.now;
    let turn_id = chat.runtime().plan_due_requests(now).0[0]
        .turn_id()
        .to_owned();
    let failure = Err(EvaluationWorkspaceFailure::RepositoryUnavailable);
    assert!(
        chat.runtime()
            .settle_request_preparation(&turn_id, failure, now)
            .is_none()
    );
    let page = chat.runs(json!({}));
    assert_eq!(
        outcomes(&page["entries"]),
        [("failed", "failed"), ("failed", "cancelled")]
    );
    let rows = page["entries"].as_array().unwrap();
    assert!(rows.iter().all(|row| row["startedAtEpochMs"].is_u64()));
    assert_eq!(rows[0]["requestFailure"], "agentCouldNotStart");
}

#[test]
fn a_turn_that_starts_over_stays_one_run() {
    let mut chat = Chat::recorded();
    chat.open("t1", "Export payments");
    let first = chat.start();
    chat.reply(&first);
    chat.leave(&first, 0);
    chat.say("t1", "The last one");
    let lost = chat.start();
    chat.leave(&lost, 1);
    assert_eq!(
        outcomes(&chat.runs(json!({}))["current"]),
        [("waiting", "queued")]
    );
    let again = chat.start();
    assert_eq!(again.id, lost.id);
    chat.reply(&again);
    let page = chat.runs(json!({}));
    assert_eq!(page["entries"].as_array().unwrap().len(), 2);
    let run = chat.run_of(&json!(again.id));
    assert_eq!(run["conversation"], "startedOver");
}

#[test]
fn answers_from_before_turns_were_kept_have_no_start() {
    let mut chat = Chat::new();
    chat.open("t1", "Export payments");
    let first = chat.start();
    chat.reply(&first);
    chat.leave(&first, 0);
    chat.runtime().keep_run_history(true);
    let old = chat.runs(json!({}))["entries"].clone();
    assert_eq!(outcomes(&old), [("waiting", "asked")]);
    assert_eq!(old[0]["agentName"], "Product Owner");
    assert!(old[0].get("startedAtEpochMs").is_none());
    assert_eq!(chat.run_of(&old[0]["id"])["run"], old[0]);

    // Later turns stand beside it, each once.
    chat.say("t1", "The last one");
    let second = chat.start();
    chat.reply(&second);
    let page = chat.runs(json!({}));
    assert_eq!(page["entries"].as_array().unwrap().len(), 2);
    assert_eq!(page["entries"][0]["id"], second.id);
    assert_eq!(page["entries"][1], old[0]);
}
