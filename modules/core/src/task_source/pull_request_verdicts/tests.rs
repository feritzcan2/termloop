use std::cell::RefCell;

use serde_json::json;
use termloop_domain::{
    PlaybookStepEvaluator, PlaybookStepProgress, PlaybookStepVerdict, PublishedVerdictState,
};
use termloop_providers::{
    CommitStatusState, CommitStatusWrite, GitHubActor, GitHubRepository, GitHubWriteFailure,
};

use super::*;
use crate::CoreRuntime;
use crate::companion_integrations::playbook_runtime::StewardStepVerdict;
use crate::companion_integrations::playbook_runtime::tests::{
    HEAD_A, HEAD_B, import_pull_request_task, pipeline_runtime_with_steward,
    refresh_pull_request_seven,
};

const NOW: u64 = 1_000_000;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Call {
    Status {
        repository: String,
        commit: String,
        context: String,
        state: CommitStatusState,
        description: String,
    },
    Create {
        repository: String,
        number: u64,
        body: String,
    },
    Update {
        repository: String,
        comment_id: u64,
        body: String,
    },
}

/// A fake GitHub: records every write and fails the next ones on request.
#[derive(Default)]
struct FakeHost {
    calls: RefCell<Vec<Call>>,
    failures: RefCell<Vec<GitHubWriteFailure>>,
    next_comment_id: RefCell<u64>,
    /// Who writes; the personal login unless set.
    actor: RefCell<Option<Result<GitHubActor, GitHubWriteFailure>>>,
    actors: RefCell<Vec<GitHubActor>>,
}

impl FakeHost {
    fn failing(failures: Vec<GitHubWriteFailure>) -> Self {
        Self {
            failures: RefCell::new(failures),
            ..Default::default()
        }
    }

    fn fail(&self) -> Result<(), GitHubWriteFailure> {
        let mut failures = self.failures.borrow_mut();
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.remove(0))
        }
    }

    fn calls(&self) -> Vec<Call> {
        self.calls.borrow().clone()
    }

    fn statuses(&self) -> Vec<(String, String, CommitStatusState)> {
        self.calls()
            .into_iter()
            .filter_map(|call| match call {
                Call::Status {
                    commit,
                    context,
                    state,
                    ..
                } => Some((context, commit, state)),
                _ => None,
            })
            .collect()
    }
}

fn slug(repository: &GitHubRepository) -> String {
    format!("{}/{}", repository.owner, repository.name)
}

impl PullRequestVerdictHost for FakeHost {
    fn write_actor(
        &self,
        _repository: &GitHubRepository,
    ) -> Result<GitHubActor, GitHubWriteFailure> {
        self.actor.borrow().unwrap_or(Ok(GitHubActor::Personal))
    }

    fn set_commit_status(
        &self,
        actor: GitHubActor,
        repository: &GitHubRepository,
        commit_oid: &str,
        status: &CommitStatusWrite,
    ) -> Result<(), GitHubWriteFailure> {
        self.fail()?;
        self.actors.borrow_mut().push(actor);
        self.calls.borrow_mut().push(Call::Status {
            repository: slug(repository),
            commit: commit_oid.into(),
            context: status.context.clone(),
            state: status.state,
            description: status.description.clone(),
        });
        Ok(())
    }

    fn create_pull_request_comment(
        &self,
        actor: GitHubActor,
        repository: &GitHubRepository,
        number: u64,
        body: &str,
    ) -> Result<u64, GitHubWriteFailure> {
        self.fail()?;
        self.actors.borrow_mut().push(actor);
        self.calls.borrow_mut().push(Call::Create {
            repository: slug(repository),
            number,
            body: body.into(),
        });
        let mut id = self.next_comment_id.borrow_mut();
        *id += 1;
        Ok(9_000 + *id)
    }

    fn update_pull_request_comment(
        &self,
        actor: GitHubActor,
        repository: &GitHubRepository,
        comment_id: u64,
        body: &str,
    ) -> Result<(), GitHubWriteFailure> {
        self.fail()?;
        self.actors.borrow_mut().push(actor);
        self.calls.borrow_mut().push(Call::Update {
            repository: slug(repository),
            comment_id,
            body: body.into(),
        });
        Ok(())
    }
}

struct Fixture {
    runtime: CoreRuntime,
    root: std::path::PathBuf,
    project_id: String,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.root).ok();
    }
}

impl Fixture {
    /// Pull request 7 imported as `pr-task` at `HEAD_A`, its source
    /// publishing or not.
    fn new(publish: bool) -> Self {
        let (mut runtime, root, project_id) = pipeline_runtime_with_steward(false);
        import_pull_request_task(&mut runtime, &root, &project_id, Some(HEAD_A));
        let mut fixture = Self {
            runtime,
            root,
            project_id,
        };
        if publish {
            fixture.set_publish(Some(true));
        }
        fixture
    }

    fn set_publish(&mut self, publish: Option<bool>) {
        let view = self.runtime.task_source_view_by_id("pr-source").unwrap();
        let revision = self.runtime.state_revision();
        self.runtime
            .update_pull_request_task_source(
                "pr-source",
                view.configuration.name.clone(),
                true,
                view.configuration.tracked_branches.clone(),
                "review",
                5,
                300,
                view.configuration.generation,
                revision,
                40,
                publish,
                None,
            )
            .unwrap();
    }

    /// Claims the PR Task's current step and records an evaluator agent's
    /// `verdict` for it.
    fn agent_verdict(&mut self, verdict: PlaybookStepVerdict, evidence: &str, at: u64) {
        let claim = self
            .runtime
            .claim_next_playbook_step_or_idle(&self.project_id, format!("check-{at}"), at)
            .unwrap();
        let capability = claim.capability.expect("the pull-request Task is due");
        self.runtime
            .report_steward_step_verdicts(
                &capability,
                vec![StewardStepVerdict {
                    task_id: "pr-task".into(),
                    verdict,
                    evidence: evidence.into(),
                    due_in_seconds: None,
                    waiting_on: None,
                }],
                format!("report-{at}"),
                at + 1,
            )
            .unwrap();
    }

