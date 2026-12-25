use serde_json::json;
use termloop_domain::{PlaybookCriterionCheck, PlaybookCriterionStatus};

use super::submission::tests::FakeHost;
use super::*;
use crate::companion_integrations::playbook_runtime::tests::{
    HEAD_A, HEAD_B, refresh_pull_request_seven,
};
use crate::runtime::agent_run_activity::watch::tests::Watching;
use crate::runtime::playbook_evaluation::run_commands::tests::{Run, configuration};
use crate::session_launch::{PlannedEvaluator, planned_evaluator};

mod commands;
mod exits;
mod pushed_head;

const JUDGE: &str = "judge-token";
const FIXER: &str = "fixer-token";

struct Fixing {
    run: Run,
    host: Arc<FakeHost>,
    checks: u32,
}

impl Fixing {
    /// A pull request at `HEAD_A` whose steps are decided by a read agent and
    /// fixed by a write agent, on a server where everything a fixer needs is
    /// there.
    fn new() -> Self {
        let mut run = Run::new("read");
        run.enable();
        let library = run.runtime.handle("teamAgent.list", json!({})).unwrap();
        run.runtime
            .handle(
                "teamAgent.create",
                json!({
                    "name": "Fixer",
                    "description": "Fixes",
                    "instructions": "Prefer the smallest diff.",
                    "provider": "claude",
                    "permission": "write",
                    "expectedRevision": library["revision"],
                }),
            )
            .unwrap();
        let library = run.runtime.handle("teamAgent.list", json!({})).unwrap();
        let fixer = library["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|agent| agent["name"] == "Fixer")
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let host = FakeHost::new(&run.root, HEAD_A);
        run.runtime.playbook_fixer.host = Some(host.clone());
        let mut fixing = Self {
            run,
            host,
            checks: 0,
        };
        fixing.name_fixer(Some(fixer));
        fixing
    }

    fn name_fixer(&mut self, fixer: Option<String>) {
        let runtime = &mut self.run.runtime;
        let mut playbook = runtime
            .store
            .playbook_for_project(&self.run.project)
            .unwrap()
            .clone();
        playbook.revision += 1;
        for milestone in &mut playbook.milestones {
            milestone.fixer_team_agent_id = fixer.clone();
        }
        let revision = runtime.state_revision();
        runtime
            .store
            .set_playbook_configuration(&runtime.write_authority, playbook, revision)
            .unwrap();
    }

    /// The step's own agent judges the pull request's head.
    fn judge(&mut self, verdict: PlaybookStepVerdict) {
        self.sweep();
        let task = "pr-task".to_owned();
        // An unchanged commit is judged again only when something is new.
        self.run
            .runtime
            .forget_answered_steps(std::slice::from_ref(&task));
        let routines = self.run.runtime.store.tracker_configurations().to_vec();
        for routine in routines {
            self.run
                .runtime
                .release_step_retry_floor(&routine.id, &task);
        }
        let now = termloop_platform::current_epoch_ms();
        self.run.runtime.nudge_playbook_steps_after(&[task], now, 0);
        self.checks += 1;
        let check = format!("check-{}", self.checks);
        let claim = self.run.claim(&check);
        let plan = self.run.plan(&claim);
        let token = format!("{JUDGE}-{}", self.checks);
        self.run.register(&plan.session_id, &check, &token);
        self.run.runtime.read_playbook_evaluation(&token).unwrap();
        self.run
            .runtime
            .complete_playbook_evaluation(
                &token,
                &check,
                verdict,
                "Login accepts an empty password".into(),
                vec![
                    PlaybookCriterionCheck {
                        criterion: "Builds".into(),
                        status: PlaybookCriterionStatus::Met,
                        evidence: "exit 0".into(),
                    },
                    PlaybookCriterionCheck {
                        criterion: "Tests pass".into(),
                        status: PlaybookCriterionStatus::Unmet,
                        evidence: "2 failed".into(),
                    },
                ],
                None,
                Some(json!({"kind": "other"})),
                None,
                None,
            )
            .unwrap();
        self.run
            .runtime
            .store
            .mark_session_exited(&self.run.runtime.write_authority, &plan.session_id)
            .unwrap();
        self.run.runtime.release_ended_evaluation_workspaces();
    }

    /// Frees what ended runs held, as the server does.
    fn sweep(&mut self) {
        let runtime = &mut self.run.runtime;
        runtime.release_ended_evaluation_workspaces();
        for ended in runtime.take_ended_run_containers() {
            runtime.settle_ended_run_container(ended, true);
        }
    }

    fn move_head(&mut self, head: &str, at: u64) {
        let now = termloop_platform::current_epoch_ms();
        refresh_pull_request_seven(&mut self.run.runtime, &self.run.root, Some(head), at, now);
        self.host.live.lock().unwrap().head_commit = head.into();
    }

    fn preparation(&mut self) -> Option<FixerPreparation> {
        let now = termloop_platform::current_epoch_ms();
        self.run.runtime.plan_next_fixer(now)
    }

    fn start(&mut self) -> (String, PlannedEvaluator) {
        let prepared = self.preparation().expect("a fixer is due").prepare();
        let (run_id, plan) = self
            .run
            .runtime
            .settle_fixer(prepared)
            .unwrap()
            .unwrap_or_else(|| panic!("the fixer starts, not {:?}", self.view()));
        (run_id, planned_evaluator(&plan))
    }

    fn started(&mut self) -> String {
        let (run_id, plan) = self.start();
        self.run.register_as(
            &plan.session_id,
            AgentMcpRole::PlaybookFixer {
                run_id: run_id.clone(),
            },
            FIXER,
        );
        run_id
    }

    fn view(&self) -> Value {
        self.run
            .runtime
            .playbook_runtime(json!({"projectId": self.run.project}))
            .unwrap()
    }

    fn wait_reason(&self) -> Value {
        self.view()["fixerWaits"][0]["reason"].clone()
    }

    /// The reason a due request waits after one try.
    fn waits_after_a_try(&mut self) -> Value {
        self.run.runtime.retry_waiting_fixers(|_| true);
        if let Some(preparation) = self.preparation() {
            let settled = self.run.runtime.settle_fixer(preparation.prepare());
            assert!(settled.unwrap().is_none());
        }
        assert!(self.run.runtime.store.playbook_fixer_runs().is_empty());
        self.wait_reason()
    }

    fn failure(last: bool) -> SubmissionFailure {
        SubmissionFailure {
            reason: "Too large".into(),
            last,
        }
    }
}

#[test]
fn a_blocked_verdict_starts_one_run_with_the_judges_finding() {
    let mut fixing = Fixing::new();
    fixing.run.runtime.keep_run_history(true);
    fixing.judge(PlaybookStepVerdict::Blocked);
    assert_eq!(fixing.view()["fixerWaits"][0]["headCommit"], HEAD_A);
    let (run_id, plan) = fixing.start();
    assert!(plan.headless);
    assert_eq!(plan.permission, "plan");
    let prompt = plan.launch.delivered_prompt().unwrap();
    assert!(prompt.contains(crate::runtime::playbook_evaluation::workspace::tests::FAKE_RULES));
    assert!(prompt.contains(r#""evidence":"Login accepts an empty password""#));
    assert!(prompt.contains("Tests pass") && !prompt.contains("Builds"));
    assert!(prompt.contains("Prefer the smallest diff."));
    assert!(prompt.contains(".github/**"));
    let arguments = plan.launch.args().join(" ");
    assert!(arguments.contains("playbook_change_submit"));
    assert!(!arguments.contains("playbook_evaluation_complete"));
    let view = fixing.view();
    assert!(view.get("fixerWaits").is_none());
    assert_eq!(view["fixerRuns"][0]["id"], run_id);
    assert_eq!(view["fixerRuns"][0]["outcome"], "inProgress");
    assert_eq!(view["fixerRuns"][0]["attempt"], 1);
    // Its workspace and its Session are its own, not leftovers.
    assert!(!fixing.run.runtime.release_ended_evaluation_workspaces());
    fixing.run.register_as(
        &plan.session_id,
        AgentMcpRole::PlaybookFixer {
            run_id: run_id.clone(),
        },
        FIXER,
    );
    let swept = fixing
        .run
        .runtime
        .obsolete_playbook_evaluator_sessions()
        .unwrap();
    assert!(!swept.contains(&plan.session_id));
    let project = fixing.run.project.clone();
    let detail = fixing
        .run
        .runtime
        .handle(
            "agentRun.get",
            json!({"projectId": project, "kind": "fix", "id": run_id}),
        )
        .unwrap();
    assert_eq!(detail["asked"], "Login accepts an empty password");
    assert_eq!(detail["commit"], HEAD_A);
    assert_eq!(detail["run"]["result"], "running");
    assert_eq!(detail["run"]["provider"], "claude");
    assert_eq!(detail["run"]["pullRequestNumber"], 7);
    // The commit gets no second run.
    fixing.judge(PlaybookStepVerdict::Blocked);
    assert!(fixing.preparation().is_none());
    assert!(fixing.view().get("fixerWaits").is_none());
}

#[test]
fn a_stored_github_token_reaches_no_agent_and_no_container() {
    use termloop_providers::github_app_test_support::{
        FakeGitHubAppApi, TEST_ACCESS_TOKEN, answer_to_ada,
    };
    let mut fixing = Fixing::new();
    let app =
        termloop_providers::GitHubAppConnection::with_api(FakeGitHubAppApi::new(answer_to_ada));
    let github = termloop_providers::GitHubClient::new(fixing.run.root.join("processes"));
    fixing.run.runtime.github_client = Some(github.with_app(app));
    let state = fixing.run.root.join("token-state");
    std::fs::create_dir_all(&state).unwrap();
    fixing.run.runtime.configure_github_tokens(&state).unwrap();
    let params = json!({ "repository": "acme/widgets", "token": TEST_ACCESS_TOKEN });
    fixing
        .run
        .runtime
        .plan_github_token_addition(params)
        .unwrap()
        .execute()
        .unwrap();

    fixing.judge(PlaybookStepVerdict::Blocked);
    let (_, plan) = fixing.start();
    let environment = plan
        .launch
        .environment()
        .entries()
        .map(|(key, value)| format!("{key:?}={value:?}"))
        .collect::<Vec<_>>();
    let calls = fixing.run.cli.calls.lock().unwrap().clone();
    assert!(!calls.is_empty());
    for given in environment
        .iter()
        .chain(plan.launch.args())
        .chain(calls.iter().flatten())
    {
        assert!(!given.contains(TEST_ACCESS_TOKEN), "{given}");
    }
    assert!(
        !plan
            .launch
            .delivered_prompt()
            .unwrap()
            .contains(TEST_ACCESS_TOKEN)
    );
}

#[test]
fn only_a_blocked_verdict_of_a_step_with_a_fixer_asks_for_one() {
    let mut fixing = Fixing::new();
    fixing.judge(PlaybookStepVerdict::Waiting);
    assert!(fixing.preparation().is_none());
    fixing.name_fixer(None);
    fixing.judge(PlaybookStepVerdict::Blocked);
    assert!(fixing.preparation().is_none());
    // A request is dropped once the head moved.
    let mut fixing = Fixing::new();
    fixing.judge(PlaybookStepVerdict::Blocked);
    fixing.move_head(HEAD_B, 2_000);
    assert!(fixing.preparation().is_none());
    assert!(fixing.view().get("fixerWaits").is_none());
}

#[test]
fn a_fixer_that_lacks_something_waits_with_a_typed_reason_and_spends_nothing() {
    let mut fixing = Fixing::new();
    fixing.judge(PlaybookStepVerdict::Blocked);
    for (access, reason) in [
        (GitHubAppContentsAccess::NoApp, GITHUB_APP_MISSING),
        (
            GitHubAppContentsAccess::NotInstalled,
            GITHUB_APP_NOT_INSTALLED,
        ),
        (GitHubAppContentsAccess::Suspended, GITHUB_APP_SUSPENDED),
        (GitHubAppContentsAccess::ReadOnly, GITHUB_APP_CONTENTS_READ),
    ] {
        *fixing.host.access.lock().unwrap() = access;
        assert_eq!(fixing.waits_after_a_try(), reason);
    }
    // It does not spin: nothing is due until the pause is over.
    assert!(fixing.preparation().is_none());
    assert!(
        fixing.run.runtime.next_fixer_due_epoch_ms().unwrap()
            > termloop_platform::current_epoch_ms()
    );
    *fixing.host.access.lock().unwrap() = GitHubAppContentsAccess::Write;
    for (failure, reason) in [
        (GitHubAppFailure::TokenRejected, GITHUB_TOKEN_REJECTED),
        (GitHubAppFailure::TokenRefused, GITHUB_TOKEN_CONTENTS_READ),
    ] {
        *fixing.host.token_failure.lock().unwrap() = Some(failure);
        assert_eq!(fixing.waits_after_a_try(), reason);
    }
    *fixing.host.token_failure.lock().unwrap() = None;
    fixing.host.live.lock().unwrap().open = false;
    assert_eq!(fixing.waits_after_a_try(), PULL_REQUEST_REFUSED);
    fixing.host.live.lock().unwrap().open = true;

    // No client is composed, so there is no App to ask.
    fixing.run.runtime.playbook_fixer.host = None;
    assert_eq!(fixing.waits_after_a_try(), GITHUB_APP_MISSING);
    fixing.run.runtime.playbook_fixer.host = Some(fixing.host.clone());

    // An agent that changes code never falls back to reading.
    let project = fixing.run.project.clone();
    fixing.run.save(termloop_domain::ProjectRunEnvironment {
        enabled: false,
        ..configuration(&project)
    });
    assert_eq!(fixing.waits_after_a_try(), "runEnvironmentMissing");
    fixing.run.enable();

    let reviewer = Some("pr-reviewer".to_owned());
    let mut playbook = fixing
        .run
        .runtime
        .store
        .playbook_for_project(&fixing.run.project)
        .unwrap()
        .clone();
    let fixer = playbook.milestones[0].fixer_team_agent_id.clone();
    playbook.revision += 1;
    for milestone in &mut playbook.milestones {
        milestone.team_agent_id = None;
        milestone.fixer_team_agent_id = reviewer.clone();
    }
    let revision = fixing.run.runtime.state_revision();
    fixing
        .run
        .runtime
        .store
        .set_playbook_configuration(&fixing.run.runtime.write_authority, playbook, revision)
        .unwrap();
    assert_eq!(fixing.waits_after_a_try(), FIXER_CANNOT_WRITE);
    fixing.name_fixer(fixer);

    fixing.run.runtime.retry_waiting_fixers(|_| true);
    fixing.started();
    assert_eq!(fixing.run.runtime.store.playbook_fixer_runs().len(), 1);
}

#[test]
fn the_budget_is_spent_when_a_run_starts_and_then_a_person_is_needed() {
    let mut fixing = Fixing::new();
    fixing.judge(PlaybookStepVerdict::Blocked);
    let first = fixing.started();
    fixing.run.runtime.fail_fixer_launch(&first);
    let heads = [HEAD_B.to_owned(), "c".repeat(40)];
    fixing.move_head(&heads[0], 2_000);
    fixing.judge(PlaybookStepVerdict::Blocked);
    let (second, _) = fixing.start();
    fixing.run.runtime.fail_fixer_launch(&second);
    let runs = fixing.view()["fixerRuns"].clone();
    assert_eq!(runs.as_array().unwrap().len(), 2);
    assert_eq!(runs[0]["attempt"], 2);
    assert_eq!(runs[0]["outcome"], "nothingPushed");
    fixing.move_head(&heads[1], 3_000);
    fixing.judge(PlaybookStepVerdict::Blocked);
    assert!(fixing.preparation().is_none());
    assert!(fixing.view().get("fixerWaits").is_none());
}

#[test]
fn only_the_runs_own_session_may_submit_for_it() {
    let mut fixing = Fixing::new();
    fixing.judge(PlaybookStepVerdict::Blocked);
    let run_id = fixing.started();
    let refused = |fixing: &mut Fixing, token: &str| {
        matches!(
            fixing.run.runtime.plan_change_submission(token, "Fix it"),
            Err(CoreError::ChangeSubmissionRefused(
                ChangeSubmissionRefusal::NotAvailable
            ))
        )
    };
    // The judge, nobody, another Session under this run's id, and this
    // Session under another run's.
    assert!(refused(&mut fixing, "judge-token-1"));
    assert!(refused(&mut fixing, "unknown"));
    fixing.run.register_as(
        "other-session",
        AgentMcpRole::PlaybookFixer {
            run_id: run_id.clone(),
        },
        "other",
    );
    assert!(refused(&mut fixing, "other"));
    assert!(fixing.run.runtime.run_container_of("other").is_err());
    let session = fixing.run.runtime.playbook_fixer.runs[&run_id]
        .session_id
        .clone();
    fixing.run.runtime.mcp_authorizer.register(
        session.clone(),
        1,
        AgentMcpRole::PlaybookFixer {
            run_id: "another-run".into(),
        },
        "moved".into(),
    );
    assert!(refused(&mut fixing, "moved"));
    fixing.run.runtime.mcp_authorizer.register(
        session,
        1,
        AgentMcpRole::PlaybookFixer {
            run_id: run_id.clone(),
        },
        FIXER.into(),
    );
    // The fixer can run commands, and neither read nor answer the step.
    assert!(fixing.run.runtime.run_container_of(FIXER).is_ok());
    assert!(fixing.run.runtime.read_playbook_evaluation(FIXER).is_err());
    assert!(matches!(
        fixing.run.runtime.plan_change_submission(FIXER, " \n"),
        Err(CoreError::ChangeSubmissionRefused(
            ChangeSubmissionRefusal::Summary
        ))
    ));
    let submission = fixing
        .run
        .runtime
        .plan_change_submission(FIXER, "Fix it")
        .unwrap();
    assert_eq!(submission.run_id(), run_id);
    assert_eq!(submission.destination.head, HEAD_A);
    assert!(
        submission
            .protected_paths
            .contains(&".github/**".to_owned())
    );
    assert!(matches!(
        fixing.run.runtime.plan_change_submission(FIXER, "Again"),
        Err(CoreError::ChangeSubmissionRefused(
            ChangeSubmissionRefusal::Busy
        ))
    ));
    assert!(fixing.run.runtime.fixer_may_push(&run_id, "feature/7"));
    assert!(!fixing.run.runtime.fixer_may_push(&run_id, "MAIN"));
    assert!(!fixing.run.runtime.fixer_may_push("another", "feature/7"));
}

#[test]
fn a_submission_ends_its_run_with_a_push_or_after_its_last_refusal() {
    let mut fixing = Fixing::new();
    fixing.judge(PlaybookStepVerdict::Blocked);
    fixing.started();
    for left in (0..FIXER_SUBMISSIONS_MAX).rev() {
        let submission = fixing
            .run
            .runtime
            .plan_change_submission(FIXER, "Fix it")
            .unwrap();
        let answer = fixing
            .run
            .runtime
            .settle_change_submission(&submission, Err(Fixing::failure(false)));
        assert_eq!(answer["status"], "refused");
        assert_eq!(answer["reason"], "Too large");
        assert_eq!(answer["submissionsLeft"], left);
    }
    assert!(
        fixing
            .run
            .runtime
            .plan_change_submission(FIXER, "Fix it")
            .is_err()
    );
    assert_eq!(fixing.view()["fixerRuns"][0]["reason"], "Too large");
    assert!(fixing.run.runtime.playbook_fixer.runs.is_empty());

    let mut fixing = Fixing::new();
    fixing.judge(PlaybookStepVerdict::Blocked);
    fixing.started();
    let submission = fixing
        .run
        .runtime
        .plan_change_submission(FIXER, "Fix\nit")
        .unwrap();
    let answer = fixing.run.runtime.settle_change_submission(
        &submission,
        Ok(PushedChange {
            commit: HEAD_B.into(),
            files: 1,
            ignored: 0,
        }),
    );
    assert_eq!(answer["status"], "pushed");
    let run = fixing.view()["fixerRuns"][0].clone();
    assert_eq!(run["outcome"], "pushed");
    assert_eq!(run["pushedCommit"], HEAD_B);
    assert_eq!(run["summary"], "Fix it");
    // A push is no pass: the step stays blocked until it is judged again.
    assert!(
        fixing
            .run
            .runtime
            .store
            .playbook_step_progress()
            .iter()
            .any(|answer| answer.verdict == PlaybookStepVerdict::Blocked)
    );
}

#[test]
fn a_run_ends_with_its_agent_its_time_or_its_step_but_never_during_a_submission() {
    let now = termloop_platform::current_epoch_ms;
    let mut fixing = Fixing::new();
    fixing.judge(PlaybookStepVerdict::Blocked);
    let run_id = fixing.started();
    assert!(!fixing.run.runtime.end_finished_fixer_runs(now()));
    let submission = fixing
        .run
        .runtime
        .plan_change_submission(FIXER, "Fix it")
        .unwrap();
    // An admin takes the environment away: nothing is pushed any more.
    let mut environment = fixing.run.runtime.store.project_run_environments()[0].clone();
    environment.enabled = false;
    let revision = fixing.run.runtime.state_revision();
    fixing
        .run
        .runtime
        .handle(
            "project.runEnvironmentSet",
            json!({"expectedRevision": revision, "configuration": environment}),
        )
        .unwrap();
    assert!(!fixing.run.runtime.fixer_may_push(&run_id, "feature/7"));
    assert!(!fixing.run.runtime.end_finished_fixer_runs(now()));
    fixing
        .run
        .runtime
        .settle_change_submission(&submission, Err(Fixing::failure(false)));
    assert!(fixing.run.runtime.end_finished_fixer_runs(now()));
    let reason = fixing.view()["fixerRuns"][0]["reason"].clone();
    let reason = reason.as_str().unwrap();
    assert!(reason.contains("changed before") && reason.contains("Too large"));

    let mut fixing = Fixing::new();
    fixing.judge(PlaybookStepVerdict::Blocked);
    let run_id = fixing.started();
    let session = fixing.run.runtime.playbook_fixer.runs[&run_id]
        .session_id
        .clone();
    fixing
        .run
        .runtime
        .store
        .mark_session_exited(&fixing.run.runtime.write_authority, &session)
        .unwrap();
    assert!(fixing.run.runtime.end_finished_fixer_runs(now()));
    assert!(fixing.run.runtime.release_ended_evaluation_workspaces());
    assert!(
        fixing
            .run
            .runtime
            .obsolete_playbook_evaluator_sessions()
            .unwrap()
            .contains(&session)
    );

    let mut fixing = Fixing::new();
    fixing.judge(PlaybookStepVerdict::Blocked);
    let run_id = fixing.started();
    let mut watching = Watching::default();
    watching.hears(
        &mut fixing.run.runtime,
        &run_id,
        "The test needs a database.",
    );
    assert!(
        fixing
            .run
            .runtime
            .end_finished_fixer_runs(now() + 24 * 3_600_000)
    );
    assert!(watching.looks(&mut fixing.run.runtime));
    let said = fixing.view()["fixerRuns"][0]["summary"].clone();
    assert_eq!(said, "The test needs a database.");
    assert!(
        fixing.view()["fixerRuns"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("out of time")
    );
}

#[test]
fn a_fixer_over_its_disk_budget_ends_with_the_reason() {
    let mut fixing = Fixing::new();
    fixing.judge(PlaybookStepVerdict::Blocked);
    let run_id = fixing.started();
    let runtime = &mut fixing.run.runtime;
    let container = runtime.run_container_of(FIXER).unwrap();
    runtime.end_run_over_disk_limit(FIXER);
    assert!(runtime.playbook_fixer.runs.contains_key(&run_id));
    container.go_over_disk_budget();
    runtime.end_run_over_disk_limit(FIXER);
    assert!(runtime.playbook_fixer.runs.is_empty());
    let record = runtime.store.playbook_fixer_runs()[0].clone();
    assert_eq!(record.outcome, PlaybookFixerOutcome::NothingPushed);
    assert!(record.reason.unwrap().contains("more disk"));
    assert!(runtime.run_container_of(FIXER).is_err());
}

#[test]
fn no_fixer_starts_for_a_developer_who_is_off() {
    use crate::task_source::developers::tests::{AUTHOR, only_the_author, switch};
    let now = termloop_platform::current_epoch_ms;
    let mut fixing = Fixing::new();
    let root = fixing.run.root.clone();
    only_the_author(&mut fixing.run.runtime, &root, 50);
    fixing.judge(PlaybookStepVerdict::Blocked);
    // Turned off while its workspace is prepared.
    let prepared = fixing.preparation().expect("a fixer is due").prepare();
    switch(&mut fixing.run.runtime, AUTHOR, false, now());
    let settled = fixing.run.runtime.settle_fixer(prepared).unwrap();
    assert!(settled.is_none());
    assert!(fixing.preparation().is_none());
    assert!(fixing.run.runtime.store.playbook_fixer_runs().is_empty());
    // On again, the blocked step is judged anew and then fixed.
    switch(&mut fixing.run.runtime, AUTHOR, true, 70);
    fixing.judge(PlaybookStepVerdict::Blocked);
    switch(&mut fixing.run.runtime, AUTHOR, false, now());
    assert!(fixing.preparation().is_none());
    switch(&mut fixing.run.runtime, AUTHOR, true, 80);
    fixing.judge(PlaybookStepVerdict::Blocked);
    fixing.start();
}

#[test]
fn a_judge_does_not_start_for_a_developer_turned_off_after_the_claim() {
    use crate::session_launch::PlaybookEvaluationLaunch;
    use crate::task_source::developers::tests::{AUTHOR, only_the_author, switch};
    let now = termloop_platform::current_epoch_ms();
    let mut fixing = Fixing::new();
    let root = fixing.run.root.clone();
    only_the_author(&mut fixing.run.runtime, &root, 50);
    let mut claim = fixing.run.claim("check-1");
    switch(&mut fixing.run.runtime, AUTHOR, false, now);
    assert!(matches!(
        fixing.run.runtime.plan_playbook_evaluation(&claim).unwrap(),
        PlaybookEvaluationLaunch::Skipped(_)
    ));
    switch(&mut fixing.run.runtime, AUTHOR, true, 60);
    claim = fixing.run.claim("check-2");
    switch(&mut fixing.run.runtime, AUTHOR, false, now + 1);
    let compares = fixing.run.runtime.ask_change_comparison(&mut claim);
    assert!(!compares.unwrap());
    assert_eq!(claim.result["status"], "idle");
}

#[test]
fn a_judge_that_runs_finishes_after_its_developer_was_turned_off() {
    use crate::task_source::developers::tests::{AUTHOR, only_the_author, switch};
    let mut fixing = Fixing::new();
    let root = fixing.run.root.clone();
    only_the_author(&mut fixing.run.runtime, &root, 50);
    let claim = fixing.run.claim("check-1");
    let plan = fixing.run.plan(&claim);
    fixing.run.register(&plan.session_id, "check-1", JUDGE);
    let runtime = &mut fixing.run.runtime;
    switch(
        runtime,
        AUTHOR,
        false,
        termloop_platform::current_epoch_ms(),
    );
    assert!(
        runtime
            .obsolete_playbook_evaluator_sessions()
            .unwrap()
            .is_empty()
    );
    runtime.read_playbook_evaluation(JUDGE).unwrap();
}
