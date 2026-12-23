use std::cell::RefCell;

use serde_json::{Value, json};
use termloop_domain::{PlaybookNoExit, PlaybookPosition, PlaybookStepVerdict};

use super::*;
use crate::companion_integrations::playbook_runtime::StewardStepVerdict;
use crate::companion_integrations::playbook_runtime::tests::{
    HEAD_A, HEAD_B, import_pull_request_task, pipeline_runtime_with_steward,
    refresh_pull_request_seven,
};

const NOW: u64 = 1_000_000;
const APP: u64 = 42;
const HOUR: u64 = 60 * 60_000;

/// A fake GitHub that keeps the comments it was sent, whatever it answers.
struct FakeHost {
    comments: RefCell<Vec<(String, u64, String)>>,
    creates: RefCell<usize>,
    /// Answers of the next creates: the failure, and whether it was posted.
    failures: RefCell<Vec<(GitHubWriteFailure, bool)>>,
    search: RefCell<Option<GitHubWriteFailure>>,
    actor: RefCell<GitHubActor>,
}

impl Default for FakeHost {
    fn default() -> Self {
        Self {
            comments: RefCell::default(),
            creates: RefCell::default(),
            failures: RefCell::default(),
            search: RefCell::default(),
            actor: RefCell::new(GitHubActor::App(APP)),
        }
    }
}

impl PlaybookActionHost for FakeHost {
    fn write_actor(
        &self,
        _repository: &GitHubRepository,
    ) -> Result<GitHubActor, GitHubWriteFailure> {
        Ok(*self.actor.borrow())
    }

    fn create_comment(
        &self,
        actor: GitHubActor,
        repository: &GitHubRepository,
        number: u64,
        body: &str,
    ) -> Result<u64, GitHubWriteFailure> {
        assert_eq!(actor, *self.actor.borrow());
        assert_ne!(actor, GitHubActor::Personal);
        *self.creates.borrow_mut() += 1;
        let mut failures = self.failures.borrow_mut();
        let failure = (!failures.is_empty()).then(|| failures.remove(0));
        if failure.is_none_or(|(_, posted)| posted) {
            self.comments.borrow_mut().push((
                format!("{}/{}", repository.owner, repository.name),
                number,
                body.into(),
            ));
        }
        match failure {
            Some((failure, _)) => Err(failure),
            None => Ok(self.comments.borrow().len() as u64),
        }
    }

    fn find_comment(
        &self,
        actor: GitHubActor,
        _repository: &GitHubRepository,
        _number: u64,
        marker: &str,
        _since_epoch_ms: u64,
    ) -> Result<Option<u64>, GitHubWriteFailure> {
        assert_eq!(actor, *self.actor.borrow());
        assert_ne!(actor, GitHubActor::Personal);
        if let Some(failure) = *self.search.borrow() {
            return Err(failure);
        }
        Ok(self
            .comments
            .borrow()
            .iter()
            .position(|(_, _, body)| body.starts_with(marker))
            .map(|index| index as u64 + 1))
    }
}

struct Fixture {
    runtime: CoreRuntime,
    root: std::path::PathBuf,
    project: String,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.root).ok();
    }
}

fn comment(text: &str) -> Vec<PlaybookStepAction> {
    vec![PlaybookStepAction::Comment { text: text.into() }]
}

impl Fixture {
    /// Pull request 7 at `HEAD_A`, standing at a step that comments on both
    /// answers and stops on a no.
    fn new() -> Self {
        let (mut runtime, root, project) = pipeline_runtime_with_steward(false);
        import_pull_request_task(&mut runtime, &root, &project, Some(HEAD_A));
        let mut fixture = Self {
            runtime,
            root,
            project,
        };
        fixture.publish(true);
        fixture.change_step(|step| {
            step.on_no = PlaybookNoExit::Stop;
            step.on_yes_actions = comment("{{step}}: {{answer}}, thanks @octocat");
            step.on_no_actions = comment("Please look again.");
        });
        fixture
    }