    /// Records a deterministic check's `verdict` for `milestone_id`.
    fn deterministic_verdict(
        &mut self,
        milestone_id: &str,
        routine_id: &str,
        verdict: PlaybookStepVerdict,
    ) {
        let revision = self.runtime.state_revision();
        let runtime = &mut self.runtime;
        runtime
            .store
            .record_playbook_step_progress(
                &runtime.write_authority,
                &self.project_id,
                vec![PlaybookStepProgress {
                    task_id: "pr-task".into(),
                    milestone_id: milestone_id.into(),
                    routine_id: routine_id.into(),
                    verdict,
                    evidence: "The pull request is open.".into(),
                    decided_at_epoch_ms: NOW,
                    next_attempt_at_epoch_ms: (verdict != PlaybookStepVerdict::Passed)
                        .then_some(NOW + 60_000),
                    evaluator: PlaybookStepEvaluator::Deterministic,
                    deterministic_fallback: None,
                    rewind_count: 0,
                    pull_request_number: None,
                    due_at_epoch_ms: None,
                    steward_request: None,
                    steward_request_count: 0,
                    waiting_on: None,
                    waiting_since_epoch_ms: None,
                    on_enter_sent_at_epoch_ms: None,
                    backoff_delay_ms: None,
                    reviewed_head_oid: None,
                    hand_decision: None,
                    reading_only: false,
                    answered_for: None,
                    technical_error: None,
                }],
                revision,
            )
            .unwrap();
    }

    /// One whole pass against `host`.
    fn pass(&mut self, host: &FakeHost, at: u64) -> usize {
        let pass = self.runtime.prepare_verdict_publication_pass(at);
        let writes = pass.write_count();
        assert!(writes <= VERDICT_PUBLICATION_WRITES_PER_PASS_MAX);
        let outcomes = pass.execute_with(host);
        self.runtime
            .apply_verdict_publication_pass(outcomes, at)
            .unwrap();
        writes
    }

    fn first_step(&self) -> PlaybookStepProgress {
        self.runtime
            .store
            .playbook_step_progress()
            .iter()
            .find(|answer| answer.task_id == "pr-task" && answer.milestone_id == "pr-open")
            .unwrap()
            .clone()
    }

    fn record(&self) -> Option<PullRequestVerdictPublication> {
        self.runtime
            .store
            .pull_request_verdict_publication("pr-task")
            .cloned()
    }

    fn source_json(&self) -> serde_json::Value {
        crate::task_source_pull_request_view_json(
            &self.runtime.task_source_view_by_id("pr-source").unwrap(),
        )
    }
}

#[test]
fn off_by_default_nothing_is_planned_written_or_shown() {
    let mut fixture = Fixture::new(false);
    fixture.agent_verdict(PlaybookStepVerdict::Passed, "Looks right.", NOW);
    let host = FakeHost::default();
    let state_before = std::fs::read(fixture.root.join("state.json")).unwrap();
    let pass = fixture.runtime.prepare_verdict_publication_pass(NOW + 10);
    assert!(pass.is_empty());
    assert_eq!(fixture.pass(&host, NOW + 10), 0);
    assert!(host.calls().is_empty());
    assert!(fixture.record().is_none());
    assert_eq!(
        std::fs::read(fixture.root.join("state.json")).unwrap(),
        state_before,
        "a pass with publishing off writes no state"
    );
    let source = fixture.source_json();
    assert!(source.get("publishVerdicts").is_none());
    assert!(source.get("verdictPublication").is_none());
    let stored = String::from_utf8(state_before).unwrap();
    assert!(!stored.contains("publishVerdicts"));
    assert!(!stored.contains("VerdictPublication"));
    // An update that does not name the setting leaves it off.
    fixture.set_publish(None);
    assert!(
        !fixture
            .runtime
            .task_source_view_by_id("pr-source")
            .unwrap()
            .configuration
            .publish_verdicts
    );
}

#[test]
fn an_update_without_the_setting_keeps_it_on_and_turning_it_on_bumps_the_generation() {
    let mut fixture = Fixture::new(false);
    let before = fixture
        .runtime
        .task_source_view_by_id("pr-source")
        .unwrap()
        .configuration
        .generation;
    fixture.set_publish(Some(true));
    let view = fixture.runtime.task_source_view_by_id("pr-source").unwrap();
    assert!(view.configuration.publish_verdicts);
    assert_eq!(view.configuration.generation, before + 1);
    fixture.set_publish(None);
    let view = fixture.runtime.task_source_view_by_id("pr-source").unwrap();
    assert!(
        view.configuration.publish_verdicts,
        "an older client keeps it"
    );
    assert_eq!(view.configuration.generation, before + 1, "no change");
    let source = fixture.source_json();
    assert_eq!(source["publishVerdicts"], true);
    assert_eq!(
        source["verdictPublication"],
        json!({
            "failureReason": null,
            "failedTaskCount": 0,
            "retryAfterEpochMs": null,
            "lastPublishedAtEpochMs": null,
        })
    );
}

#[test]
fn each_verdict_maps_to_its_state_on_the_commit_it_is_about() {
    let mut fixture = Fixture::new(true);
    let host = FakeHost::default();
    // Unanswered, the step the Task stands at is not checked yet; nothing
    // says a check is running, which may not be the case.
    fixture.pass(&host, NOW);
    assert_eq!(
        host.statuses(),
        vec![(
            "termloop/pr-open".into(),
            HEAD_A.into(),
            CommitStatusState::Pending
        )]
    );
    let Call::Status { description, .. } = &host.calls()[0] else {
        panic!("status first");
    };
    assert_eq!(description, "Not checked yet");
    assert!(matches!(
        &host.calls()[1],
        Call::Create { repository, number: 7, body }
            if repository == "acme/widgets" && body.contains("Not checked yet")
    ));

    // An agent's wait stays pending: nothing to write for the status.
    fixture.agent_verdict(PlaybookStepVerdict::Waiting, "No review yet.", NOW + 10);
    let host = FakeHost::default();
    fixture.pass(&host, NOW + 20);
    assert!(host.statuses().is_empty(), "still pending on the same head");
    assert!(matches!(
        &host.calls()[..],
        [Call::Update { comment_id: 9_001, body, .. }] if body.contains("No review yet.")
    ));

    // A block is a failure.
    let due = fixture.first_step().next_attempt_at_epoch_ms.unwrap();
    fixture.agent_verdict(PlaybookStepVerdict::Blocked, "Cannot read CI.", due);
    let host = FakeHost::default();
    fixture.pass(&host, due + 10);
    assert_eq!(
        host.statuses(),
        vec![(
            "termloop/pr-open".into(),
            HEAD_A.into(),
            CommitStatusState::Failure
        )]
    );

    // A pass is a success on the reviewed head; the next step is being
    // checked on the current head.
    let due = fixture.first_step().next_attempt_at_epoch_ms.unwrap();
    fixture.agent_verdict(PlaybookStepVerdict::Passed, "Reviewed.", due);
    let host = FakeHost::default();
    fixture.pass(&host, due + 10);
    assert_eq!(
        host.statuses(),
        vec![
            (
                "termloop/pr-open".into(),
                HEAD_A.into(),
                CommitStatusState::Success
            ),
            (
                "termloop/deployed".into(),
                HEAD_A.into(),
                CommitStatusState::Pending
            ),
        ]
    );
    let Some(Call::Update { body, .. }) = host.calls().last().cloned() else {
        panic!("the comment is updated last");
    };
    assert!(body.contains(
        "**1. `pr-open completed`**: Passed by an evaluator agent, for commit `aaaaaaa`"
    ));
    assert!(body.contains("**2. `deployed completed`**: Not checked yet"));
    let record = fixture.record().unwrap();
    assert_eq!(record.comment_id, Some(9_001));
    assert_eq!(
        record.status("pr-open").unwrap().state,
        PublishedVerdictState::Success
    );

    // A deterministic verdict goes on the current head.
    fixture.deterministic_verdict("deployed", "routine-deploy", PlaybookStepVerdict::Passed);
    let host = FakeHost::default();
    fixture.pass(&host, due + 20);
    assert_eq!(
        host.statuses(),
        vec![(
            "termloop/deployed".into(),
            HEAD_A.into(),
            CommitStatusState::Success
        )]
    );
    assert!(host.calls().iter().any(|call| matches!(
        call,
        Call::Update { body, .. } if body.contains("Passed by a deterministic check")
    )));
}

