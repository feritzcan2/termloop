use termloop_domain::{
    RequestAnswer, RequestAuthor, RequestDefinition, RequestDefinitionState, RequestMessage,
    RequestPerson, RequestPersonKind,
};

use super::*;
use crate::runtime::agent_work::tests::{TOKEN, Working, pushed};
use crate::runtime::request::{
    IncomingRequestMessage, RequestChange, RequestDecision, RequestIntake, RequestPostContent,
    RequestRefusal,
};

/// A Project whose requests can be built, and its thread.
struct Office {
    working: Working,
    now: u64,
    threads: usize,
}

fn dana() -> RequestPerson {
    RequestPerson {
        kind: RequestPersonKind::Slack,
        id: "U-DANA".into(),
        name: "Dana".into(),
    }
}

impl Office {
    fn new() -> Self {
        Self {
            working: Working::new(),
            now: termloop_platform::current_epoch_ms(),
            threads: 0,
        }
    }

    fn runtime(&mut self) -> &mut CoreRuntime {
        &mut self.working.run.runtime
    }

    fn turn(&mut self, on: bool) -> Result<(), CoreError> {
        let project = self.working.run.project.clone();
        let build = on.then(|| RequestFlowBuild {
            team_agent_id: self.working.writer.clone(),
            base_branch: "main".into(),
        });
        self.runtime().set_request_flow_build(&project, build)
    }

    /// A request whose definition waits for approval.
    fn defined(&mut self) -> String {
        self.threads += 1;
        let key = format!("thread-{}", self.threads);
        let message = IncomingRequestMessage {
            project_id: self.working.run.project.clone(),
            channel_id: "C1".into(),
            channel_name: "ideas".into(),
            thread_key: key.clone(),
            message_key: key.clone(),
            permalink: None,
            person: dana(),
            text: "Export payments, says a word only the thread has".into(),
            starts: true,
            earlier: vec![],
        };
        let now = self.now;
        let intake = self.runtime().receive_request_message(message, now);
        let Ok(RequestIntake::Recorded { request_id }) = intake else {
            panic!("{intake:?}");
        };
        let mut request = self.record(&request_id);
        let definition_id = format!("definition-{}", self.threads);
        request.take_answer(
            RequestAnswer {
                message: RequestMessage {
                    id: format!("answer-{}", self.threads),
                    author: RequestAuthor::Agent {
                        name: "Product Owner".into(),
                    },
                    text: "This is it.".into(),
                    before_the_request: false,
                    questions: vec![],
                    definition_id: Some(definition_id.clone()),
                    sent_at_epoch_ms: now,
                    delivery: None,
                    started_over: false,
                    message_key: None,
                },
                definition: Some(RequestDefinition {
                    id: definition_id,
                    title: "Payments export".into(),
                    goal: "Dana can export a month.".into(),
                    acceptance_criteria: vec!["Every payment is in the file.".into()],
                    out_of_scope: vec!["Refunds".into()],
                    notes: None,
                    state: RequestDefinitionState::Open,
                    decided_by: None,
                    decided_at_epoch_ms: None,
                }),
                given: 1,
                conversation: None,
            },
            format!("post-{}", self.threads),
            "no turn".into(),
        );
        self.runtime().keep_request(request).unwrap();
        request_id
    }

    fn record(&self, id: &str) -> RequestRecord {
        self.working.run.runtime.store.request(id).unwrap().clone()
    }

    fn approve(&mut self, id: &str) -> RequestChange {
        let definition = self.record(id).definition.unwrap().id;
        let now = self.now;
        self.runtime()
            .decide_request(id, &definition, RequestDecision::Approve, dana(), now)
            .unwrap()
    }

    fn change(&mut self, method: &str, id: &str) -> Value {
        let now = self.now;
        self.runtime()
            .change_request(method, json!({ "requestId": id }), dana(), now)
            .unwrap()
            .0
    }

    fn advance(&mut self) -> bool {
        self.now += 1;
        let now = self.now;
        self.runtime().advance_request_builds(now)
    }

    fn build(&self, id: &str) -> Value {
        let runtime = &self.working.run.runtime;
        let listed = runtime.list_requests(json!({})).unwrap();
        let row = listed["requests"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == id)
            .unwrap();
        let whole = runtime.get_request(json!({ "requestId": id })).unwrap();
        assert_eq!(row["build"], whole["request"]["build"]);
        row["build"].clone()
    }