    fn change_step(&mut self, change: impl Fn(&mut termloop_domain::PlaybookMilestone)) {
        let mut playbook = self
            .runtime
            .store
            .playbook_for_project(&self.project)
            .unwrap()
            .clone();
        playbook.revision += 1;
        change(&mut playbook.milestones[0]);
        let revision = self.runtime.state_revision();
        self.runtime
            .store
            .set_playbook_configuration(&self.runtime.write_authority, playbook, revision)
            .unwrap();
    }

    fn publish(&mut self, publish: bool) {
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
                Some(publish),
                None,
            )
            .unwrap();
    }

    fn answer(&mut self, verdict: PlaybookStepVerdict, at: u64) {
        let capability = self
            .runtime
            .claim_next_playbook_step_or_idle(&self.project, format!("check-{at}"), at)
            .unwrap()
            .capability
            .expect("the pull-request Task is due");
        self.runtime
            .report_steward_step_verdicts(
                &capability,
                vec![StewardStepVerdict {
                    task_id: "pr-task".into(),
                    verdict,
                    evidence: "Read it.".into(),
                    due_in_seconds: None,
                    waiting_on: None,
                }],
                format!("report-{at}"),
                at + 1,
            )
            .unwrap();
    }

    /// One try at `at`; whether anything was due.
    fn round(&mut self, host: &FakeHost, at: u64) -> bool {
        let Some(plan) = self.runtime.plan_next_playbook_action(at) else {
            return false;
        };
        let outcome = plan.execute_with(host);
        self.runtime.settle_playbook_action(&plan, outcome, at);
        true
    }

    /// What a daemon started again finds.
    fn restart(&mut self) {
        self.runtime.store = termloop_store::Store::open(self.root.join("state.json")).unwrap();
    }

    fn view(&self) -> Value {
        self.runtime
            .playbook_runtime(json!({"projectId": self.project}))
            .unwrap()
    }

    fn run(&self) -> Value {
        self.view()["actionRuns"][0].clone()
    }

    fn position(&self) -> PlaybookPosition {
        self.runtime.task_playbook_position("pr-task").unwrap().0
    }
}

#[test]
fn an_answer_posts_the_admins_comment_once_as_the_app() {
    let mut fixture = Fixture::new();
    let host = FakeHost::default();
    assert!(fixture.view().get("actionRuns").is_none());
    fixture.answer(PlaybookStepVerdict::Waiting, NOW);
    assert!(fixture.view().get("actionRuns").is_none());
    let title = fixture
        .runtime
        .store
        .playbook_for_project(&fixture.project)
        .unwrap()
        .milestones[0]
        .title
        .clone();
    fixture.answer(PlaybookStepVerdict::Passed, NOW + 10 * HOUR);
    assert_eq!(fixture.run()["state"], "waiting");
    fixture.restart();
    assert!(fixture.round(&host, NOW + 10 * HOUR));
    let posted = host.comments.borrow().clone();
    assert_eq!(posted.len(), 1);
    assert_eq!((posted[0].0.as_str(), posted[0].1), ("acme/widgets", 7));
    let (marker, text) = posted[0].2.split_once('\n').unwrap();
    assert!(marker.starts_with("<!-- termloop-action:"));
    assert_eq!(text, format!("{title}: yes, thanks @octocat"));
    let run = fixture.run();
    assert_eq!(run["state"], "done");
    assert_eq!(run["answer"], "yes");
    assert_eq!(run["headCommit"], HEAD_A);
    assert_eq!(run["commentId"], 1);
    fixture.restart();
    assert!(!fixture.round(&host, NOW + 100 * HOUR));
}