#[test]
fn a_new_head_never_inherits_a_pass() {
    let mut fixture = Fixture::new(true);
    fixture.agent_verdict(PlaybookStepVerdict::Passed, "Reviewed.", NOW);
    let host = FakeHost::default();
    fixture.pass(&host, NOW + 10);
    assert!(host.statuses().contains(&(
        "termloop/pr-open".into(),
        HEAD_A.into(),
        CommitStatusState::Success
    )));
    let deployed_before = fixture.record().unwrap().status("deployed").cloned();
    assert_eq!(
        deployed_before.map(|status| status.state),
        Some(PublishedVerdictState::Pending)
    );

    refresh_pull_request_seven(
        &mut fixture.runtime,
        &fixture.root,
        Some(HEAD_B),
        2_000,
        NOW + 20,
    );
    assert_eq!(fixture.first_step().verdict, PlaybookStepVerdict::Waiting);
    let host = FakeHost::default();
    fixture.pass(&host, NOW + 30);
    let statuses = host.statuses();
    assert!(statuses.contains(&(
        "termloop/pr-open".into(),
        HEAD_B.into(),
        CommitStatusState::Pending
    )));
    assert!(
        !statuses
            .iter()
            .any(|(_, commit, state)| commit == HEAD_B && *state == CommitStatusState::Success),
        "{statuses:?}"
    );
    let Call::Status { description, .. } = &host.calls()[0] else {
        panic!("status first");
    };
    assert_eq!(description, "Waiting to be checked for this commit");
    assert_eq!(
        fixture
            .record()
            .unwrap()
            .status("pr-open")
            .unwrap()
            .commit_oid,
        HEAD_B
    );

    // Re-reviewed, the new head passes.
    fixture.agent_verdict(PlaybookStepVerdict::Passed, "Reviewed again.", NOW + 40);
    let host = FakeHost::default();
    fixture.pass(&host, NOW + 50);
    assert!(host.statuses().contains(&(
        "termloop/pr-open".into(),
        HEAD_B.into(),
        CommitStatusState::Success
    )));
}

#[test]
fn a_repeat_pass_and_a_restart_write_nothing_when_nothing_changed() {
    let mut fixture = Fixture::new(true);
    fixture.agent_verdict(PlaybookStepVerdict::Passed, "Reviewed.", NOW);
    let host = FakeHost::default();
    assert!(fixture.pass(&host, NOW + 10) > 0);
    let revision = fixture.runtime.state_revision();
    let host = FakeHost::default();
    assert_eq!(fixture.pass(&host, NOW + 20), 0);
    assert!(host.calls().is_empty());
    assert_eq!(fixture.runtime.state_revision(), revision);

    // A restart: the record is durable; once the source confirms the
    // repository again, nothing is rewritten.
    let record = fixture.record().unwrap();
    let path = fixture.root.join("state.json");
    let reopened =
        CoreRuntime::open(path, termloop_terminal::TerminalService::default(), 2).unwrap();
    fixture.runtime = reopened;
    assert_eq!(fixture.record().as_ref(), Some(&record));
    let host = FakeHost::default();
    assert_eq!(
        fixture.pass(&host, NOW + 30),
        0,
        "an unconfirmed repository is never written"
    );
    refresh_pull_request_seven(
        &mut fixture.runtime,
        &fixture.root,
        Some(HEAD_A),
        1_007,
        NOW + 40,
    );
    let host = FakeHost::default();
    assert_eq!(fixture.pass(&host, NOW + 50), 0);
    assert!(host.calls().is_empty());
}

#[test]
fn a_failed_write_changes_no_verdict_shows_its_reason_and_is_retried_with_a_bound() {
    let mut fixture = Fixture::new(true);
    fixture.agent_verdict(PlaybookStepVerdict::Passed, "Reviewed.", NOW);
    let progress_before = fixture.runtime.store.playbook_step_progress().to_vec();
    let position_before = fixture.runtime.task_playbook_position("pr-task").unwrap().0;

    let host = FakeHost::failing(vec![GitHubWriteFailure::PermissionDenied]);
    fixture.pass(&host, NOW + 10);
    assert!(host.calls().is_empty());
    assert!(fixture.record().is_none());
    assert_eq!(
        fixture.runtime.store.playbook_step_progress(),
        &progress_before[..]
    );
    assert_eq!(
        fixture.runtime.task_playbook_position("pr-task").unwrap().0,
        position_before
    );
    let source = fixture.source_json();
    assert_eq!(
        source["verdictPublication"]["failureReason"],
        "permissionDenied"
    );
    assert_eq!(source["verdictPublication"]["failedTaskCount"], 1);
    let retry_at = source["verdictPublication"]["retryAfterEpochMs"]
        .as_u64()
        .unwrap();
    assert_eq!(retry_at, NOW + 10 + 60_000);
    // The source's own refresh status is untouched.
    assert_eq!(source["runtimeState"], "idle");
    assert_eq!(source["failureReason"], serde_json::Value::Null);

    // Not before the retry time.
    let host = FakeHost::default();
    assert_eq!(fixture.pass(&host, retry_at - 1), 0);
    // Then retried, and it clears.
    fixture.pass(&host, retry_at);
    assert!(!host.statuses().is_empty());
    let source = fixture.source_json();
    assert_eq!(source["verdictPublication"]["failureReason"], json!(null));
    assert_eq!(source["verdictPublication"]["failedTaskCount"], 0);
    assert_eq!(
        source["verdictPublication"]["lastPublishedAtEpochMs"],
        retry_at
    );
}

