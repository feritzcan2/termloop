use std::path::Path;

use serde_json::json;
use termloop_gitio::GitRunner;
use termloop_gitio::test_support as git;
use termloop_providers::GitHubAppContentsAccess;

use super::submission::tests::FakeWorkHost;
use super::*;
use crate::companion_integrations::playbook_runtime::tests::HEAD_A;
use crate::runtime::playbook_evaluation::environment_setup::tests::set_up_project;
use crate::runtime::playbook_evaluation::run_commands::tests::{Run, configuration};
use crate::runtime::playbook_evaluation::run_container::tests::{FakeCli, exited};
use crate::runtime::playbook_evaluation::run_container::{
    ContainerAnswer, ContainerProgram, ContainerRuntime,
};
use crate::runtime::playbook_evaluation::workspace::tests::install_fake_for;
use crate::runtime::playbook_fixer::submission::tests::FakeHost;
use crate::runtime::playbook_fixer::submission::{PushedChange, SubmissionFailure};
use crate::session_launch::{PlannedEvaluator, PlaybookEvaluationLaunch, planned_evaluator};

pub(crate) const TOKEN: &str = "work-token";
pub(crate) const COMMIT: &str = "cccccccccccccccccccccccccccccccccccccccc";

pub(crate) struct Working {
    pub(crate) run: Run,
    pub(crate) host: Arc<FakeWorkHost>,
    pub(crate) writer: String,
}

fn ada() -> PlaybookDecisionActor {
    PlaybookDecisionActor::Device {
        device_id: "0a".repeat(16),
        device_name: "Ada".into(),
    }
}