#[test]
fn a_no_that_is_repeated_for_the_same_commit_acts_once() {
    let mut fixture = Fixture::new();
    fixture.change_step(|step| step.on_no = PlaybookNoExit::default());
    let host = FakeHost::default();
    fixture.answer(PlaybookStepVerdict::Blocked, NOW);
    assert!(fixture.round(&host, NOW));
    fixture.answer(PlaybookStepVerdict::Blocked, NOW + 10 * HOUR);
    assert!(!fixture.round(&host, NOW + 10 * HOUR));
    assert_eq!(host.comments.borrow().len(), 1);
    // Another commit is another answer.
    refresh_pull_request_seven(
        &mut fixture.runtime,
        &fixture.root,
        Some(HEAD_B),
        2_000,
        NOW + 11 * HOUR,
    );
    fixture.answer(PlaybookStepVerdict::Blocked, NOW + 30 * HOUR);
    assert!(fixture.round(&host, NOW + 30 * HOUR));
    assert_eq!(host.comments.borrow().len(), 2);
}

#[test]
fn a_call_with_no_clear_answer_is_looked_up_and_never_repeated_blindly() {
    let offline = GitHubWriteFailure::Provider(ProviderFailure::Offline);
    let mut fixture = Fixture::new();
    let host = FakeHost::default();
    host.failures.borrow_mut().push((offline, true));
    fixture.answer(PlaybookStepVerdict::Passed, NOW);
    assert!(fixture.round(&host, NOW));
    assert_eq!(fixture.run()["state"], "waiting");
    assert_eq!(fixture.run()["reason"], "providerUnavailable");
    // As long as nobody can say, nothing is posted.
    *host.search.borrow_mut() = Some(offline);
    assert!(fixture.round(&host, NOW + HOUR));
    assert_eq!(*host.creates.borrow(), 1);
    *host.search.borrow_mut() = None;
    fixture.restart();
    assert!(fixture.round(&host, NOW + 2 * HOUR));
    assert_eq!(*host.creates.borrow(), 1);
    assert_eq!(fixture.run()["state"], "done");
}

#[test]
fn a_daemon_that_stops_during_the_call_finds_the_comment_again() {
    let mut fixture = Fixture::new();
    let host = FakeHost::default();
    fixture.answer(PlaybookStepVerdict::Passed, NOW);
    let plan = fixture.runtime.plan_next_playbook_action(NOW).unwrap();
    plan.execute_with(&host);
    fixture.restart();
    assert!(!fixture.round(&host, NOW + 1), "it does not spin");
    assert!(fixture.round(&host, NOW + HOUR));
    assert_eq!(*host.creates.borrow(), 1);
    assert_eq!(fixture.run()["commentId"], 1);

    // It stopped before the call: the search says so and it is posted.
    let mut fixture = Fixture::new();
    let host = FakeHost::default();
    fixture.answer(PlaybookStepVerdict::Passed, NOW);
    fixture.runtime.plan_next_playbook_action(NOW).unwrap();
    fixture.restart();
    assert!(fixture.round(&host, NOW + HOUR));
    assert_eq!(*host.creates.borrow(), 1);
    assert_eq!(fixture.run()["state"], "done");
}

#[test]
fn a_failing_comment_is_given_up_and_leaves_the_route_alone() {
    let mut fixture = Fixture::new();
    let host = FakeHost::default();
    *host.failures.borrow_mut() = vec![(GitHubWriteFailure::PermissionDenied, false); 50];
    fixture.answer(PlaybookStepVerdict::Blocked, NOW);
    assert_eq!(fixture.position(), PlaybookPosition::Stopped);
    let answers = fixture.runtime.store.playbook_step_progress().to_vec();
    for hour in 0..40 {
        fixture.round(&host, NOW + hour * HOUR);
    }
    assert_eq!(
        *host.creates.borrow(),
        VERDICT_PUBLICATION_ATTEMPTS_MAX as usize
    );
    assert_eq!(fixture.run()["state"], "failed");
    assert_eq!(fixture.run()["reason"], "permissionDenied");
    assert_eq!(fixture.position(), PlaybookPosition::Stopped);
    assert_eq!(fixture.runtime.store.playbook_step_progress(), answers);

    // Never knowing whether it was posted is its own reason.
    let mut fixture = Fixture::new();
    let host = FakeHost::default();
    let timeout = GitHubWriteFailure::Provider(ProviderFailure::Timeout);
    host.failures.borrow_mut().push((timeout, true));
    *host.search.borrow_mut() = Some(timeout);
    fixture.answer(PlaybookStepVerdict::Passed, NOW);
    for hour in 0..40 {
        fixture.round(&host, NOW + hour * HOUR);
    }
    assert_eq!(*host.creates.borrow(), 1);
    assert_eq!(fixture.run()["reason"], "outcomeUnknown");
}