#[test]
fn a_failing_publication_stops_after_the_bound_until_it_changes() {
    let mut fixture = Fixture::new(true);
    fixture.agent_verdict(PlaybookStepVerdict::Passed, "Reviewed.", NOW);
    let mut at = NOW + 10;
    for attempt in 1..=VERDICT_PUBLICATION_ATTEMPTS_MAX {
        let host = FakeHost::failing(vec![GitHubWriteFailure::Provider(
            ProviderFailure::RateLimited,
        )]);
        assert!(fixture.pass(&host, at) > 0, "attempt {attempt}");
        at += RETRY_MAX_MS;
    }
    let host = FakeHost::default();
    assert_eq!(fixture.pass(&host, at), 0, "given up on the same content");
    assert_eq!(
        fixture.source_json()["verdictPublication"]["failureReason"],
        "rateLimited"
    );
    // A new verdict is new content: it is tried again.
    refresh_pull_request_seven(&mut fixture.runtime, &fixture.root, Some(HEAD_B), 2_000, at);
    let host = FakeHost::default();
    assert!(fixture.pass(&host, at + 1) > 0);
    assert!(fixture.record().is_some());
}

#[test]
fn a_rate_limit_stops_the_rest_of_the_pass_and_a_partial_write_is_kept() {
    let mut fixture = Fixture::new(true);
    fixture.agent_verdict(PlaybookStepVerdict::Passed, "Reviewed.", NOW);
    // The first status lands, the second is rate limited.
    let host = FakeHost {
        failures: RefCell::new(vec![]),
        ..Default::default()
    };
    let pass = fixture.runtime.prepare_verdict_publication_pass(NOW + 10);
    assert_eq!(pass.write_count(), 3, "two statuses and the comment");
    struct SecondFails<'a>(&'a FakeHost, RefCell<usize>);
    impl PullRequestVerdictHost for SecondFails<'_> {
        fn write_actor(
            &self,
            repository: &GitHubRepository,
        ) -> Result<GitHubActor, GitHubWriteFailure> {
            self.0.write_actor(repository)
        }
        fn set_commit_status(
            &self,
            actor: GitHubActor,
            repository: &GitHubRepository,
            commit_oid: &str,
            status: &CommitStatusWrite,
        ) -> Result<(), GitHubWriteFailure> {
            *self.1.borrow_mut() += 1;
            if *self.1.borrow() == 2 {
                return Err(GitHubWriteFailure::Provider(ProviderFailure::RateLimited));
            }
            self.0
                .set_commit_status(actor, repository, commit_oid, status)
        }
        fn create_pull_request_comment(
            &self,
            actor: GitHubActor,
            repository: &GitHubRepository,
            number: u64,
            body: &str,
        ) -> Result<u64, GitHubWriteFailure> {
            self.0
                .create_pull_request_comment(actor, repository, number, body)
        }
        fn update_pull_request_comment(
            &self,
            actor: GitHubActor,
            repository: &GitHubRepository,
            comment_id: u64,
            body: &str,
        ) -> Result<(), GitHubWriteFailure> {
            self.0
                .update_pull_request_comment(actor, repository, comment_id, body)
        }
    }
    let outcomes = pass.execute_with(&SecondFails(&host, RefCell::new(0)));
    fixture
        .runtime
        .apply_verdict_publication_pass(outcomes, NOW + 10)
        .unwrap();
    assert_eq!(host.calls().len(), 1, "no comment after the rate limit");
    let record = fixture.record().unwrap();
    assert_eq!(record.statuses.len(), 1);
    assert_eq!(record.comment_id, None);
    let retry_at = fixture.source_json()["verdictPublication"]["retryAfterEpochMs"]
        .as_u64()
        .unwrap();
    assert_eq!(retry_at, NOW + 10 + RETRY_RATE_LIMITED_MS);
    // The retry sends only what is still missing.
    let host = FakeHost::default();
    assert_eq!(fixture.pass(&host, retry_at), 2);
}

#[test]
fn the_comment_is_updated_in_place_and_recreated_only_if_deleted() {
    let mut fixture = Fixture::new(true);
    let host = FakeHost::default();
    fixture.pass(&host, NOW);
    assert_eq!(fixture.record().unwrap().comment_id, Some(9_001));
    fixture.agent_verdict(PlaybookStepVerdict::Waiting, "First wait.", NOW + 10);
    fixture.pass(&host, NOW + 20);
    let due = fixture.first_step().next_attempt_at_epoch_ms.unwrap();
    fixture.agent_verdict(PlaybookStepVerdict::Waiting, "Second wait.", due);
    fixture.pass(&host, due + 10);
    let creates = host
        .calls()
        .iter()
        .filter(|call| matches!(call, Call::Create { .. }))
        .count();
    assert_eq!(creates, 1, "one comment per Task");
    assert_eq!(
        host.calls()
            .iter()
            .filter(|call| matches!(
                call,
                Call::Update {
                    comment_id: 9_001,
                    ..
                }
            ))
            .count(),
        2
    );

    // Someone deleted it: the id is forgotten, the next pass creates one.
    let due = fixture.first_step().next_attempt_at_epoch_ms.unwrap();
    fixture.agent_verdict(PlaybookStepVerdict::Waiting, "Third wait.", due);
    let gone = FakeHost::failing(vec![GitHubWriteFailure::NotFound]);
    fixture.pass(&gone, due + 10);
    assert_eq!(fixture.record().and_then(|record| record.comment_id), None);
    assert_eq!(
        fixture.source_json()["verdictPublication"]["failedTaskCount"],
        0
    );
    let host = FakeHost::default();
    fixture.pass(&host, due + 20);
    assert!(matches!(&host.calls()[..], [Call::Create { .. }]));
    assert_eq!(fixture.record().unwrap().comment_id, Some(9_001));
}

