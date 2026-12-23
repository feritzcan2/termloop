use std::sync::Mutex;

use serde_json::{Value, json};
use termloop_domain::PlaybookPosition;
use termloop_domain::PlaybookStepVerdict::Passed;
use termloop_providers::{ProviderFailure, ReviewFeedbackKind};

use super::super::{TaskSourceRefreshOutcome, TaskSourceRefreshRequest};
use super::*;
use crate::companion_integrations::playbook_runtime::exit_tests::{Walk, step};
use crate::companion_integrations::playbook_runtime::tests::{HEAD_A, HEAD_B, pull_request_seven};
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
        let watch = Self::at_the_last_step(json!([
            step("healthy", json!({"keepWatching": true})),
            step("merged", json!({})),
        ]));
        assert_eq!(watch.walk.position(), MERGED);
        watch
    }

    fn at_the_last_step(steps: Value) -> Self {
        let before = steps.as_array().unwrap().len() - 1;
        let mut walk = Walk::new(steps);
        for _ in 0..before {
            walk.answer(Passed);
        }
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
            .apply_task_source_refresh(plan, TaskSourceRefreshOutcome::Observed(observation), now)
            .unwrap();
    }

    fn last_exit(&self) -> Value {
        self.walk.view()["taskRoutes"][0]["lastExit"].clone()
    }

    fn asked(&self) -> usize {
        self.source.asked.lock().unwrap().len()
    }
}

#[test]
fn each_new_fact_takes_the_change_back_once_and_says_why() {
    type Change = fn(&mut WatchedPullRequest, u64);
    let facts: [(Change, Value); 4] = [
        (
            |read, at| read.failed_checks = vec![failed("CI / build", at)],
            json!({"kind": "ciFailed", "detail": "CI / build"}),
        ),
        (
            |read, _| read.conflicting = Some(true),
            json!({"kind": "mergeConflict"}),
        ),
        (
            |read, at| {
                read.feedback = vec![feedback("r", ReviewFeedbackKind::ChangesRequested, at)];
            },
            json!({"kind": "changesRequested", "detail": "reviewer"}),
        ),
        (
            |read, at| read.feedback = vec![feedback("c", ReviewFeedbackKind::Comment, at)],
            json!({"kind": "reviewComment", "detail": "src/login.rs"}),
        ),
    ];
    for (change, reason) in facts {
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
    let reopen = |watch: &mut Watch| {
        watch.walk.runtime = CoreRuntime::open(
            watch.walk.root.join("state.json"),
            termloop_terminal::TerminalService::default(),
            2,
        )
        .unwrap();
    };
    reopen(&mut watch);
    assert_eq!(watch.walk.position(), HEALTHY);
    assert_eq!(watch.last_exit()["watchReasons"][0]["kind"], "ciFailed");
    watch.walk.answer(Passed);
    watch.refresh();
    reopen(&mut watch);
    watch.refresh();
    assert_eq!(watch.walk.position(), MERGED);
    // The conflict it knew was missing before the restart is new after it.
    watch.read(|read| read.conflicting = Some(true));
    // Only facts later than the one already handled count.
    watch.walk.now = ahead + 1;
    watch.refresh();
    assert_eq!(watch.walk.position(), HEALTHY);
}

#[test]
fn a_watch_that_keeps_finding_something_ends_at_the_entry_limit() {
    let mut watch = Watch::at_the_last_step(json!([
        step("opened", json!({})),
        step("healthy", json!({"keepWatching": true})),
        step("merged", json!({})),
    ]));
    assert_eq!(watch.walk.entries("healthy"), 1);
    for round in 0..3 {
        let at = watch.later();
        watch.read(|read| read.failed_checks = vec![failed("CI / build", at)]);
        watch.refresh();
        if round < 2 {
            assert_eq!(watch.walk.position(), PlaybookPosition::At(1));
            watch.walk.answer(Passed);
        }
    }
    assert_eq!(watch.walk.position(), PlaybookPosition::Stopped);
    let stopped = watch.walk.view()["stoppedTasks"][0].clone();
    assert_eq!(stopped["reason"], "stepEntryLimitReached");
    assert_eq!(stopped["limitedMilestoneId"], "healthy");
    assert_eq!(stopped["evidence"], "CI check “CI / build” failed.");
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