#[test]
fn without_publishing_or_the_app_it_waits_and_nobody_else_writes() {
    let mut fixture = Fixture::new();
    fixture.publish(false);
    let host = FakeHost::default();
    fixture.answer(PlaybookStepVerdict::Passed, NOW);
    assert!(!fixture.round(&host, NOW));
    assert_eq!(fixture.run()["reason"], "publishingOff");
    fixture.publish(true);
    *host.actor.borrow_mut() = GitHubActor::Personal;
    // More often than there are attempts: waiting spends none.
    for round in 0..10 {
        assert!(fixture.round(&host, NOW + round * HOUR));
        assert_eq!(fixture.run()["state"], "waiting");
        assert_eq!(fixture.run()["reason"], "githubAppNotInstalled");
    }
    assert_eq!(*host.creates.borrow(), 0);
    // An access token an admin stored is enough.
    *host.actor.borrow_mut() = GitHubActor::Token(APP);
    assert!(fixture.round(&host, NOW + 11 * HOUR));
    assert_eq!(fixture.run()["state"], "done");

    let mut fixture = Fixture::new();
    fixture.publish(false);
    fixture.answer(PlaybookStepVerdict::Passed, NOW);
    fixture.round(&host, NOW + 24 * HOUR + 1);
    assert_eq!(fixture.run()["state"], "failed");
    assert_eq!(fixture.run()["reason"], "publishingOff");
}

#[test]
fn what_no_longer_holds_is_not_posted() {
    let host = FakeHost::default();
    let mut fixture = Fixture::new();
    fixture.answer(PlaybookStepVerdict::Passed, NOW);
    fixture.change_step(|step| step.on_yes_actions.clear());
    assert!(!fixture.round(&host, NOW));
    assert_eq!(fixture.run()["reason"], "actionRemoved");

    let mut fixture = Fixture::new();
    fixture.answer(PlaybookStepVerdict::Passed, NOW);
    refresh_pull_request_seven(
        &mut fixture.runtime,
        &fixture.root,
        Some(HEAD_B),
        2_000,
        NOW + 1,
    );
    assert!(!fixture.round(&host, NOW + 2));
    assert_eq!(fixture.run()["reason"], "headMoved");
    assert_eq!(*host.creates.borrow(), 0);
}