#[test]
fn evidence_reaches_the_comment_only_neutralised_and_contained() {
    let mut fixture = Fixture::new(true);
    fixture.agent_verdict(
        PlaybookStepVerdict::Blocked,
        "@octocat see #12 ```\n</details> <!-- x --> ![i](https://e.test/i.png)",
        NOW,
    );
    let host = FakeHost::default();
    fixture.pass(&host, NOW + 10);
    let Some(Call::Create { body, .. }) = host
        .calls()
        .into_iter()
        .find(|call| matches!(call, Call::Create { .. }))
    else {
        panic!("a comment is created");
    };
    assert!(!body.contains("@octocat"));
    assert!(!body.contains("#12"));
    assert!(!body.contains("https://"));
    assert!(body.contains("````text\n@\u{200b}octocat see #\u{200b}12 ```\n</details>"));
}

#[test]
fn only_tasks_of_an_enabled_publishing_source_are_written() {
    let mut fixture = Fixture::new(true);
    let host = FakeHost::default();
    fixture.pass(&host, NOW);
    // The two desktop Tasks of the fixture have no pull request.
    assert!(host.calls().iter().all(|call| match call {
        Call::Status { repository, .. }
        | Call::Create { repository, .. }
        | Call::Update { repository, .. } => repository == "acme/widgets",
    }));
    assert_eq!(
        fixture
            .runtime
            .store
            .pull_request_verdict_publications()
            .len(),
        1
    );

    // A disabled source publishes nothing.
    let view = fixture.runtime.task_source_view_by_id("pr-source").unwrap();
    let revision = fixture.runtime.state_revision();
    fixture
        .runtime
        .update_pull_request_task_source(
            "pr-source",
            view.configuration.name.clone(),
            false,
            view.configuration.tracked_branches.clone(),
            "review",
            5,
            300,
            view.configuration.generation,
            revision,
            50,
            None,
            None,
        )
        .unwrap();
    fixture.agent_verdict_unchecked();
    let host = FakeHost::default();
    assert_eq!(fixture.pass(&host, NOW + 100), 0);
}

impl Fixture {
    /// A verdict recorded directly, for a source whose automation is off.
    fn agent_verdict_unchecked(&mut self) {
        self.deterministic_verdict("pr-open", "routine-pr", PlaybookStepVerdict::Passed);
    }
}

#[test]
fn a_task_store_deletion_removes_its_record() {
    let mut fixture = Fixture::new(true);
    let host = FakeHost::default();
    fixture.pass(&host, NOW);
    assert!(fixture.record().is_some());
    let runtime = &mut fixture.runtime;
    runtime
        .store
        .delete_task(&runtime.write_authority, "pr-task")
        .unwrap();
    assert!(fixture.record().is_none());
    let pass = fixture.runtime.prepare_verdict_publication_pass(NOW + 10);
    assert!(pass.is_empty());
    assert!(
        fixture
            .runtime
            .task_source_runtime
            .verdict_publications
            .is_empty()
    );
}

#[test]
fn a_link_is_written_only_for_its_own_validated_pull_request() {
    let link = |url: &str, external_id: &str| IssueLink {
        task_id: "t".into(),
        provider: IssueLinkProvider::PullRequest,
        external_ref: "acme/widgets#7".into(),
        source_id: Some("pr-source".into()),
        external_id: Some(external_id.into()),
        external_updated_at: None,
        url: Some(url.into()),
        sync_authority: termloop_domain::IssueLinkSyncAuthority::None,
        head_oid: None,
        pull_request_closed_unmerged: false,
    };
    assert_eq!(
        link_pull_request(&link("https://github.com/acme/widgets/pull/7", "7")),
        Some((
            GitHubRepository {
                owner: "acme".into(),
                name: "widgets".into()
            },
            7
        ))
    );
    for (url, id) in [
        ("https://github.com/acme/widgets/pull/7", "8"),
        ("https://github.com/acme/widgets/pull/7", "0"),
        ("https://github.com/acme/widgets/pull/7", "7a"),
        ("https://github.com/acme/wid gets/pull/7", "7"),
        ("https://github.com/acme/../pull/7", "7"),
        ("https://evil.test/acme/widgets/pull/7", "7"),
    ] {
        assert_eq!(link_pull_request(&link(url, id)), None, "{url} {id}");
    }
}

#[test]
fn retry_delays_grow_and_are_bounded() {
    let permission = VerdictPublicationFailure::PermissionDenied;
    assert_eq!(retry_delay_ms(permission, 1), 60_000);
    assert_eq!(retry_delay_ms(permission, 2), 120_000);
    assert_eq!(retry_delay_ms(permission, 40), RETRY_MAX_MS);
    assert_eq!(
        retry_delay_ms(VerdictPublicationFailure::RateLimited, 1),
        RETRY_RATE_LIMITED_MS
    );
}

// A pull request merged before a refresh saw its last commit.

const MERGE_RESULT: &str = "cccccccccccccccccccccccccccccccccccccccc";

/// The landing host of a refresh that finds pull request 7 merged into
/// `main` with `head` as its final head commit.
struct MergedSeven {
    head: &'static str,
}

impl crate::task_source::pull_request_landing::PullRequestLandingHost for MergedSeven {
    fn merges(
        &self,
        _repository: &GitHubRepository,
        _base_branches: &[String],
        numbers: &[u64],
    ) -> Result<termloop_providers::TrackedBranchMerges, termloop_providers::ProviderFailure> {
        let merged = termloop_providers::MergedPullRequest {
            number: 7,
            base_branch: "main".into(),
            head_branch: "feature/7".into(),
            cross_repository: false,
            head_repository: "acme/widgets".into(),
            merge_commit_oid: MERGE_RESULT.into(),
            head_oid: self.head.into(),
            merged_at_epoch_ms: NOW + 50,
            opened_by: None,
        };
        Ok(termloop_providers::TrackedBranchMerges {
            merged: vec![merged.clone()],
            followed: numbers
                .iter()
                .filter(|number| **number == 7)
                .map(|number| {
                    (
                        *number,
                        termloop_providers::FollowedPullRequestState::Merged(merged.clone()),
                    )
                })
                .collect(),
        })
    }

    fn compare(
        &self,
        _repository: &GitHubRepository,
        _base: &str,
        _head: &str,
    ) -> Result<termloop_providers::CommitComparison, termloop_providers::ProviderFailure> {
        Err(termloop_providers::ProviderFailure::Offline)
    }
}

