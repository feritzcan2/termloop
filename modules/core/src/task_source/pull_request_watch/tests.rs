use std::sync::Mutex;

use serde_json::{Value, json};
use termloop_domain::PlaybookStepVerdict::Passed;
use termloop_domain::{PlaybookEvaluationOutcome, PlaybookEvaluationRecord, PlaybookPosition};
use termloop_providers::{ProviderFailure, ReviewFeedbackKind};

use super::super::{TaskSourceRefreshOutcome, TaskSourceRefreshRequest};
use super::*;
use crate::companion_integrations::playbook_runtime::StewardStepVerdict;
use crate::companion_integrations::playbook_runtime::exit_tests::{Walk, step};
use crate::companion_integrations::playbook_runtime::tests::{HEAD_A, HEAD_B, pull_request_seven};
use crate::companion_integrations::playbook_templates::{
    PlaybookTemplate, build_playbook_template,
};
use crate::companion_integrations::tracker_runtime::TrackerCheckCapability;
use crate::runtime::playbook_evaluation::review_feedback::WatchedRunRead;
use crate::runtime::playbook_evaluation::review_feedback::tests::{
    FakeWatch, failed, feedback, healthy,
};

const HEALTHY: PlaybookPosition = PlaybookPosition::At(0);
const MERGED: PlaybookPosition = PlaybookPosition::At(1);

/// healthy (watched) -> merged, with pull request 7 standing at `merged`.
struct Watch {
    walk: Walk,
    source: FakeWatch,
}

impl Watch {
    fn new() -> Self {
        let mut watch = Self::over(Walk::new(json!([
            step("healthy", json!({"keepWatching": true})),
            step("merged", json!({})),
        ])));
        watch.walk.answer(Passed);
        assert_eq!(watch.walk.position(), MERGED);
        watch
    }

    fn over(walk: Walk) -> Self {
        Self {
            walk,
            source: FakeWatch {
                pull_requests: Mutex::new(vec![healthy(HEAD_A)]),
                ..FakeWatch::default()
            },
        }
    }

    fn read(&self, change: impl FnOnce(&mut WatchedPullRequest)) {
        change(&mut self.source.pull_requests.lock().unwrap()[0]);
    }

    /// A moment after everything that happened so far.
    fn later(&self) -> u64 {
        self.walk.now + 1_000
    }

    fn refresh(&mut self) {
        self.refresh_listing(true);
    }

    /// One refresh of the source, whose listing holds pull request 7 when
    /// `open`.
    fn refresh_listing(&mut self, open: bool) {
        self.walk.now += 10_000;
        let now = self.walk.now;
        let runtime = &mut self.walk.runtime;
        let generation = runtime
            .task_source_view_by_id("pr-source")
            .unwrap()
            .configuration
            .generation;
        let plan = runtime
            .prepare_task_source_refresh("pr-source", generation, now)
            .unwrap();
        let TaskSourceRefreshRequest::PullRequests(request) = &plan.request else {
            panic!("a pull-request source");
        };
        let mut observation = pull_request_seven(&self.walk.root, Some(HEAD_A), 1_007);
        if !open {
            observation.candidates.clear();
        }
        observation.watched = observe_watched(
            &self.source,
            &GitHubRepository::from_slug("acme/widgets").unwrap(),
            &request.watched,
            |_| open,
            0,
        )
        .map(|observation| PullRequestWatchObservation {
            read_at_epoch_ms: now,
            ..observation
        });
        runtime
            .apply_task_source_refresh(
                plan,
                TaskSourceRefreshOutcome::Observed(Box::new(observation)),
                now,
            )
            .unwrap();
    }

    /// The watched step is due again and nobody judged it yet.
    fn at_the_watched_step() -> Self {
        let mut watch = Self::new();
        watch.walk.move_by_hand(0);
        assert_eq!(watch.walk.position(), HEALTHY);
        watch
    }