#[test]
fn the_update_keeps_replaces_and_refuses_actions() {
    let mut fixture = Fixture::new();
    let update = |fixture: &mut Fixture, change: &dyn Fn(&mut Value)| {
        let get = fixture
            .runtime
            .handle("playbook.get", json!({"projectId": fixture.project}))
            .unwrap();
        let playbook = &get["playbook"];
        let mut draft = json!({
            "projectId": fixture.project,
            "activePipelineName": playbook["activePipelineName"],
            "milestones": playbook["milestones"],
            "savedPipelines": playbook["savedPipelines"],
            "expectedPlaybookRevision": playbook["revision"],
            "expectedRevision": fixture.runtime.state_revision(),
        });
        for step in draft["milestones"].as_array_mut().unwrap() {
            let step = step.as_object_mut().unwrap();
            step.remove("routineId");
        }
        change(&mut draft["milestones"][0]);
        let ids = (0..8).map(|index| format!("new-routine-{index}")).collect();
        fixture.runtime.update_playbook(draft, ids, NOW)
    };
    let actions = |fixture: &Fixture| {
        let step = &fixture
            .runtime
            .store
            .playbook_for_project(&fixture.project)
            .unwrap()
            .milestones[0];
        (step.on_yes_actions.clone(), step.on_no_actions.clone())
    };
    let before = actions(&fixture);
    // A client that does not know the fields changes nothing about them.
    update(&mut fixture, &|step| {
        step.as_object_mut().unwrap().remove("onYesActions");
        step.as_object_mut().unwrap().remove("onNoActions");
        step["title"] = json!("Renamed");
    })
    .unwrap();
    assert_eq!(actions(&fixture), before);
    for (text, said) in [
        ("{{branch}}", "{{branch}}"),
        ("", "onNoActions of step"),
        (&"a".repeat(2_049), "2048"),
    ] {
        let refused = update(&mut fixture, &|step| {
            step["onNoActions"] = json!([{"kind": "comment", "text": text}]);
        })
        .unwrap_err();
        assert!(format!("{refused:?}").contains(said), "{refused:?}");
    }
    assert!(
        update(&mut fixture, &|step| {
            step["onYesActions"] = json!([{"kind": "fix"}]);
        })
        .is_err()
    );
    update(&mut fixture, &|step| {
        step["onYesActions"] = json!([]);
        step["onNoActions"] = json!([{"kind": "comment", "text": "a\r\nb"}]);
    })
    .unwrap();
    assert_eq!(actions(&fixture), (vec![], comment("a\nb")));
}

#[test]
fn a_written_version_of_the_playbook_is_the_whole_of_it() {
    let mut fixture = Fixture::new();
    let target = termloop_domain::ImproverSessionTarget {
        target_kind: termloop_domain::ImproverSessionTargetKind::Playbook,
        target_id: None,
    };
    crate::configuration_version::tests::insert_improver_session(
        &mut fixture.runtime,
        "improver",
        fixture.project.clone(),
        fixture.root.to_str().unwrap(),
        &target,
        "builtin.builder.playbook",
    );
    let version = fixture
        .runtime
        .store
        .active_configuration_version(&fixture.project, &target)
        .unwrap()
        .clone();
    let mut content: Value = serde_json::from_str(&version.content).unwrap();
    let step = content["milestones"][0].as_object_mut().unwrap();
    assert_eq!(step["onNoActions"][0]["text"], "Please look again.");
    step.remove("onYesActions");
    let plan = fixture
        .runtime
        .prepare_improver_configuration_write(
            "improver",
            &target,
            Some(version.id),
            content.to_string(),
            "Fewer comments".into(),
        )
        .unwrap();
    fixture
        .runtime
        .apply_owned_configuration_application(plan, crate::AssistantAvailability::Proven, NOW + 1)
        .unwrap()
        .result
        .unwrap();
    let step = &fixture
        .runtime
        .store
        .playbook_for_project(&fixture.project)
        .unwrap()
        .milestones[0];
    assert!(step.on_yes_actions.is_empty());
    assert_eq!(step.on_no_actions, comment("Please look again."));
}

#[test]
fn a_comment_that_waits_is_dropped_when_its_developer_is_turned_off() {
    use crate::task_source::developers::tests::{AUTHOR, only_the_author, switch};
    let mut fixture = Fixture::new();
    only_the_author(&mut fixture.runtime, &fixture.root, NOW);
    fixture.answer(PlaybookStepVerdict::Passed, NOW + HOUR);
    assert_eq!(fixture.run()["state"], "waiting");
    // Off and on again before the server looked: still not sent late.
    switch(&mut fixture.runtime, AUTHOR, false, NOW + 2 * HOUR);
    switch(&mut fixture.runtime, AUTHOR, true, NOW + 3 * HOUR);
    let host = FakeHost::default();
    assert!(!fixture.round(&host, NOW + 4 * HOUR));
    assert_eq!(fixture.run()["reason"], "noLongerNeeded");
    assert!(!fixture.round(&host, NOW + 100 * HOUR));
    assert_eq!(*host.creates.borrow(), 0);
}