impl Fixture {
    /// A refresh that no longer sees pull request 7 open and finds it merged
    /// at `head`.
    fn refresh_merged(&mut self, head: &'static str, at: u64) {
        let source = self
            .runtime
            .store
            .task_source_configurations()
            .iter()
            .find(|source| source.id == "pr-source")
            .unwrap()
            .clone();
        let followed = self.runtime.followed_task_changes(&source);
        let landings = crate::task_source::pull_request_landing::observe_landings(
            &MergedSeven { head },
            &GitHubRepository {
                owner: "acme".into(),
                name: "widgets".into(),
            },
            &source.tracked_branches,
            &followed,
            &std::collections::HashSet::new(),
            0,
            None,
        );
        let plan = self
            .runtime
            .prepare_task_source_refresh("pr-source", source.generation, at)
            .unwrap();
        self.runtime
            .apply_task_source_refresh(
                plan,
                crate::TaskSourceRefreshOutcome::Observed(Box::new(crate::TaskSourceObservation {
                    candidates: vec![],
                    truncated: false,
                    landings: Some(landings),
                    watched: None,
                    changes: None,
                    releases: None,
                    opened: Vec::new(),
                    opened_failure: None,
                })),
                at,
            )
            .unwrap();
    }

    fn link_head(&self) -> Option<String> {
        self.runtime
            .store
            .issue_links()
            .iter()
            .find(|link| link.task_id == "pr-task")
            .unwrap()
            .head_oid
            .clone()
    }

    fn landed_on_main(&self) -> bool {
        self.runtime
            .task_landings("pr-task")
            .iter()
            .any(|landing| landing.branch == "main" && landing.commit_oid == MERGE_RESULT)
    }

    fn position(&self) -> termloop_domain::PlaybookPosition {
        self.runtime.task_playbook_position("pr-task").unwrap().0
    }
}

#[test]
fn a_merge_at_the_reviewed_head_keeps_the_pass_and_lands() {
    let mut fixture = Fixture::new(true);
    fixture.agent_verdict(PlaybookStepVerdict::Passed, "Looks right.", NOW);
    let passed = fixture.first_step();
    fixture.refresh_merged(HEAD_A, NOW + 100);
    assert!(fixture.landed_on_main());
    assert_eq!(fixture.link_head().as_deref(), Some(HEAD_A));
    assert_eq!(fixture.first_step(), passed);
    assert_eq!(fixture.position(), termloop_domain::PlaybookPosition::At(1));
    let host = FakeHost::default();
    fixture.pass(&host, NOW + 200);
    assert!(host.statuses().contains(&(
        "termloop/pr-open".into(),
        HEAD_A.into(),
        CommitStatusState::Success
    )));
}

#[test]
fn a_commit_merged_before_any_refresh_saw_it_is_checked_again() {
    let mut fixture = Fixture::new(true);
    // Commit A is reviewed and passes; its success status is published.
    fixture.agent_verdict(PlaybookStepVerdict::Passed, "Looks right.", NOW);
    assert_eq!(fixture.position(), termloop_domain::PlaybookPosition::At(1));
    let host = FakeHost::default();
    fixture.pass(&host, NOW + 10);

    // Commit B is pushed and merged before the next refresh.
    let at = NOW + 100;
    fixture.refresh_merged(HEAD_B, at);
    // The change did reach main.
    assert!(fixture.landed_on_main());
    // The Task now records the merged head; A's pass no longer counts.
    assert_eq!(fixture.link_head().as_deref(), Some(HEAD_B));
    let released = fixture.first_step();
    assert_eq!(released.verdict, PlaybookStepVerdict::Waiting);
    assert_eq!(released.reviewed_head_oid, None);
    assert_eq!(released.next_attempt_at_epoch_ms, Some(at));
    assert!(released.evidence.contains("aaaaaaa"));
    assert!(released.evidence.contains("bbbbbbb"));
    assert_eq!(fixture.position(), termloop_domain::PlaybookPosition::At(0));

    // GitHub shows the review step pending on the merged head, never a pass.
    let host = FakeHost::default();
    fixture.pass(&host, at + 10);
    let statuses = host.statuses();
    assert!(statuses.contains(&(
        "termloop/pr-open".into(),
        HEAD_B.into(),
        CommitStatusState::Pending
    )));
    assert!(
        !statuses
            .iter()
            .any(|(_, commit, state)| commit == HEAD_B && *state == CommitStatusState::Success)
    );

    // A later refresh asks nothing more and keeps the head.
    fixture.refresh_merged(HEAD_B, at + 20);
    assert_eq!(fixture.first_step(), released);
    assert_eq!(fixture.link_head().as_deref(), Some(HEAD_B));

    // The step is checked for the merged head and the Task walks on.
    let claim = fixture
        .runtime
        .claim_next_playbook_step_or_idle(&fixture.project_id, "merged".into(), at + 30)
        .unwrap();
    let capability = claim.capability.expect("the review step is due again");
    assert_eq!(
        fixture
            .runtime
            .claimed_step_head_oid(&capability)
            .as_deref(),
        Some(HEAD_B)
    );
    fixture
        .runtime
        .report_steward_step_verdicts(
            &capability,
            vec![StewardStepVerdict {
                task_id: "pr-task".into(),
                verdict: PlaybookStepVerdict::Passed,
                evidence: "B is fine.".into(),
                due_in_seconds: None,
                waiting_on: None,
            }],
            "merged-report".into(),
            at + 40,
        )
        .unwrap();
    assert_eq!(
        fixture.first_step().reviewed_head_oid.as_deref(),
        Some(HEAD_B)
    );
    assert_eq!(fixture.position(), termloop_domain::PlaybookPosition::At(1));
}