    /// Claims the watched step for an evaluator that is told what GitHub says
    /// now, or that it did not answer.
    fn start_run(&mut self, answers: bool) -> TrackerCheckCapability {
        self.walk.now += 86_400_000;
        let now = self.walk.now;
        let runtime = &mut self.walk.runtime;
        let run = format!("run-{now}");
        let claim = runtime
            .claim_next_playbook_step_or_idle(&self.walk.project, run.clone(), now)
            .unwrap();
        let pull_request = self.source.pull_requests.lock().unwrap()[0].clone();
        runtime
            .note_watched_run(
                "pr-task",
                "healthy".into(),
                &run,
                &WatchedRunRead {
                    read_at_epoch_ms: now,
                    pull_request: answers.then_some(pull_request),
                    feedback: termloop_invocation::PlaybookReviewFeedback::Unavailable,
                },
                HEAD_A,
            )
            .unwrap();
        let record = PlaybookEvaluationRecord {
            id: run,
            project_id: self.walk.project.clone(),
            task_id: "pr-task".into(),
            task_title: "Task".into(),
            milestone_id: "healthy".into(),
            milestone_title: "healthy step".into(),
            source_session_id: None,
            source_name: None,
            session_id: "evaluator".into(),
            agent_id: "claude".into(),
            model: "opus".into(),
            permission: "plan".into(),
            started_at_epoch_ms: now,
            finished_at_epoch_ms: None,
            outcome: PlaybookEvaluationOutcome::InProgress,
            evidence: String::new(),
            agent_report: None,
            criteria: vec![],
            pull_request_number: None,
            rewound_to: None,
            steward_wake: None,
            exit_taken: None,
            commands: None,
            reading_only: false,
            trial: false,
            team_agent_id: None,
        };
        runtime
            .store
            .start_playbook_evaluation(&runtime.write_authority, record)
            .unwrap();
        claim.capability.unwrap()
    }

    fn say_yes(&mut self, run: &TrackerCheckCapability) {
        self.walk.now += 1_000;
        self.walk
            .runtime
            .report_steward_step_verdicts(
                run,
                vec![StewardStepVerdict {
                    task_id: "pr-task".into(),
                    verdict: Passed,
                    evidence: "Healthy.".into(),
                    due_in_seconds: None,
                    waiting_on: None,
                }],
                format!("report-{}", self.walk.now),
                self.walk.now,
            )
            .unwrap();
        assert_eq!(self.walk.position(), MERGED);
    }

    fn reopen(&mut self) {
        self.walk.runtime = CoreRuntime::open(
            self.walk.root.join("state.json"),
            termloop_terminal::TerminalService::default(),
            2,
        )
        .unwrap();
    }

    fn last_exit(&self) -> Value {
        self.walk.view()["taskRoutes"][0]["lastExit"].clone()
    }

    fn asked(&self) -> usize {
        self.source.asked.lock().unwrap().len()
    }
}

type Change = fn(&mut WatchedPullRequest, u64);

const CHANGES: [Change; 4] = [
    |read, at| read.failed_checks = vec![failed("CI / build", at)],
    |read, _| read.conflicting = Some(true),
    |read, at| read.feedback = vec![feedback("r", ReviewFeedbackKind::ChangesRequested, at)],
    |read, at| read.feedback = vec![feedback("c", ReviewFeedbackKind::Comment, at)],
];

#[test]
fn a_fact_that_arrives_while_the_evaluator_works_is_not_lost() {
    for change in CHANGES {
        // Seen by a refresh during the run or only after it; the daemon may
        // restart once the yes is recorded.
        for (refreshed, restarted) in [(false, false), (true, false), (false, true)] {
            let mut watch = Watch::at_the_watched_step();
            let run = watch.start_run(true);
            let at = watch.walk.now + 10;
            watch.read(|read| change(read, at));
            if refreshed {
                watch.refresh();
                assert_eq!(watch.walk.position(), HEALTHY);
            }
            watch.say_yes(&run);
            if restarted {
                watch.reopen();
            }
            watch.refresh();
            assert_eq!(watch.walk.position(), HEALTHY);
            // The next run is told, and its yes settles it.
            let run = watch.start_run(true);
            watch.say_yes(&run);
            watch.refresh();
            watch.refresh();
            assert_eq!(watch.walk.position(), MERGED);
        }
    }
}