impl Working {
    /// A Project that tracks `main`, on a server where everything work needs
    /// is there.
    pub(crate) fn new() -> Self {
        let mut run = Run::new("read");
        run.enable();
        let runner = GitRunner::discover().unwrap();
        git::initialize_repository(&runner, &run.root).unwrap();
        git::set_remote_url(
            &runner,
            &run.root,
            "origin",
            Path::new("https://github.com/acme/widgets.git"),
        )
        .unwrap();
        let project = run.project.clone();
        install_fake_for(&mut run.runtime, &project);
        let host = FakeWorkHost::new(FakeHost::new(&run.root, HEAD_A), &run.root);
        run.runtime.agent_work.host = Some(host.clone());
        let mut working = Self {
            run,
            host,
            writer: String::new(),
        };
        working.save_agent(None, "write");
        working.writer = working.run.runtime.list_team_agents()["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|agent| agent["name"] == "Writer")
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        working
    }

    pub(crate) fn save_agent(&mut self, id: Option<&str>, permission: &str) {
        let library = self.run.runtime.list_team_agents();
        let mut params = json!({
            "name": "Writer",
            "description": "Writes",
            "instructions": "Prefer small diffs.",
            "provider": "claude",
            "permission": permission,
            "expectedRevision": library["revision"],
        });
        let method = match id {
            Some(id) => {
                params["id"] = json!(id);
                "teamAgent.update"
            }
            None => "teamAgent.create",
        };
        self.run.runtime.handle(method, params).unwrap();
    }

    pub(crate) fn params(&self, request: &str) -> Value {
        json!({
            "projectId": self.run.project,
            "requestId": request,
            "source": "dashboard",
            "baseBranch": "main",
            "title": format!("Add page {request}"),
            "instructions": "Add it.\r\nTest it.",
            "teamAgentId": self.writer,
        })
    }

    pub(crate) fn ask(&mut self, request: &str) -> String {
        let params = self.params(request);
        let answer = self.run.runtime.start_agent_work(params, ada()).unwrap();
        assert_eq!(answer["accepted"], true);
        answer["work"]["id"].as_str().unwrap().to_owned()
    }

    pub(crate) fn list(&self) -> Vec<Value> {
        self.run
            .runtime
            .list_agent_work(json!({"projectId": self.run.project}))
            .unwrap()["work"]
            .as_array()
            .unwrap()
            .clone()
    }

    fn row(&self, id: &str) -> Value {
        self.list()
            .into_iter()
            .find(|work| work["id"] == id)
            .unwrap()
    }

    /// One pass of the server at `now`.
    pub(crate) fn pass(&mut self, now: u64) -> Vec<(String, PlannedEvaluator)> {
        let (due, _) = self.run.runtime.plan_due_agent_work(now);
        due.into_iter()
            .filter_map(|preparation| self.run.runtime.settle_agent_work(preparation.prepare()))
            .map(|(run_id, plan)| (run_id, planned_evaluator(&plan)))
            .collect()
    }

    fn start(&mut self) -> Vec<(String, PlannedEvaluator)> {
        self.pass(termloop_platform::current_epoch_ms())
    }

    pub(crate) fn started(&mut self) -> String {
        let mut started = self.start();
        assert_eq!(started.len(), 1, "{:?}", self.list());
        let (run_id, plan) = started.remove(0);
        self.run.register_as(
            &plan.session_id,
            AgentMcpRole::AgentWork {
                run_id: run_id.clone(),
            },
            TOKEN,
        );
        run_id
    }

    /// The server stopped what ended runs left, and removed their containers.
    pub(crate) fn sweep(&mut self) {
        let runtime = &mut self.run.runtime;
        for session in runtime.obsolete_playbook_evaluator_sessions().unwrap() {
            runtime
                .store
                .mark_session_exited(&runtime.write_authority, &session)
                .unwrap();
        }
        runtime.release_ended_evaluation_workspaces();
        for ended in runtime.take_ended_run_containers() {
            runtime.settle_ended_run_container(ended, true);
        }
    }

    pub(crate) fn cancel(&mut self, id: &str) -> Value {
        self.run
            .runtime
            .cancel_agent_work(json!({"projectId": self.run.project, "id": id}))
            .unwrap()
    }

    pub(crate) fn exit(&mut self, run_id: &str) {
        let session = self.run.runtime.agent_work.runs[run_id].session_id.clone();
        self.run
            .runtime
            .store
            .mark_session_exited(&self.run.runtime.write_authority, &session)
            .unwrap();
    }

    pub(crate) fn submit(&mut self, outcome: Result<WorkOutcome, WorkRefusal>) -> Value {
        let submission = self
            .run
            .runtime
            .plan_work_submission(TOKEN, "Add the page")
            .unwrap();
        self.run
            .runtime
            .settle_work_submission(&submission, outcome)
    }
}

pub(crate) fn pushed(pull_request: Result<u64, &'static str>) -> Result<WorkOutcome, WorkRefusal> {
    Ok(WorkOutcome {
        pushed: PushedChange {
            commit: COMMIT.into(),
            files: 2,
            ignored: 0,
        },
        pull_request,
    })
}

#[test]
fn a_request_runs_from_the_base_branch_and_ends_as_a_pull_request() {
    let mut working = Working::new();
    let id = working.ask("one");
    let row = working.row(&id);
    assert_eq!(row["state"], "queued");
    assert_eq!(row["requestedBy"]["deviceName"], "Ada");
    assert_eq!(row["source"], "dashboard");
    assert_eq!(row["instructions"], "Add it.\nTest it.");
    for private in ["requestId", "repository", "baseCommit"] {
        assert!(row.get(private).is_none());
    }
    let (run_id, plan) = working.start().remove(0);
    assert!(plan.headless);
    assert_eq!(plan.permission, "plan");
    let prompt = plan.launch.delivered_prompt().unwrap();
    assert!(prompt.contains(crate::runtime::playbook_evaluation::workspace::tests::FAKE_RULES));
    assert!(prompt.contains(r#""instructions":"Add it.\nTest it.""#));
    assert!(prompt.contains("Prefer small diffs."));
    let arguments = plan.launch.args().join(" ");
    assert!(arguments.contains("playbook_change_submit"));
    assert!(!arguments.contains("playbook_evaluation_complete"));
    working.run.register_as(
        &plan.session_id,
        AgentMcpRole::AgentWork {
            run_id: run_id.clone(),
        },
        TOKEN,
    );
    // Its workspace and its Session are its own, not leftovers.
    assert!(!working.run.runtime.release_ended_evaluation_workspaces());
    assert!(
        !working
            .run
            .runtime
            .obsolete_playbook_evaluator_sessions()
            .unwrap()
            .contains(&plan.session_id)
    );
    let container = working.run.runtime.run_container_of(TOKEN).unwrap();
    working.run.runtime.note_run_command(
        &container,
        &crate::RunCommandOutput {
            exit_code: Some(1),
            timed_out: false,
            output: String::new(),
            output_bytes_left_out: 0,
            commands_left: 1,
            seconds_left: 1,
        },
    );
    let row = working.row(&id);
    assert_eq!(row["state"], "working");
    assert_eq!(row["commands"]["failed"], 1);
    let branch = row["branch"].as_str().unwrap().to_owned();
    assert!(branch.starts_with("termloop/") && branch.ends_with("-add-page-one"));

    let submission = working
        .run
        .runtime
        .plan_work_submission(TOKEN, "Add the page")
        .unwrap();
    assert!(working.run.runtime.agent_work_may_push(&run_id));
    assert_eq!(submission.base_commit, HEAD_A);
    assert_eq!(submission.destination.branch, branch);
    // Being pushed right now: nothing takes that back.
    assert_eq!(working.cancel(&id)["refusal"], ALREADY_SUBMITTING);
    let answer = working
        .run
        .runtime
        .settle_work_submission(&submission, pushed(Ok(7)));
    assert_eq!(answer["status"], "pushed");
    assert_eq!(answer["submissionsLeft"], 0);
    let row = working.row(&id);
    assert_eq!(row["state"], "pushedAndOpened");
    assert_eq!(row["pullRequestNumber"], 7);
    assert_eq!(row["pushedCommit"], COMMIT);
    assert_eq!(row["summary"], "Add the page");
    assert_eq!(row["commands"]["ran"], 1);
    // The harness imported acme/widgets#7 already.
    assert_eq!(row["taskId"], "pr-task");
    let project = working.run.project.clone();
    let detail = working
        .run
        .runtime
        .handle(
            "agentRun.get",
            json!({"projectId": project, "kind": "work", "id": id}),
        )
        .unwrap();
    assert_eq!(detail["asked"], "Add it.\nTest it.");
    assert_eq!(detail["requestedBy"]["deviceName"], "Ada");
    assert_eq!(detail["run"]["taskId"], "pr-task");
    assert_eq!(detail["run"]["outcome"], "pullRequestOpened");
    assert_eq!(detail["commands"]["ran"], 1);
    assert!(working.run.runtime.run_container_of(TOKEN).is_err());
    assert_eq!(working.cancel(&id)["refusal"], ALREADY_OVER);
    assert_eq!(
        working.run.runtime.own_pull_requests(&working.run.project),
        [OwnPullRequest {
            repository: "acme/widgets".into(),
            number: 7,
            branch,
            commits: vec![COMMIT.into()],
        }]
    );
}

#[test]
fn asking_again_is_the_same_request_and_other_words_are_a_conflict() {
    let mut working = Working::new();
    let id = working.ask("one");
    assert_eq!(working.ask("one"), id);
    assert_eq!(working.list().len(), 1);
    let mut other = working.params("one");
    other["title"] = json!("Something else");
    assert!(matches!(
        working.run.runtime.start_agent_work(other, ada()),
        Err(CoreError::RevisionConflict)
    ));
    for (field, value) in [
        ("title", json!("two\nlines")),
        ("instructions", json!(" ")),
        ("instructions", json!("a".repeat(8_193))),
        ("source", json!("somewhere")),
    ] {
        let mut invalid = working.params("two");
        invalid[field] = value;
        assert!(matches!(
            working.run.runtime.start_agent_work(invalid, ada()),
            Err(CoreError::InvalidParams(_))
        ));
    }
    let mut elsewhere = working.params("two");
    elsewhere["projectId"] = json!("nowhere");
    assert!(matches!(
        working.run.runtime.start_agent_work(elsewhere, ada()),
        Err(CoreError::NotFound)
    ));
    assert_eq!(working.list().len(), 1);
}

#[test]
fn a_request_that_cannot_ever_run_is_refused_with_a_typed_reason() {
    let mut working = Working::new();
    for (field, value, refusal) in [
        ("baseBranch", "feature/7", BASE_BRANCH_NOT_TRACKED),
        ("teamAgentId", "pr-reviewer", TEAM_AGENT_CANNOT_WRITE),
        ("teamAgentId", "nobody", TEAM_AGENT_MISSING),
    ] {
        let mut params = working.params("one");
        params[field] = json!(value);
        let answer = working.run.runtime.start_agent_work(params, ada()).unwrap();
        assert_eq!(answer, json!({"accepted": false, "refusal": refusal}));
    }
    for index in 0..AGENT_WORK_OPEN_MAX {
        working.ask(&index.to_string());
    }
    let params = working.params("more");
    let answer = working.run.runtime.start_agent_work(params, ada()).unwrap();
    assert_eq!(answer["refusal"], TOO_MANY_OPEN);
}

#[test]
fn four_run_at_once_and_the_others_follow_in_order() {
    let mut working = Working::new();
    let ids = ["one", "two", "three", "four", "five", "six"].map(|request| working.ask(request));
    let started = working.start();
    assert_eq!(started.len(), 4);
    let states = |working: &Working| ids.clone().map(|id| working.row(&id)["state"].clone());
    let [w, q] = ["working", "queued"];
    assert_eq!(states(&working), [w, w, w, w, q, q]);
    assert_eq!(working.row(&ids[4])["waitReason"], PROJECT_LIMIT);
    let folders = working.run.runtime.work_folders().remove(0);
    assert_eq!(folders.waiting, 2);
    let places = folders.busy.iter().map(|place| {
        assert_eq!(place.step, None);
        (place.run.id.as_deref(), place.run.title.as_deref())
    });
    assert_eq!(
        places.collect::<Vec<_>>(),
        [
            (Some(ids[0].as_str()), Some("Add page one")),
            (Some(ids[1].as_str()), Some("Add page two")),
            (Some(ids[2].as_str()), Some("Add page three")),
            (Some(ids[3].as_str()), Some("Add page four")),
        ]
    );
    let now = termloop_platform::current_epoch_ms();
    assert!(working.run.runtime.next_agent_work_due_epoch_ms().unwrap() > now);
    assert!(working.start().is_empty());

    working.run.runtime.fail_agent_work_launch(&started[0].0);
    assert_eq!(working.row(&ids[0])["failure"], "agentCouldNotStart");
    // Its container is not removed yet, and still counts.
    assert!(working.start().is_empty());
    assert_eq!(working.row(&ids[4])["waitReason"], "evaluationCapacity");
    // Nor is its place.
    let folders = working.run.runtime.work_folders().remove(0);
    assert_eq!((folders.busy.len(), folders.waiting), (4, 2));
    working.sweep();
    assert_eq!(working.start().len(), 1);
    assert_eq!(states(&working), ["failed", w, w, w, w, q]);
}

#[test]
fn work_that_lacks_something_waits_with_a_typed_reason() {
    let mut working = Working::new();
    let id = working.ask("one");
    let mut now = termloop_platform::current_epoch_ms();
    let mut waits = |working: &mut Working, reason: &str| {
        now += WAIT_RETRY_MS * 2;
        assert!(working.pass(now).is_empty());
        let row = working.row(&id);
        assert_eq!(row["state"], "queued");
        assert_eq!(row["waitReason"], reason);
    };
    for (access, reason) in [
        (GitHubAppContentsAccess::NoApp, "githubAppMissing"),
        (
            GitHubAppContentsAccess::NotInstalled,
            "githubAppNotInstalled",
        ),
        (GitHubAppContentsAccess::Suspended, "githubAppSuspended"),
        (GitHubAppContentsAccess::ReadOnly, "githubAppContentsRead"),
    ] {
        *working.host.pushes.access.lock().unwrap() = access;
        waits(&mut working, reason);
    }
    *working.host.pushes.access.lock().unwrap() = GitHubAppContentsAccess::Write;
    *working.host.may_open.lock().unwrap() = false;
    waits(&mut working, GITHUB_APP_PULL_REQUESTS_READ);
    // GitHub is not asked again before the pause is over.
    *working.host.may_open.lock().unwrap() = true;
    assert!(working.start().is_empty());

    let root = working.run.root.clone();
    let engine = |cli| {
        Arc::new(ContainerRuntime::with_cli(
            ContainerProgram::Docker,
            &root,
            cli,
        ))
    };
    working
        .run
        .runtime
        .configure_run_containers(engine(FakeCli::new(|call| {
            if call[0] == "image" {
                Some(ContainerAnswer {
                    code: Some(1),
                    stderr: "Error: No such image: node:22".into(),
                    ..Default::default()
                })
            } else {
                exited(0, "")
            }
        })));
    waits(&mut working, "runImageMissing");
    let cli = working.run.cli.clone();
    working.run.runtime.configure_run_containers(engine(cli));

    let project = working.run.project.clone();
    working.run.save(ProjectRunEnvironment {
        enabled: false,
        ..configuration(&project)
    });
    waits(&mut working, "runEnvironmentMissing");
    working.run.enable();
    let writer = working.writer.clone();
    working.save_agent(Some(&writer), "read");
    waits(&mut working, TEAM_AGENT_CANNOT_WRITE);
    working.save_agent(Some(&writer), "write");
    working.run.runtime.agent_work.host = None;
    waits(&mut working, GITHUB_APP_MISSING);
    working.run.runtime.agent_work.host = Some(working.host.clone());
    assert_eq!(working.pass(now + WAIT_RETRY_MS * 4).len(), 1);
}

#[test]
fn waiting_work_starts_once_the_environment_was_set_up() {
    let mut working = Working::new();
    let project = working.run.project.clone();
    working.run.save(ProjectRunEnvironment {
        enabled: false,
        image: String::new(),
        ..configuration(&project)
    });
    let id = working.ask("one");
    assert!(working.start().is_empty());
    assert_eq!(working.row(&id)["waitReason"], "runEnvironmentMissing");
    let root = working.run.root.clone();
    set_up_project(&mut working.run.runtime, &root, &project);
    let later = termloop_platform::current_epoch_ms() + WAIT_RETRY_MS * 2;
    assert_eq!(working.pass(later).len(), 1);
    assert_eq!(working.row(&id)["state"], "working");
}

#[test]
fn a_taken_branch_fails_the_request_before_anything_is_built() {
    let mut working = Working::new();
    let id = working.ask("one");
    let branch = agent_work_branch(&id, "Add page one", AgentWorkSource::Dashboard);
    *working.host.default_branch.lock().unwrap() = branch.to_uppercase();
    assert!(working.start().is_empty());
    assert_eq!(working.row(&id)["state"], "failed");
    assert_eq!(working.row(&id)["failure"], "branchRefused");
    assert!(working.run.cli.calls_of("run").is_empty());
}

#[test]
fn cancelling_ends_a_request_in_every_state_and_frees_its_container() {
    let mut working = Working::new();
    let queued = working.ask("one");
    let conflict = working.run.runtime.cancel_agent_work(json!({
        "projectId": working.run.project, "id": queued, "expectedState": "working",
    }));
    assert!(matches!(conflict, Err(CoreError::RevisionConflict)));
    for _ in 0..2 {
        let answer = working.cancel(&queued);
        assert_eq!(answer["cancelled"], true);
        assert_eq!(answer["work"]["state"], "cancelled");
    }
    assert!(working.start().is_empty());

    // Cancelled while its container is being made: that is removed, and no
    // agent starts.
    let preparing = working.ask("two");
    let now = termloop_platform::current_epoch_ms();
    let (mut due, changed) = working.run.runtime.plan_due_agent_work(now);
    assert!(changed);
    assert_eq!(working.row(&preparing)["state"], "preparing");
    assert_eq!(working.cancel(&preparing)["cancelled"], true);
    let prepared = due.remove(0).prepare();
    assert!(working.run.runtime.settle_agent_work(prepared).is_none());
    assert_eq!(working.run.runtime.take_ended_run_containers().len(), 1);
    assert_eq!(working.row(&preparing)["state"], "cancelled");

    let id = working.ask("three");
    let run_id = working.started();
    assert_eq!(working.cancel(&id)["work"]["state"], "cancelled");
    assert!(working.run.runtime.run_container_of(TOKEN).is_err());
    assert!(!working.run.runtime.agent_work_may_push(&run_id));
    assert!(
        !working
            .run
            .runtime
            .obsolete_playbook_evaluator_sessions()
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        working
            .run
            .runtime
            .cancel_agent_work(json!({"projectId": "elsewhere", "id": id})),
        Err(CoreError::NotFound)
    ));
}

#[test]
fn a_run_says_how_it_ended() {
    let mut working = Working::new();
    let id = working.ask("nothing");
    let run_id = working.started();
    let now = termloop_platform::current_epoch_ms();
    assert!(!working.run.runtime.end_finished_agent_work(now));
    working.exit(&run_id);
    assert!(working.run.runtime.end_finished_agent_work(now));
    assert_eq!(working.row(&id)["state"], "nothingToSubmit");
    working.sweep();

    let refusal = |last| {
        Err(WorkRefusal::from(SubmissionFailure {
            reason: "Too large".into(),
            last,
        }))
    };
    let id = working.ask("refused");
    let run_id = working.started();
    assert_eq!(working.submit(refusal(false))["submissionsLeft"], 2);
    assert_eq!(working.row(&id)["state"], "working");
    working.exit(&run_id);
    working.run.runtime.end_finished_agent_work(now);
    let row = working.row(&id);
    assert_eq!(row["failure"], "submissionRefused");
    assert!(row["detail"].as_str().unwrap().ends_with("Too large"));
    working.sweep();

    let id = working.ask("unopened");
    working.started();
    let answer = working.submit(pushed(Err("GitHub refused to open the pull request")));
    assert_eq!(answer["status"], "pushed");
    let row = working.row(&id);
    assert_eq!(row["failure"], "pullRequestNotOpened");
    assert_eq!(row["pushedCommit"], COMMIT);
    working.sweep();

    let id = working.ask("changed");
    let run_id = working.started();
    let writer = working.writer.clone();
    working.save_agent(Some(&writer), "read");
    assert!(working.run.runtime.run_container_of(TOKEN).is_err());
    assert!(!working.run.runtime.agent_work_may_push(&run_id));
    working.run.runtime.end_finished_agent_work(now);
    assert_eq!(working.row(&id)["failure"], "settingsChanged");
    working.save_agent(Some(&writer), "write");
    working.sweep();

    let id = working.ask("slow");
    let run_id = working.started();
    let ends = working.run.runtime.agent_work.runs[&run_id]
        .container
        .ends_at_epoch_ms();
    working.run.runtime.end_finished_agent_work(ends);
    assert_eq!(working.row(&id)["failure"], "timedOut");
}

#[test]
fn a_fixer_and_a_work_run_cannot_act_for_each_other() {
    let mut working = Working::new();
    working.ask("one");
    working.started();
    assert!(
        working
            .run
            .runtime
            .plan_change_submission(TOKEN, "Fix")
            .is_err()
    );
    assert!(working.run.runtime.read_playbook_evaluation(TOKEN).is_err());
    let session = working
        .run
        .runtime
        .agent_work
        .runs
        .values()
        .next()
        .unwrap()
        .session_id
        .clone();
    working.run.runtime.mcp_authorizer.register(
        session,
        1,
        AgentMcpRole::AgentWork {
            run_id: "another".into(),
        },
        "moved".into(),
    );
    assert!(matches!(
        working.run.runtime.plan_work_submission("moved", "Add"),
        Err(CoreError::ChangeSubmissionRefused(
            ChangeSubmissionRefusal::NotAvailable
        ))
    ));
}

#[test]
fn whoever_wrote_a_pull_request_never_judges_it() {
    let mut working = Working::new();
    working.ask("one");
    working.started();
    working.submit(pushed(Ok(7)));
    working.sweep();
    let writer = working.writer.clone();
    assert!(
        working
            .run
            .runtime
            .wrote_pull_request_of(&writer, "pr-task")
    );
    assert!(
        !working
            .run
            .runtime
            .wrote_pull_request_of("pr-reviewer", "pr-task")
    );
    // An admin takes the permission away and lets the agent decide the steps.
    working.save_agent(Some(&writer), "read");
    let runtime = &mut working.run.runtime;
    let mut playbook = runtime
        .store
        .playbook_for_project(&working.run.project)
        .unwrap()
        .clone();
    playbook.revision += 1;
    for milestone in &mut playbook.milestones {
        milestone.team_agent_id = Some(writer.clone());
    }
    let revision = runtime.state_revision();
    runtime
        .store
        .set_playbook_configuration(&runtime.write_authority, playbook, revision)
        .unwrap();
    let claim = working.run.claim("check");
    let prepared = crate::runtime::playbook_evaluation::workspace::tests::prepare(
        &mut working.run.runtime,
        &claim,
    );
    working
        .run
        .runtime
        .settle_evaluation_workspace(&claim, prepared)
        .unwrap();
    let launch = working
        .run
        .runtime
        .plan_playbook_evaluation(&claim)
        .unwrap();
    let (PlaybookEvaluationLaunch::Delegated(answer) | PlaybookEvaluationLaunch::Skipped(answer)) =
        launch
    else {
        panic!("the author must not judge");
    };
    assert_eq!(answer["evaluation"]["reason"], TEAM_AGENT_UNAVAILABLE);
}