#[test]
fn the_app_writes_its_own_comment_once_and_a_switch_back_edits_the_old_one() {
    let mut fixture = Fixture::new(true);
    let host = FakeHost::default();
    fixture.pass(&host, NOW);
    assert_eq!(
        fixture
            .record()
            .unwrap()
            .comment_of(VerdictCommentAuthor::Personal),
        Some(9_001)
    );

    // The App was installed: nothing is rewritten for that alone.
    host.actor.replace(Some(Ok(GitHubActor::App(42))));
    assert_eq!(fixture.pass(&host, NOW + 1), 0);

    let mut due = NOW + 10;
    let mut change = |fixture: &mut Fixture, evidence: &str| {
        host.calls.borrow_mut().clear();
        host.actors.borrow_mut().clear();
        fixture.agent_verdict(PlaybookStepVerdict::Waiting, evidence, due);
        fixture.pass(&host, due + 5);
        due = fixture.first_step().next_attempt_at_epoch_ms.unwrap();
        host.calls()
            .into_iter()
            .filter(|call| !matches!(call, Call::Status { .. }))
            .collect::<Vec<_>>()
    };
    let calls = change(&mut fixture, "One.");
    assert!(matches!(&calls[..], [Call::Create { .. }]), "{calls:?}");
    let calls = change(&mut fixture, "Two.");
    assert!(
        matches!(
            &calls[..],
            [Call::Update {
                comment_id: 9_002,
                ..
            }]
        ),
        "{calls:?}"
    );
    assert!(
        host.actors
            .borrow()
            .iter()
            .all(|actor| *actor == GitHubActor::App(42))
    );
    // The App was removed: the personal comment is edited again.
    host.actor.replace(None);
    let calls = change(&mut fixture, "Three.");
    assert!(
        matches!(
            &calls[..],
            [Call::Update {
                comment_id: 9_001,
                ..
            }]
        ),
        "{calls:?}"
    );
    let record = fixture.record().unwrap();
    assert_eq!(
        record.comment_of(VerdictCommentAuthor::App(42)),
        Some(9_002)
    );
    // An account's token is again somebody else, whatever its id.
    host.actor.replace(Some(Ok(GitHubActor::Token(42))));
    let calls = change(&mut fixture, "Four.");
    assert!(matches!(&calls[..], [Call::Create { .. }]), "{calls:?}");
    assert_eq!(
        fixture
            .record()
            .unwrap()
            .comment_of(VerdictCommentAuthor::Account(42)),
        Some(9_003)
    );
}

#[test]
fn an_app_that_cannot_write_is_a_shown_failure_and_nobody_writes_instead() {
    let mut fixture = Fixture::new(true);
    fixture.agent_verdict(PlaybookStepVerdict::Passed, "Reviewed.", NOW);
    // Who acts could not be established.
    let host = FakeHost::default();
    host.actor.replace(Some(Err(GitHubWriteFailure::Provider(
        ProviderFailure::Unauthorized,
    ))));
    fixture.pass(&host, NOW + 10);
    assert!(host.calls().is_empty());
    assert_eq!(
        fixture.source_json()["verdictPublication"]["failureReason"],
        "credentialsInvalid"
    );
    let retry_at = fixture.source_json()["verdictPublication"]["retryAfterEpochMs"]
        .as_u64()
        .unwrap();
    // The App's own write is refused.
    let host = FakeHost::failing(vec![GitHubWriteFailure::PermissionDenied]);
    host.actor.replace(Some(Ok(GitHubActor::App(42))));
    fixture.pass(&host, retry_at);
    assert!(host.calls().is_empty());
    assert_eq!(
        fixture.source_json()["verdictPublication"]["failureReason"],
        "permissionDenied"
    );
}

#[test]
fn the_comment_names_the_steps_agent_and_its_fixers_last_result_for_this_head() {
    let mut fixture = Fixture::new(true);
    let mut playbook = fixture
        .runtime
        .store
        .playbook_for_project(&fixture.project_id)
        .unwrap()
        .clone();
    playbook.revision += 1;
    playbook.milestones[0].team_agent_id = Some("pr-reviewer".into());
    let revision = fixture.runtime.state_revision();
    let runtime = &mut fixture.runtime;
    runtime
        .store
        .set_playbook_configuration(&runtime.write_authority, playbook, revision)
        .unwrap();
    let name = runtime
        .effective_team_agents()
        .into_iter()
        .find(|agent| agent.id == "pr-reviewer")
        .unwrap()
        .name;
    fixture.agent_verdict(PlaybookStepVerdict::Blocked, "It panics.", NOW);

    let mut run = termloop_domain::PlaybookFixerRunRecord {
        id: "run-1".into(),
        project_id: fixture.project_id.clone(),
        task_id: "pr-task".into(),
        milestone_id: "pr-open".into(),
        milestone_title: "Review".into(),
        team_agent_id: "fixer".into(),
        team_agent_name: "Fixer".into(),
        head_commit: HEAD_A.into(),
        attempt: 1,
        started_at_epoch_ms: NOW,
        finished_at_epoch_ms: None,
        outcome: termloop_domain::PlaybookFixerOutcome::InProgress,
        pushed_commit: None,
        summary: None,
        reason: None,
        commands: None,
    };
    let runtime = &mut fixture.runtime;
    runtime
        .store
        .start_playbook_fixer_run(&runtime.write_authority, run.clone(), 2)
        .unwrap();
    let host = FakeHost::default();
    fixture.pass(&host, NOW + 10);
    let description = host.calls().iter().find_map(|call| match call {
        Call::Status { description, .. } => Some(description.clone()),
        _ => None,
    });
    assert_eq!(
        description.unwrap(),
        format!("Blocked by {name}: needs attention")
    );
    let body = |host: &FakeHost| match host.calls().last().cloned() {
        Some(Call::Create { body, .. } | Call::Update { body, .. }) => body,
        other => panic!("the comment is written last: {other:?}"),
    };
    assert!(body(&host).contains(&format!("Blocked by `{name}`, for commit `aaaaaaa`")));
    assert!(!body(&host).contains("Fix by"), "it has no result yet");

    run.outcome = termloop_domain::PlaybookFixerOutcome::NothingPushed;
    run.finished_at_epoch_ms = Some(NOW + 20);
    run.reason = Some("CLAUDE.md is protected".into());
    run.commands = Some(termloop_domain::PlaybookRunCommands {
        ran: 2,
        failed: 1,
        last_exit_code: Some(1),
    });
    let runtime = &mut fixture.runtime;
    runtime
        .store
        .finish_playbook_fixer_run(&runtime.write_authority, run)
        .unwrap();
    let host = FakeHost::default();
    fixture.pass(&host, NOW + 30);
    assert!(
        body(&host).contains(
            "Fix by `Fixer`: pushed nothing, ran 2 commands, 1 did not exit with 0, last exit 1: `CLAUDE.md is protected`"
        ),
        "{}",
        body(&host)
    );
    assert!(host.statuses().is_empty());
    let shown = |head| fixture.runtime.published_fix("pr-task", "pr-open", head);
    assert!(shown(Some(HEAD_A)).is_some());
    assert!(shown(Some(HEAD_B)).is_none(), "it is about another commit");
}

impl Fixture {
    /// Gives the two steps no exits: the first leads to `first`, the second to
    /// `second`.
    fn no_exits(
        &mut self,
        first: termloop_domain::PlaybookNoExit,
        second: termloop_domain::PlaybookNoExit,
    ) {
        let runtime = &mut self.runtime;
        let mut playbook = runtime
            .store
            .playbook_for_project(&self.project_id)
            .unwrap()
            .clone();
        playbook.revision += 1;
        playbook.milestones[0].on_no = first;
        playbook.milestones[1].on_no = second;
        let revision = runtime.state_revision();
        runtime
            .store
            .set_playbook_configuration(&runtime.write_authority, playbook, revision)
            .unwrap();
    }