#[test]
fn what_the_evaluator_was_told_never_returns_the_task_whatever_the_clocks_say() {
    for change in CHANGES {
        for ahead in [0, 365 * 86_400_000] {
            let mut watch = Watch::at_the_watched_step();
            let at = watch.walk.now + ahead;
            watch.read(|read| change(read, at));
            let run = watch.start_run(true);
            watch.say_yes(&run);
            watch.refresh();
            watch.reopen();
            watch.refresh();
            assert_eq!(watch.walk.position(), MERGED);
            // Another one after the yes does, also from a clock behind.
            watch
                .read(|read| read.feedback = vec![feedback("new", ReviewFeedbackKind::Comment, 5)]);
            watch.refresh();
            assert_eq!(watch.walk.position(), HEALTHY);
        }
    }
}

#[test]
fn a_run_that_died_after_reading_settles_nothing_for_another_yes() {
    // The next run is told what the dead one was not.
    let mut watch = Watch::at_the_watched_step();
    watch.start_run(true);
    let at = watch.later();
    watch.read(|read| read.failed_checks = vec![failed("CI / build", at)]);
    watch.reopen();
    let run = watch.start_run(true);
    watch.say_yes(&run);
    watch.refresh();
    assert_eq!(watch.walk.position(), MERGED);

    // A person passes the step instead: they answer for what is there then.
    let mut watch = Watch::at_the_watched_step();
    watch.start_run(true);
    let at = watch.later();
    watch.read(|read| read.failed_checks = vec![failed("CI / build", at)]);
    watch.walk.move_by_hand(1);
    assert_eq!(watch.walk.position(), MERGED);
    watch.refresh();
    assert_eq!(watch.walk.position(), MERGED);
    let at = watch.later();
    watch.read(|read| read.failed_checks.push(failed("CI / lint", at)));
    watch.refresh();
    assert_eq!(watch.walk.position(), HEALTHY);
}

#[test]
fn a_run_told_that_github_did_not_answer_settles_only_what_came_before_it() {
    let mut watch = Watch::at_the_watched_step();
    let before = watch.walk.now;
    watch.read(|read| read.failed_checks = vec![failed("CI / build", before)]);
    let run = watch.start_run(false);
    let at = watch.walk.now + 10;
    watch.say_yes(&run);
    watch.refresh();
    assert_eq!(watch.walk.position(), MERGED);
    watch.read(|read| read.feedback = vec![feedback("c", ReviewFeedbackKind::Comment, at)]);
    watch.refresh();
    assert_eq!(watch.walk.position(), HEALTHY);
}

#[test]
fn a_refresh_that_read_before_the_run_did_says_nothing_new() {
    let mut watch = Watch::at_the_watched_step();
    let old = watch.source.pull_requests.lock().unwrap()[0].clone();
    let at = watch.walk.now;
    watch.read(|read| read.conflicting = Some(true));
    let run = watch.start_run(true);
    let now = watch.walk.now;
    watch
        .walk
        .runtime
        .apply_watched_pull_request("pr-task", &old, at, now)
        .unwrap();
    watch.say_yes(&run);
    watch.refresh();
    assert_eq!(watch.walk.position(), MERGED);
}

#[test]
fn each_new_fact_takes_the_change_back_once_and_says_why() {
    let reasons = [
        json!({"kind": "ciFailed", "detail": "CI / build"}),
        json!({"kind": "mergeConflict"}),
        json!({"kind": "changesRequested", "detail": "reviewer"}),
        json!({"kind": "reviewComment", "detail": "src/login.rs"}),
    ];
    for (change, reason) in CHANGES.into_iter().zip(reasons) {
        let mut watch = Watch::new();
        watch.refresh();
        assert_eq!(watch.walk.position(), MERGED);
        let at = watch.later();
        watch.read(|read| change(read, at));
        watch.refresh();
        assert_eq!(watch.walk.position(), HEALTHY, "{reason}");
        let exit = watch.last_exit();
        assert_eq!(exit["watchReasons"], json!([reason]));
        assert_eq!(exit["milestoneId"], "merged");
        assert_eq!(exit["toMilestoneId"], "healthy");
        assert_eq!(watch.walk.entries("healthy"), 1);
        // It still holds while the step is asked and after its new yes.
        watch.refresh();
        watch.walk.answer(Passed);
        watch.refresh();
        watch.refresh();
        assert_eq!(watch.walk.position(), MERGED, "{reason}");
        assert_eq!(watch.walk.entries("healthy"), 1);
    }
}