    /// Everything the threads are still to be told of builds. It is told now.
    fn news(&mut self) -> Vec<RequestBuildNews> {
        let mut news = Vec::new();
        loop {
            let due = self.runtime().due_request_posts(u64::MAX);
            let Some(post) = due.into_iter().next() else {
                return news;
            };
            self.runtime()
                .request_post_delivered(&post.post_id, "1.1")
                .unwrap();
            if let RequestPostContent::Build { news: one } = post.content {
                news.push(one);
            }
        }
    }
}

#[test]
fn without_build_an_approval_starts_nothing_and_never_will() {
    let mut office = Office::new();
    let before = office.defined();
    assert_eq!(office.approve(&before), RequestChange::Made);
    let open = office.defined();
    office.turn(true).unwrap();
    // Neither the approved one nor the one that was there already.
    assert!(!office.advance());
    assert_eq!(office.approve(&open), RequestChange::Made);
    assert!(!office.advance());
    for id in [&before, &open] {
        assert!(office.build(id).is_null());
        assert_eq!(office.change("request.retry", id)["refusal"], "notOpen");
    }
    assert!(office.working.list().is_empty());
    assert!(office.news().is_empty());
}

#[test]
fn an_approval_starts_one_piece_of_work_that_becomes_a_pull_request() {
    let mut office = Office::new();
    office.turn(true).unwrap();
    let id = office.defined();
    // Whoever approves is told what that starts.
    let due = office.runtime().due_request_posts(u64::MAX);
    assert!(matches!(
        &due[0].content,
        RequestPostContent::Definition { builds: Some((agent, branch)), .. }
            if agent == "Writer" && branch == "main"
    ));
    assert!(!office.advance());
    assert!(office.working.list().is_empty());
    assert_eq!(
        office.build(&id),
        json!({ "teamAgentName": "Writer", "baseBranch": "main" })
    );
    // Turned off meanwhile: this request keeps its way.
    office.turn(false).unwrap();

    assert_eq!(office.approve(&id), RequestChange::Made);
    assert_eq!(
        office.approve(&id),
        RequestChange::Refused(RequestRefusal::NotOpen)
    );
    office.advance();
    office.advance();
    let work = office.working.list();
    assert_eq!(work.len(), 1);
    assert_eq!(work[0]["source"], "request");
    assert_eq!(
        work[0]["request"],
        json!({ "requestId": id, "title": "Payments export" })
    );
    assert_eq!(work[0]["title"], "Payments export");
    assert_eq!(office.build(&id)["workId"], work[0]["id"]);
    assert_eq!(office.build(&id)["state"], "queued");
    assert_eq!(office.change("request.retry", &id)["refusal"], "busy");

    // The agent gets the definition, and nothing else of the thread.
    let (run_id, plan) = office
        .working
        .pass(termloop_platform::current_epoch_ms())
        .remove(0);
    let prompt = plan.launch.delivered_prompt().unwrap().to_owned();
    assert!(prompt.contains(r#""goal":"Dana can export a month.""#));
    assert!(!prompt.contains("only the thread has"));
    office.working.run.register_as(
        &plan.session_id,
        crate::session_launch::AgentMcpRole::AgentWork { run_id },
        TOKEN,
    );
    assert_eq!(office.build(&id)["state"], "working");
    assert!(office.advance() && !office.advance());
    assert_eq!(office.news(), [RequestBuildNews::Started]);

    // Nothing personal goes into what everybody can read.
    let refused = office
        .runtime()
        .plan_work_submission(TOKEN, "Done for dana@example.com");
    assert!(matches!(
        refused,
        Err(CoreError::ChangeSubmissionRefused(_))
    ));
    office.working.submit(pushed(Ok(7)));
    assert!(office.advance() && !office.advance());
    let url = "https://github.com/acme/widgets/pull/7";
    assert_eq!(
        office.news(),
        [RequestBuildNews::Opened {
            number: 7,
            url: url.into()
        }]
    );
    let build = office.build(&id);
    assert_eq!(build["state"], "pushedAndOpened");
    assert_eq!(build["pullRequestNumber"], 7);
    assert_eq!(build["pullRequestUrl"], url);
    assert_eq!(office.change("request.retry", &id)["refusal"], "notOpen");
    assert_eq!(office.working.list().len(), 1);
}

#[test]
fn a_build_says_once_why_it_waits_and_a_failed_one_is_built_again() {
    let mut office = Office::new();
    office.turn(true).unwrap();
    let id = office.defined();
    office.approve(&id);
    office.news();
    let writer = office.working.writer.clone();
    office.turn(false).unwrap();
    office.working.save_agent(Some(&writer), "read");
    for _ in 0..3 {
        let now = office.now;
        assert!(office.working.pass(now).is_empty());
        office.advance();
    }
    assert_eq!(office.build(&id)["waitReason"], "teamAgentCannotWrite");
    assert_eq!(
        office.news(),
        [RequestBuildNews::Waits {
            reason: "teamAgentCannotWrite".into()
        }]
    );
    office.working.save_agent(Some(&writer), "write");
    let run_id = office.working.started();
    office.runtime().fail_agent_work_launch(&run_id);
    office.advance();
    // That it had started is not worth telling any more.
    let failure = AgentWorkFailure::AgentCouldNotStart;
    assert_eq!(office.news(), [RequestBuildNews::Failed { failure }]);
    assert_eq!(office.build(&id)["failure"], "agentCouldNotStart");
    assert!(!office.advance());

    let first = office.build(&id)["workId"].clone();
    let answer = office.change("request.retry", &id);
    assert!(answer["refusal"].is_null());
    assert_eq!(answer["request"]["state"], "approved");
    assert_eq!(answer["request"]["build"]["state"], "queued");
    assert_eq!(office.change("request.retry", &id)["refusal"], "busy");
    let work = office.working.list();
    assert_eq!(work.len(), 2);
    assert_ne!(answer["request"]["build"]["workId"], first);
    let asked = |index: usize| {
        let id = work[index]["id"].as_str().unwrap();
        let record = office.working.run.runtime.agent_work_record(id);
        record.unwrap().request.clone()
    };
    assert!(asked(0).is_some() && asked(0) == asked(1));

    // An admin cancels it; it stays cancelled until somebody tries again.
    let second = work[0]["id"].as_str().unwrap().to_owned();
    office.working.cancel(&second);
    assert!(office.advance() && !office.advance());
    assert_eq!(office.news(), [RequestBuildNews::Cancelled]);
}

#[test]
fn a_full_queue_delays_a_build_and_loses_none() {
    let mut office = Office::new();
    office.turn(true).unwrap();
    let mut others = (0..AGENT_WORK_OPEN_MAX)
        .map(|index| office.working.ask(&index.to_string()))
        .collect::<Vec<_>>();
    let id = office.defined();
    assert_eq!(office.approve(&id), RequestChange::Made);
    assert!(!office.advance());
    let build = office.build(&id);
    assert_eq!(build["waitReason"], "tooManyOpen");
    assert!(build.get("workId").is_none());
    assert_eq!(
        office.news(),
        [RequestBuildNews::Waits {
            reason: "tooManyOpen".into()
        }]
    );
    office.working.cancel(&others.remove(0));
    assert!(office.advance());
    assert_eq!(office.build(&id)["state"], "queued");
}

#[test]
fn nobody_but_the_approval_starts_such_work() {
    let mut office = Office::new();
    let mut params = office.working.params("one");
    params["source"] = json!("request");
    let refused = office
        .runtime()
        .start_agent_work(params, PlaybookDecisionActor::Local);
    assert!(matches!(refused, Err(CoreError::InvalidParams(_))));
}

#[test]
fn a_flow_names_an_agent_that_writes_and_a_branch_the_project_follows() {
    let mut office = Office::new();
    let project = office.working.run.project.clone();
    let writer = office.working.writer.clone();
    for (agent, branch) in [
        ("nobody", "main"),
        (TEAM_AGENT_PRODUCT_OWNER_ID, "main"),
        (writer.as_str(), "elsewhere"),
    ] {
        let build = RequestFlowBuild {
            team_agent_id: agent.into(),
            base_branch: branch.into(),
        };
        let refused = office
            .runtime()
            .set_request_flow_build(&project, Some(build));
        assert!(matches!(refused, Err(CoreError::InvalidParams(_))));
    }
    let flow = |office: &mut Office| {
        office
            .runtime()
            .handle("requestFlow.get", json!({ "projectId": project }))
            .unwrap()["flow"]
            .clone()
    };
    assert!(flow(&mut office).get("build").is_none());
    office.turn(true).unwrap();
    assert_eq!(
        flow(&mut office),
        json!({
            "projectId": project,
            "agentName": "Product Owner",
            "channels": [],
            "build": { "teamAgentId": writer, "teamAgentName": "Writer", "baseBranch": "main" },
        })
    );
    // The agent stays, and stays able to write, while it is needed.
    let revision = office.runtime().list_team_agents()["revision"].clone();
    let deleted = office.runtime().handle(
        "teamAgent.delete",
        json!({ "id": writer, "expectedRevision": revision }),
    );
    assert!(deleted.unwrap_err().to_string().contains("builds"));
    office.turn(false).unwrap();
    assert!(flow(&mut office).get("build").is_none());
}