    fn last_comment(host: &FakeHost) -> String {
        host.calls()
            .into_iter()
            .rev()
            .find_map(|call| match call {
                Call::Create { body, .. } | Call::Update { body, .. } => Some(body),
                Call::Status { .. } => None,
            })
            .expect("a comment was written")
    }
}

/// What each status context shows after `calls`, the newest write last.
fn shown(host: &FakeHost) -> std::collections::BTreeMap<String, (CommitStatusState, String)> {
    host.calls()
        .into_iter()
        .filter_map(|call| match call {
            Call::Status {
                context,
                state,
                description,
                ..
            } => Some((context, (state, description))),
            _ => None,
        })
        .collect()
}

#[test]
fn a_jump_back_says_where_the_task_went_and_the_entered_step_is_pending() {
    use termloop_domain::PlaybookNoExit;
    let mut fixture = Fixture::new(true);
    fixture.no_exits(
        PlaybookNoExit::Stay,
        PlaybookNoExit::GoTo {
            milestone_id: "pr-open".into(),
        },
    );
    let host = FakeHost::default();
    fixture.agent_verdict(PlaybookStepVerdict::Passed, "Looks right.", NOW);
    fixture.pass(&host, NOW + 10);
    fixture.agent_verdict(PlaybookStepVerdict::Blocked, "It broke dev.", NOW + 20);
    assert_eq!(fixture.position(), termloop_domain::PlaybookPosition::At(0));
    fixture.pass(&host, NOW + 30);
    let statuses = shown(&host);
    assert_eq!(statuses["termloop/pr-open"].0, CommitStatusState::Pending);
    let (state, description) = &statuses["termloop/deployed"];
    assert_eq!(*state, CommitStatusState::Failure);
    assert_eq!(description, "Answered no: sent to pr-open completed");
    let comment = Fixture::last_comment(&host);
    assert!(comment.contains("It broke dev."));
    assert!(
        comment.contains("Moved to “pr-open completed”"),
        "{comment}"
    );
    // Nothing is written twice.
    assert_eq!(fixture.pass(&host, NOW + 40), 0);
}

#[test]
fn a_stop_leaves_no_status_pending() {
    use termloop_domain::PlaybookNoExit;
    let mut fixture = Fixture::new(true);
    fixture.no_exits(
        PlaybookNoExit::Stop,
        PlaybookNoExit::GoTo {
            milestone_id: "pr-open".into(),
        },
    );
    let host = FakeHost::default();
    fixture.agent_verdict(PlaybookStepVerdict::Passed, "Looks right.", NOW);
    fixture.pass(&host, NOW + 10);
    fixture.agent_verdict(PlaybookStepVerdict::Waiting, "Not there yet.", NOW + 20);
    fixture.pass(&host, NOW + 30);
    assert_eq!(
        shown(&host)["termloop/deployed"].0,
        CommitStatusState::Pending
    );
    let later = NOW + 86_400_000;
    fixture.agent_verdict(PlaybookStepVerdict::Blocked, "It broke dev.", later);
    fixture.agent_verdict(PlaybookStepVerdict::Blocked, "Wrong approach.", later + 20);
    assert_eq!(
        fixture.position(),
        termloop_domain::PlaybookPosition::Stopped
    );
    fixture.pass(&host, later + 30);
    let statuses = shown(&host);
    assert!(
        statuses
            .values()
            .all(|(state, _)| *state == CommitStatusState::Failure),
        "{statuses:?}"
    );
    assert_eq!(
        statuses["termloop/pr-open"].1,
        "Answered no. Stopped: needs a person"
    );
    assert!(Fixture::last_comment(&host).contains("needs a person"));
}

#[test]
fn turning_independent_lines_on_publishes_nothing_by_itself() {
    let turn_on = |fixture: &mut Fixture| {
        let mut playbook = fixture
            .runtime
            .store
            .playbook_for_project(&fixture.project_id)
            .unwrap()
            .clone();
        playbook.revision += 1;
        playbook.independent_lines = Some(termloop_domain::PlaybookIndependentLines::from(NOW));
        let revision = fixture.runtime.state_revision();
        fixture
            .runtime
            .store
            .set_playbook_configuration(&fixture.runtime.write_authority, playbook, revision)
            .unwrap();
    };
    for publish in [false, true] {
        let mut fixture = Fixture::new(publish);
        fixture.agent_verdict(PlaybookStepVerdict::Passed, "Reviewed.", NOW);
        assert_eq!(fixture.pass(&FakeHost::default(), NOW + 10) > 0, publish);
        turn_on(&mut fixture);
        let host = FakeHost::default();
        assert_eq!(fixture.pass(&host, NOW + 100_000), 0);
        assert!(host.calls().is_empty());
    }
}

#[test]
fn nothing_is_published_while_the_developer_is_off() {
    use crate::task_source::developers::tests::{AUTHOR, only_the_author, switch};
    let mut fixture = Fixture::new(true);
    only_the_author(&mut fixture.runtime, &fixture.root, NOW);
    fixture.agent_verdict(PlaybookStepVerdict::Blocked, "Broken.", NOW + 10);
    switch(&mut fixture.runtime, AUTHOR, false, NOW + 20);
    let host = FakeHost::default();
    assert_eq!(fixture.pass(&host, NOW + 30), 0);
    assert!(host.calls().is_empty());
    // The pull request is open: it goes on where it stood.
    switch(&mut fixture.runtime, AUTHOR, true, NOW + 40);
    assert!(fixture.pass(&host, NOW + 50) > 0);
}

#[test]
fn nothing_is_published_late_about_a_pull_request_that_merged_while_off() {
    use crate::task_source::developers::tests::{AUTHOR, only_the_author, switch};
    let mut fixture = Fixture::new(true);
    only_the_author(&mut fixture.runtime, &fixture.root, NOW);
    fixture.agent_verdict(PlaybookStepVerdict::Blocked, "Broken.", NOW + 10);
    switch(&mut fixture.runtime, AUTHOR, false, NOW + 20);
    fixture.refresh_merged(HEAD_A, NOW + 60);
    assert!(fixture.landed_on_main(), "what GitHub says is recorded");
    switch(&mut fixture.runtime, AUTHOR, true, NOW + 70);
    let host = FakeHost::default();
    assert_eq!(fixture.pass(&host, NOW + 80), 0);
    assert!(host.calls().is_empty());
}