#[test]
fn what_was_there_when_the_step_said_yes_does_not_count() {
    let mut watch = Watch::new();
    let before = watch.walk.now;
    watch.read(|read| {
        read.failed_checks = vec![failed("CI / build", before)];
        read.feedback = vec![feedback("c", ReviewFeedbackKind::Comment, before)];
        read.conflicting = Some(true);
    });
    watch.refresh();
    watch.refresh();
    assert_eq!(watch.walk.position(), MERGED);
    // The conflict went away and came back.
    watch.read(|read| read.conflicting = Some(false));
    watch.refresh();
    watch.read(|read| read.conflicting = None);
    watch.refresh();
    assert_eq!(watch.walk.position(), MERGED);
    watch.read(|read| read.conflicting = Some(true));
    watch.refresh();
    assert_eq!(watch.walk.position(), HEALTHY);
}

#[test]
fn a_failure_of_another_commit_and_an_answer_of_the_author_move_nothing() {
    let mut watch = Watch::new();
    let at = watch.later();
    watch.read(|read| {
        read.head_oid = Some(HEAD_B.into());
        read.failed_checks = vec![failed("CI / build", at)];
        read.feedback = vec![feedback("c", ReviewFeedbackKind::Comment, at)];
        read.feedback[0].author_reply = true;
    });
    watch.refresh();
    assert_eq!(watch.walk.position(), MERGED);
}

#[test]
fn a_restart_neither_forgets_nor_repeats_a_fact() {
    let mut watch = Watch::new();
    watch.refresh();
    // GitHub's clock runs ahead of the server's.
    let ahead = watch.walk.now + 365 * 86_400_000;
    watch.read(|read| read.failed_checks = vec![failed("CI / build", ahead)]);
    watch.refresh();
    assert_eq!(watch.walk.position(), HEALTHY);
    watch.reopen();
    assert_eq!(watch.walk.position(), HEALTHY);
    assert_eq!(watch.last_exit()["watchReasons"][0]["kind"], "ciFailed");
    watch.walk.answer(Passed);
    watch.refresh();
    watch.reopen();
    watch.refresh();
    assert_eq!(watch.walk.position(), MERGED);
    // The conflict it knew was missing before the restart is new after it.
    watch.read(|read| read.conflicting = Some(true));
    watch.refresh();
    assert_eq!(watch.walk.position(), HEALTHY);
}

#[test]
fn a_pr_steward_stops_at_its_health_step_after_several_review_rounds() {
    let template = build_playbook_template(PlaybookTemplate::PrSteward, &["main".into()]).unwrap();
    let mut steps = template["milestones"].clone();
    // The test answers for the server's own check and for the agent.
    for step in steps.as_array_mut().unwrap() {
        step["deterministicCheck"] = Value::Null;
        step.as_object_mut().unwrap().remove("teamAgentId");
    }
    let mut walk = Walk::new(steps.clone());
    walk.save(steps, json!({"maxStepEntries": template["maxStepEntries"]}))
        .unwrap();
    let mut watch = Watch::over(walk);
    watch.walk.answer(Passed);
    watch.walk.answer(Passed);
    let health = PlaybookPosition::At(1);
    for round in 1..=8 {
        assert_eq!(watch.walk.position(), PlaybookPosition::At(2));
        assert_eq!(watch.walk.entries("pr-healthy"), round);
        let at = watch.later();
        watch.read(|read| {
            read.feedback = vec![feedback(
                &format!("c{round}"),
                ReviewFeedbackKind::Comment,
                at,
            )];
        });
        watch.refresh();
        if round < 8 {
            assert_eq!(watch.walk.position(), health);
            watch.walk.answer(Passed);
        }
    }
    assert_eq!(watch.walk.position(), PlaybookPosition::Stopped);
    let stopped = watch.walk.view()["stoppedTasks"][0].clone();
    assert_eq!(stopped["reason"], "stepEntryLimitReached");
    assert_eq!(stopped["limitedMilestoneId"], "pr-healthy");
    assert_eq!(
        stopped["evidence"],
        "There is a new review comment on src/login.rs."
    );
    assert_eq!(
        watch.last_exit()["watchReasons"],
        json!([{"kind": "reviewComment", "detail": "src/login.rs"}])
    );
    // Nobody reads for a stopped Task.
    let asked = watch.asked();
    watch.refresh();
    assert_eq!(watch.asked(), asked);
}

#[test]
fn a_merged_or_closed_pull_request_ends_the_watch() {
    let mut watch = Watch::new();
    let at = watch.later();
    watch.read(|read| read.failed_checks = vec![failed("CI / build", at)]);
    // No longer listed as open: it is not even asked about.
    watch.refresh_listing(false);
    assert_eq!(watch.asked(), 0);
    // It merged between the listing and the read.
    watch.read(|read| read.open = false);
    watch.refresh();
    assert_eq!(watch.asked(), 1);
    assert_eq!(watch.walk.position(), MERGED);
}

#[test]
fn a_provider_that_cannot_answer_changes_nothing_and_is_asked_again() {
    let mut watch = Watch::new();
    let at = watch.later();
    watch.read(|read| read.failed_checks = vec![failed("CI / build", at)]);
    *watch.source.failure.lock().unwrap() = Some(ProviderFailure::RateLimited);
    watch.refresh();
    assert_eq!(watch.walk.position(), MERGED);
    let view = watch
        .walk
        .runtime
        .task_source_view_by_id("pr-source")
        .unwrap();
    assert_eq!(view.failure, Some(TaskSourceFailure::RateLimited));
    // One question per refresh, however it ends.
    assert_eq!(watch.asked(), 1);
    *watch.source.failure.lock().unwrap() = None;
    watch.refresh();
    assert_eq!(watch.walk.position(), HEALTHY);
}

#[test]
fn a_playbook_that_watches_nothing_asks_and_stores_nothing() {
    let mut watch = Watch::new();
    watch
        .walk
        .save(
            json!([
                step("healthy", json!({"keepWatching": false})),
                step("merged", json!({}))
            ]),
            json!({}),
        )
        .unwrap();
    let at = watch.later();
    watch.read(|read| read.failed_checks = vec![failed("CI / build", at)]);
    watch.refresh();
    assert_eq!(watch.asked(), 0);
    assert_eq!(watch.walk.position(), MERGED);
    let state = watch.walk.state();
    assert!(!state.contains("playbook_pull_request_watches") && !state.contains("keep_watching"));
}

#[test]
fn a_client_that_does_not_name_the_watch_keeps_it() {
    let mut watch = Watch::new();
    let kept = |saved: &Value| saved["playbook"]["milestones"][0]["keepWatching"].clone();
    let plain = || json!([step("healthy", json!({})), step("merged", json!({}))]);
    let saved = watch.walk.save(plain(), json!({})).unwrap();
    assert_eq!(kept(&saved), true);
    let ended = json!([
        step("healthy", json!({"keepWatching": false})),
        step("merged", json!({}))
    ]);
    let saved = watch.walk.save(ended, json!({})).unwrap();
    assert_eq!(kept(&saved), Value::Null);
}

#[test]
fn more_pull_requests_than_one_request_takes_are_asked_in_turn() {
    let source = FakeWatch::default();
    let watched = (1..=MAX_WATCHED_PULL_REQUESTS as u64 + 3)
        .map(|number| FollowedTaskChange {
            task_id: format!("task-{number}"),
            number,
            repository: "Acme/Widgets".into(),
            closed_unmerged: false,
            head_oid: None,
            landings: vec![],
            not_carried: vec![],
            needs_developer: false,
        })
        .collect::<Vec<_>>();
    let repository = GitHubRepository::from_slug("acme/widgets").unwrap();
    for rotation in 0..2 {
        observe_watched(&source, &repository, &watched, |_| true, rotation).unwrap();
    }
    assert_eq!(
        *source.asked.lock().unwrap(),
        [
            "widgets [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]",
            "widgets [11, 12, 13, 1, 2, 3, 4, 5, 6, 7]"
        ]
    );
}
