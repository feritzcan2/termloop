//! What the server records of a refresh's matches, how a "reached branch"
//! step answers from it, and the one agent run in between.

use std::path::PathBuf;

use serde_json::{Value, json};
use termloop_domain::{
    PlaybookChangePath, PlaybookDeterministicCheck, PlaybookDeterministicCheckKind,
    PlaybookPosition, PlaybookStepProgress, PlaybookStepVerdict, TaskLanding, TaskStatus,
};
use termloop_providers::{
    PullRequestAuthorAssociation as Association, TrackedBranchPullRequestList,
};

use super::super::ChangePullRequestObservation;
use super::*;
use crate::companion_integrations::playbook_deterministic::DeterministicStepOutcome;
use crate::companion_integrations::playbook_runtime::tests::{
    HEAD_A, HEAD_B, pipeline_runtime, pull_request_seven,
};
use crate::companion_integrations::tracker_runtime::StewardRoutineClaim;
use crate::runtime::playbook_evaluation::workspace::tests::{claim, lease_for_test};
use crate::session_launch::{AgentLaunchPlan, AgentMcpRole, PlaybookEvaluationLaunch};
use crate::task_source::pull_request::tests::tracked;
use crate::task_source::pull_request::{
    listed_pull_requests, listed_releases, pull_request_candidates,
};
use crate::{
    CoreError, CoreRuntime, PullRequestLandingObservation, TaskSourceObservation,
    TaskSourceRefreshOutcome,
};

const SECOND_A: &str = "cccccccccccccccccccccccccccccccccccccccc";
const SECOND_B: &str = "dddddddddddddddddddddddddddddddddddddddd";
const MERGE_ONE: &str = "1111111111111111111111111111111111111111";
const MERGE_TWO: &str = "2222222222222222222222222222222222222222";

/// A Project whose changes go from `main` to `master` in a pull request of
/// their own, and whose one open Task follows pull request 7.
struct Walk {
    runtime: CoreRuntime,
    root: PathBuf,
    project: String,
    checks: u32,
}

impl Drop for Walk {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn now() -> u64 {
    termloop_platform::current_epoch_ms()
}

impl Walk {
    fn new(path: Option<PlaybookChangePath>) -> Self {
        let (mut runtime, root, project) = pipeline_runtime();
        runtime.configure_agent_observations(crate::test_agent_observation_transport(root.clone()));
        for task_id in ["task-1", "task-2"] {
            runtime
                .store
                .set_task_status(&runtime.write_authority, task_id, TaskStatus::Closed, 2)
                .unwrap();
        }
        let mut playbook = runtime
            .store
            .playbook_for_project(&project)
            .unwrap()
            .clone();
        playbook.change_path = path;
        playbook.revision += 1;
        playbook.milestones[0].deterministic_check = Some(PlaybookDeterministicCheck {
            kind: PlaybookDeterministicCheckKind::ChangeReachedBranch,
            base_branch: Some("master".into()),
        });
        let revision = runtime.state_revision();
        runtime
            .store
            .set_playbook_configuration(&runtime.write_authority, playbook, revision)
            .unwrap();
        let revision = runtime.state_revision();
        runtime
            .create_pull_request_task_source(
                "pr-source".into(),
                &project,
                "Team pull requests".into(),
                vec!["main".into(), "master".into()],
                "review",
                5,
                300,
                revision,
                10,
                false,
                false,
            )
            .unwrap();
        let mut walk = Self {
            runtime,
            root,
            project,
            checks: 0,
        };
        walk.refresh(HEAD_A, None, None);
        walk.import("7", "pr-task").unwrap();
        walk
    }

    /// One refresh with pull request 7 at `head`, and 8 to `master` listed.
    fn refresh(
        &mut self,
        head: &str,
        landings: Option<PullRequestLandingObservation>,
        changes: Option<ChangePullRequestObservation>,
    ) {
        let mut observed = pull_request_seven(&self.root, Some(head), 1_007);
        let mut second = observed.candidates[0].clone();
        second.external_id = "8".into();
        second.external_ref = "acme/widgets#8".into();
        second.url = "https://github.com/acme/widgets/pull/8".into();
        let facts = second.pull_request.as_mut().unwrap();
        facts.number = 8;
        facts.base_branch = "master".into();
        facts.head.name = "master/7".into();
        facts.head_oid = Some(SECOND_A.into());
        observed.candidates.push(second);
        observed.landings = landings;
        observed.changes = changes;
        self.apply(observed);
    }

    fn apply(&mut self, observed: TaskSourceObservation) {
        let source = self.runtime.task_source_view_by_id("pr-source").unwrap();
        let plan = self
            .runtime
            .prepare_task_source_refresh("pr-source", source.configuration.generation, now())
            .unwrap();
        self.runtime
            .apply_task_source_refresh(
                plan,
                TaskSourceRefreshOutcome::Observed(Box::new(observed)),
                now(),
            )
            .unwrap();
    }

    fn import(&mut self, external_id: &str, task_id: &str) -> Result<String, CoreError> {
        let candidate = self.candidate(external_id);
        let revision = self.runtime.state_revision();
        self.runtime
            .import_task_source_candidate(
                "pr-source",
                external_id,
                candidate.observed_generation,
                candidate.observation_sequence,
                revision,
                task_id.into(),
                30,
            )
            .map(|imported| imported.task["id"].as_str().unwrap().to_owned())
    }

    fn candidate(&self, external_id: &str) -> crate::TaskSourceCandidateView {
        self.runtime
            .task_source_candidates("pr-source")
            .unwrap()
            .into_iter()
            .find(|candidate| candidate.candidate.external_id == external_id)
            .unwrap()
    }

    /// Pull request 7 merged into `main`.
    fn merge_first(&mut self) {
        let landing = TaskLanding {
            task_id: "pr-task".into(),
            branch: "main".into(),
            commit_oid: MERGE_ONE.into(),
            pull_request_number: Some(7),
            landed_at_epoch_ms: 900,
            before_followed: false,
        };
        self.refresh(
            HEAD_A,
            Some(PullRequestLandingObservation {
                landings: vec![landing],
                ..Default::default()
            }),
            None,
        );
    }

    fn found(&mut self, record: TaskChangePullRequest) {
        self.refresh(HEAD_A, None, Some(found(record)));
    }

    /// Claims the step and reads it as the scheduler does.
    fn check(&mut self) -> (StewardRoutineClaim, DeterministicStepOutcome) {
        self.checks += 1;
        let claim = claim(
            &mut self.runtime,
            &self.project,
            &format!("check-{}", self.checks),
        );
        let capability = claim.capability.clone().expect("the step is due");
        let outcome = self.decide(&capability);
        (claim, outcome)
    }

    fn decide(
        &mut self,
        capability: &crate::companion_integrations::tracker_runtime::TrackerCheckCapability,
    ) -> DeterministicStepOutcome {
        let observation = self
            .runtime
            .plan_deterministic_step_check(capability)
            .unwrap()
            .observe();
        self.runtime
            .apply_deterministic_step_check(observation, now())
            .unwrap()
    }

    /// The step answers without an agent.
    fn answered(&mut self) -> PlaybookStepProgress {
        let (_, outcome) = self.check();
        assert!(matches!(outcome, DeterministicStepOutcome::Recorded { .. }));
        self.answer()
    }

    fn answer(&self) -> PlaybookStepProgress {
        self.runtime
            .store
            .playbook_step_progress()
            .iter()
            .find(|answer| answer.task_id == "pr-task" && answer.milestone_id == "pr-open")
            .expect("answered")
            .clone()
    }

    /// The step starts the agent that compares, up to its first word.
    fn compare(&mut self) -> (StewardRoutineClaim, Box<AgentLaunchPlan>) {
        let (mut claim, outcome) = self.check();
        assert!(matches!(outcome, DeterministicStepOutcome::Routine));
        assert!(self.runtime.ask_change_comparison(&mut claim).unwrap());
        lease_for_test(&mut self.runtime, &claim);
        let PlaybookEvaluationLaunch::Fresh { plan, .. } =
            self.runtime.plan_playbook_evaluation(&claim).unwrap()
        else {
            panic!("a fresh agent compares");
        };
        let mut session = self
            .runtime
            .store
            .sessions()
            .iter()
            .find(|session| session.id == "steward-session")
            .unwrap()
            .clone();
        session.id = plan.session_id().to_owned();
        session.process.template_ref = Some("builtin.agent.playbook-evaluator".into());
        session.launch_selection.permission = "plan".into();
        session.runtime_epoch = plan.runtime_epoch();
        self.runtime
            .store
            .insert_session(&self.runtime.write_authority, session)
            .unwrap();
        self.runtime.mcp_authorizer.register(
            plan.session_id().to_owned(),
            plan.runtime_epoch(),
            AgentMcpRole::PlaybookEvaluator {
                check_id: claim.capability.as_ref().unwrap().check_id.clone(),
            },
            format!("token-{}", self.checks),
        );
        (claim, plan)
    }

    fn report(&mut self, verdict: PlaybookStepVerdict, evidence: &str) -> Result<Value, CoreError> {
        let token = format!("token-{}", self.checks);
        self.runtime.read_playbook_evaluation(&token)?;
        self.runtime.complete_playbook_evaluation(
            &token,
            &format!("check-{}", self.checks),
            verdict,
            evidence.into(),
            vec![],
            None,
            None,
            None,
            None,
        )
    }

    /// The step's own wait is over.
    fn wait(&mut self) {
        let routine = self.answer().routine_id;
        self.runtime.release_step_retry_floor(&routine, "pr-task");
        self.runtime
            .nudge_playbook_steps_after(&["pr-task".into()], now(), 0);
    }

    fn landed_on_master(&self) -> Option<&TaskLanding> {
        self.runtime
            .store
            .task_landings()
            .iter()
            .find(|landing| landing.branch == "master")
    }

    fn position(&self) -> PlaybookPosition {
        self.runtime.task_playbook_position("pr-task").unwrap().0
    }

    fn projected(&self) -> Value {
        let task = self
            .runtime
            .store
            .tasks()
            .iter()
            .find(|task| task.id == "pr-task")
            .unwrap();
        self.runtime.task_projection(task).unwrap()
    }
}

#[test]
fn a_path_the_merges_contradict_is_said_until_somebody_counts_or_chooses() {
    const DAY: u64 = 24 * 60 * 60 * 1_000;
    let mut walk = Walk::new(Some(PlaybookChangePath::PullRequestPerChange));
    let start = now();
    let merges = |days: &[u64]| PullRequestLandingObservation {
        merges: days
            .iter()
            .map(|day| crate::task_source::change_path_watch::TrackedMerge {
                base_branch: "master".into(),
                release: true,
                merged_at_epoch_ms: start + day * DAY,
            })
            .collect(),
        ..Default::default()
    };
    let project = walk.project.clone();
    let shown = |walk: &Walk| {
        walk.runtime
            .get_workflow_assistant(serde_json::json!({ "projectId": project }))
            .unwrap()["assistant"]["changePathMismatch"]
            .clone()
    };
    // What merged before the watch began is not held against the path.
    walk.refresh(HEAD_A, Some(merges(&[])), None);
    walk.refresh(HEAD_A, Some(merges(&[1, 2])), None);
    assert!(shown(&walk).is_null());
    walk.refresh(HEAD_A, Some(merges(&[1, 8, 15])), None);
    let mismatch = shown(&walk);
    assert_eq!(mismatch["seems"], "releasePullRequest");
    assert_eq!(
        (&mismatch["branch"], &mismatch["count"]),
        (&"master".into(), &3.into())
    );
    // A refresh that read no merges knows nothing new.
    walk.refresh(HEAD_A, None, None);
    assert!(!shown(&walk).is_null());

    let mut playbook = walk
        .runtime
        .store
        .playbook_for_project(&walk.project)
        .unwrap()
        .clone();
    playbook.change_path = Some(PlaybookChangePath::ReleasePullRequest);
    playbook.revision += 1;
    let revision = walk.runtime.state_revision();
    walk.runtime
        .store
        .set_playbook_configuration(&walk.runtime.write_authority, playbook, revision)
        .unwrap();
    assert!(shown(&walk).is_null());
    walk.refresh(HEAD_A, Some(merges(&[1, 8, 15])), None);
    assert!(shown(&walk).is_null());
}

fn found(record: TaskChangePullRequest) -> ChangePullRequestObservation {
    ChangePullRequestObservation {
        pull_requests: vec![record],
        ..Default::default()
    }
}

fn second(matched_by: ChangePullRequestMatch, whole_change: bool) -> TaskChangePullRequest {
    TaskChangePullRequest {
        task_id: "pr-task".into(),
        number: 8,
        target_branch: "master".into(),
        state: ChangePullRequestState::Open,
        head_oid: SECOND_A.into(),
        matched_by,
        matched_first_head_oid: HEAD_A.into(),
        matched_head_oid: SECOND_A.into(),
        whole_change,
        merge_known: false,
        merge_commit_oid: None,
        merged_at_epoch_ms: None,
        reverted_by_number: None,
        comparison: None,
    }
}

fn merged(mut record: TaskChangePullRequest) -> TaskChangePullRequest {
    record.state = ChangePullRequestState::Merged;
    record.merge_commit_oid = Some(MERGE_TWO.into());
    record.merged_at_epoch_ms = Some(1_000);
    record
}

const PER_CHANGE: Option<PlaybookChangePath> = Some(PlaybookChangePath::PullRequestPerChange);

#[test]
fn a_proven_second_pull_request_joins_the_task_and_lands_it_once_both_merged() {
    let mut walk = Walk::new(PER_CHANGE);
    assert_eq!(walk.candidate("8").state, "new");
    let record = second(ChangePullRequestMatch::Trailer, true);
    walk.found(record.clone());
    // It is the Task's now, and never makes one of its own.
    let candidate = walk.candidate("8");
    assert_eq!(
        (candidate.state, candidate.task_id.as_deref()),
        ("added", Some("pr-task"))
    );
    assert_eq!(walk.import("8", "another").unwrap(), "pr-task");
    let projected = walk.projected();
    let shown = &projected["change_pull_requests"][0];
    assert_eq!(shown["number"], 8);
    assert_eq!(shown["matched_by"], "trailer");
    assert_eq!(shown["state"], "open");
    assert_eq!(shown["proven"], true);
    assert_eq!(shown["url"], "https://github.com/acme/widgets/pull/8");
    assert!(shown.get("comparison").is_none());

    let answer = walk.answered();
    assert_eq!(answer.verdict, PlaybookStepVerdict::Waiting);
    assert!(answer.evidence.contains("PR #8") && answer.evidence.contains("not merged yet"));

    // The second first: the change's own pull request has not merged.
    walk.found(merged(record));
    assert!(walk.landed_on_master().is_none());
    walk.merge_first();
    // A refresh that only sees the first merge settles it too.
    walk.refresh(HEAD_A, None, Some(Default::default()));
    let landing = walk.landed_on_master().unwrap();
    assert_eq!(
        (landing.pull_request_number, landing.commit_oid.as_str()),
        (Some(8), MERGE_TWO)
    );
    let revision = walk.runtime.state_revision();
    walk.refresh(HEAD_A, None, Some(Default::default()));
    assert_eq!(walk.runtime.state_revision(), revision, "nothing to add");
    walk.wait();
    assert_eq!(walk.answered().verdict, PlaybookStepVerdict::Passed);
    assert_eq!(walk.position(), PlaybookPosition::At(1));

    // Taken back: it is not there any more, and the step is open again.
    let mut reverted = merged(second(ChangePullRequestMatch::Trailer, true));
    reverted.reverted_by_number = Some(9);
    walk.found(reverted);
    assert!(walk.landed_on_master().is_none());
    assert_eq!(walk.position(), PlaybookPosition::At(0));
    assert!(walk.answer().evidence.contains("PR #9"));
    assert_eq!(
        walk.projected()["change_pull_requests"][0]["reverted_by_number"],
        9
    );
}

const SEND: &str = "mcp__claude_ai_Chat__send_message";

/// The first step tells somebody through an agent once the change is on
/// `branch`.
fn tell_on(walk: &mut Walk, branch: &str) {
    walk.runtime
        .handle(
            "outsideTool.update",
            serde_json::json!({"allowed": [SEND], "expectedRevision": 0}),
        )
        .unwrap();
    let mut playbook = walk
        .runtime
        .store
        .playbook_for_project(&walk.project)
        .unwrap()
        .clone();
    playbook.revision += 1;
    playbook.milestones[0]
        .deterministic_check
        .as_mut()
        .unwrap()
        .base_branch = Some(branch.into());
    playbook.milestones[0].on_yes_actions = vec![termloop_domain::PlaybookStepAction::Agent(
        termloop_domain::PlaybookAgentAction {
            job_id: None,
            name: "Tell Dana".into(),
            team_agent_id: None,
            instructions: "Write Dana that it arrived.".into(),
            tools: vec![SEND.into()],
            recipient: None,
            outside_services: vec![],
            repository: false,
            continues_step: None,
        },
    )];
    let revision = walk.runtime.state_revision();
    walk.runtime
        .store
        .set_playbook_configuration(&walk.runtime.write_authority, playbook, revision)
        .unwrap();
}

#[test]
fn a_change_that_reached_its_branch_starts_the_steps_agent_action() {
    let mut walk = Walk::new(PER_CHANGE);
    tell_on(&mut walk, "master");
    walk.found(merged(second(ChangePullRequestMatch::Trailer, true)));
    walk.merge_first();
    walk.refresh(HEAD_A, None, Some(Default::default()));
    assert!(walk.runtime.plan_due_outside_actions(now()).0.is_empty());
    assert_eq!(walk.answered().verdict, PlaybookStepVerdict::Passed);
    // No agent judged it, and this source publishes nothing.
    let (plans, _) = walk.runtime.plan_due_outside_actions(now());
    assert_eq!(plans.len(), 1);
    let launch = crate::session_launch::planned_evaluator(&plans[0].1).launch;
    let prompt = launch.delivered_prompt().unwrap();
    assert!(prompt.contains(r#""answer":"yes""#), "{prompt}");
    assert!(prompt.contains(r#""pullRequestNumber":7"#));
    assert_eq!(walk.position(), PlaybookPosition::At(1));
}

#[test]
fn a_pull_request_straight_to_a_later_branch_passes_the_earlier_one_and_tells_nobody() {
    let mut walk = Walk::new(PER_CHANGE);
    tell_on(&mut walk, "main");
    // The change itself has to reach the branch it goes to.
    assert_eq!(walk.answered().verdict, PlaybookStepVerdict::Waiting);
    let past =
        |walk: &Walk, task: &str, branch: &str| walk.runtime.pull_request_past_branch(task, branch);
    assert_eq!(past(&walk, "pr-task", "main"), None);

    // Its first pull request merged before anybody followed it here.
    walk.runtime
        .store
        .set_task_status(
            &walk.runtime.write_authority,
            "pr-task",
            TaskStatus::Closed,
            40,
        )
        .unwrap();
    walk.import("8", "late-task").unwrap();
    assert_eq!(past(&walk, "late-task", "main"), Some("master".to_owned()));
    assert_eq!(past(&walk, "late-task", "master"), None);
    walk.runtime
        .nudge_playbook_steps_after(&["late-task".into()], now(), 0);
    let (_, outcome) = walk.check();
    assert!(matches!(outcome, DeterministicStepOutcome::Recorded { .. }));
    let answer = walk
        .runtime
        .store
        .playbook_step_progress()
        .iter()
        .find(|answer| answer.task_id == "late-task")
        .unwrap();
    assert_eq!(answer.verdict, PlaybookStepVerdict::Passed);
    assert_eq!(
        answer.evidence,
        "PR #8 goes straight to master, so there is no merge into main to wait for."
    );
    assert_eq!(
        walk.runtime.task_playbook_position("late-task").unwrap().0,
        PlaybookPosition::At(1)
    );
    // Nothing merged just now, so there is nothing to tell.
    assert!(walk.runtime.store.playbook_action_runs().is_empty());
}

/// The Project's workflow becomes these steps: a title, the branch it waits
/// for if any, and whether a named person approves it. Each yes tells Dana.
fn walk_through(walk: &mut Walk, steps: &[(&str, Option<&str>, bool)]) {
    tell_on(walk, "main");
    let mut playbook = walk
        .runtime
        .store
        .playbook_for_project(&walk.project)
        .unwrap()
        .clone();
    playbook.revision += 1;
    let template = playbook.milestones[0].clone();
    let routine = walk
        .runtime
        .store
        .tracker_configurations()
        .iter()
        .find(|tracker| tracker.id == template.routine_id)
        .unwrap()
        .clone();
    playbook.milestones = steps
        .iter()
        .map(|(title, branch, approved)| {
            let id = title.to_lowercase().replace(' ', "-");
            let mut routine = routine.clone();
            routine.id = format!("routine-{id}");
            let revision = walk.runtime.state_revision();
            walk.runtime
                .store
                .set_tracker_configuration(&walk.runtime.write_authority, routine, revision)
                .unwrap();
            let mut step = template.clone();
            step.routine_id = format!("routine-{id}");
            step.id = id;
            step.title = (*title).into();
            step.deterministic_check = branch.map(|branch| PlaybookDeterministicCheck {
                kind: PlaybookDeterministicCheckKind::ChangeReachedBranch,
                base_branch: Some(branch.into()),
            });
            if *approved {
                step.gate = termloop_domain::PlaybookGateKind::Human;
                step.approver = Some("Dana".into());
            }
            step
        })
        .collect();
    let revision = walk.runtime.state_revision();
    walk.runtime
        .store
        .set_playbook_configuration(&walk.runtime.write_authority, playbook, revision)
        .unwrap();
}

/// Follows pull request 8, which goes straight to `master`, alone.
fn follow_late(walk: &mut Walk) {
    walk.runtime
        .store
        .set_task_status(
            &walk.runtime.write_authority,
            "pr-task",
            TaskStatus::Closed,
            40,
        )
        .unwrap();
    walk.import("8", "late-task").unwrap();
}

#[test]
fn steps_about_a_landing_that_never_happens_are_passed_without_an_agent_or_an_action() {
    let mut walk = Walk::new(PER_CHANGE);
    walk_through(
        &mut walk,
        &[
            ("Reviewed", None, false),
            ("On main", Some("main"), false),
            ("Deployed", None, false),
            ("Used without errors", None, false),
            ("On master", Some("master"), false),
            ("Released", None, false),
        ],
    );
    follow_late(&mut walk);
    let position = |walk: &Walk| walk.runtime.task_playbook_position("late-task").unwrap().0;
    let advance = |walk: &mut Walk| {
        walk.runtime
            .nudge_playbook_steps_after(&["late-task".into()], now(), 0);
        walk.check().1
    };

    // The review is about the pull request itself and is asked as ever.
    let first = claim(&mut walk.runtime, &walk.project, "review");
    let capability = first.capability.clone().unwrap();
    assert!(
        walk.runtime
            .plan_deterministic_step_check(&capability)
            .is_none()
    );
    walk.runtime
        .tracker_runtime
        .cancel_tracker_check("routine-reviewed");
    let revision = walk.runtime.state_revision();
    let project = walk.project.clone();
    let playbook = walk
        .runtime
        .store
        .playbook_for_project(&project)
        .unwrap()
        .revision;
    walk.runtime
        .set_task_playbook_position(&project, "late-task", 1, playbook, revision, now())
        .unwrap();

    for step in 1..4 {
        assert_eq!(position(&walk), PlaybookPosition::At(step));
        assert!(matches!(
            advance(&mut walk),
            DeterministicStepOutcome::Recorded { .. }
        ));
    }
    for step in ["deployed", "used-without-errors"] {
        let answer = walk
            .runtime
            .store
            .playbook_step_progress()
            .iter()
            .find(|answer| answer.task_id == "late-task" && answer.milestone_id == step)
            .unwrap();
        assert_eq!(answer.verdict, PlaybookStepVerdict::Passed);
        assert_eq!(
            answer.evidence,
            "PR #8 goes straight to master, so it never lands on main and there is nothing to check there."
        );
    }
    assert!(walk.runtime.store.playbook_evaluations().is_empty());
    assert!(walk.runtime.store.playbook_action_runs().is_empty());

    // The branch it does go to is waited for, and what comes after is asked.
    assert_eq!(position(&walk), PlaybookPosition::At(4));
    let past = |walk: &Walk, step: usize| {
        let playbook = walk
            .runtime
            .store
            .playbook_for_project(&walk.project)
            .unwrap();
        walk.runtime
            .pull_request_past_step(&walk.project, "late-task", &playbook.milestones[step])
    };
    assert_eq!(past(&walk, 4), None);
    assert_eq!(past(&walk, 5), None);
    assert_eq!(past(&walk, 2), Some(("main".into(), "master".into())));
}

#[test]
fn a_person_still_approves_and_a_change_that_does_land_is_still_asked_about() {
    let steps = [
        ("On main", Some("main"), false),
        ("Approved", None, true),
        ("Deployed", None, false),
    ];
    let past = |walk: &Walk, task: &str, step: usize| {
        let playbook = walk
            .runtime
            .store
            .playbook_for_project(&walk.project)
            .unwrap();
        walk.runtime
            .pull_request_past_step(&walk.project, task, &playbook.milestones[step])
            .is_some()
    };
    let mut walk = Walk::new(PER_CHANGE);
    walk_through(&mut walk, &steps);
    // Pull request 7 goes to `main`, before and after it is merged.
    assert!(!(0..3).any(|step| past(&walk, "pr-task", step)));
    walk.merge_first();
    assert!(!(0..3).any(|step| past(&walk, "pr-task", step)));
    follow_late(&mut walk);
    assert_eq!(
        [0, 1, 2].map(|step| past(&walk, "late-task", step)),
        [true, false, true]
    );
}

#[test]
fn a_step_after_the_merge_is_given_what_ci_reported_for_the_commit_that_landed() {
    use crate::runtime::playbook_evaluation::commit_ci::tests::{FakeCi, install_ci};
    let mut walk = Walk::new(PER_CHANGE);
    walk_through(
        &mut walk,
        &[("On main", Some("main"), false), ("Deployed", None, false)],
    );
    walk.merge_first();
    let ci = install_ci(&mut walk.runtime, FakeCi::failing_build());
    walk.runtime
        .nudge_playbook_steps_after(&["pr-task".into()], now(), 0);
    walk.check();
    assert_eq!(walk.position(), PlaybookPosition::At(1));
    let asked = claim(&mut walk.runtime, &walk.project, "deployed");
    lease_for_test(&mut walk.runtime, &asked);
    let PlaybookEvaluationLaunch::Fresh { plan, .. } =
        walk.runtime.plan_playbook_evaluation(&asked).unwrap()
    else {
        panic!("an agent answers it");
    };
    // The merge commit, not the pull request's head, `HEAD_A`.
    assert_eq!(plan.evaluator().2.checkout.commit, MERGE_ONE);
    assert_eq!(
        ci.asked.lock().unwrap()[0],
        format!("checks acme/widgets {MERGE_ONE}")
    );
}

#[test]
fn differing_code_is_compared_once_by_a_fresh_read_only_agent() {
    let mut walk = Walk::new(PER_CHANGE);
    // The step's own Team agent, whatever it may use, does not compare.
    let mut playbook = walk
        .runtime
        .store
        .playbook_for_project(&walk.project)
        .unwrap()
        .clone();
    playbook.revision += 1;
    for step in &mut playbook.milestones {
        step.team_agent_id = Some("pr-reviewer".into());
    }
    let revision = walk.runtime.state_revision();
    walk.runtime
        .store
        .set_playbook_configuration(&walk.runtime.write_authority, playbook, revision)
        .unwrap();
    walk.merge_first();
    let record = merged(second(ChangePullRequestMatch::Ticket, false));
    walk.found(record.clone());
    // Merged, but a ticket proves nothing.
    assert!(walk.landed_on_master().is_none());

    walk.runtime.keep_run_history(true);
    let (claim, plan) = walk.compare();
    let (forked, permission, context) = plan.evaluator();
    assert_eq!((forked, permission), (false, "plan"));
    assert!(context.team_agent.is_none());
    assert_eq!(context.checkout.commit, SECOND_A);
    for named in [HEAD_A, SECOND_A, "number 7", "number 8", "`master`"] {
        assert!(context.complete_when.contains(named), "{named}");
    }
    assert!(claim.result["step"].get("onNo").is_none());
    walk.report(
        PlaybookStepVerdict::Passed,
        "aaaaaaa and cccccccc do the same; master lacks the helper, so it is inlined.",
    )
    .unwrap();
    let answer = walk.answer();
    assert_eq!(answer.verdict, PlaybookStepVerdict::Passed);
    assert!(answer.evidence.contains("PR #8"));
    assert!(answer.evidence.contains("compared aaaaaaa with ccccccc"));
    assert!(answer.evidence.contains("inlined"));
    assert_eq!(
        walk.landed_on_master().unwrap().pull_request_number,
        Some(8)
    );
    let projected = walk.projected();
    let comparison = &projected["change_pull_requests"][0]["comparison"];
    assert_eq!(comparison["result"], "same");
    assert_eq!(comparison["second_head_oid"], SECOND_A);

    // It is a run like every other check, and says what was compared.
    let page = walk.runtime.handle("agentRun.list", json!({})).unwrap();
    let row = &page["entries"][0];
    assert_eq!(
        (&row["kind"], &row["result"]),
        (&json!("check"), &json!("yes"))
    );
    let detail = walk
        .runtime
        .handle(
            "agentRun.get",
            json!({"projectId": walk.project, "kind": "check", "id": row["id"]}),
        )
        .unwrap();
    assert!(detail["asked"].as_str().unwrap().contains(SECOND_A));
    assert!(detail["evidence"].as_str().unwrap().contains("inlined"));

    // The next refresh knows nothing of the comparison and keeps it.
    walk.found(record);
    assert_eq!(
        walk.projected()["change_pull_requests"][0]["comparison"]["result"],
        "same"
    );
}

#[test]
fn an_equal_but_open_second_pull_request_waits_for_its_merge_without_another_run() {
    let mut walk = Walk::new(PER_CHANGE);
    walk.merge_first();
    // A trailer without identical code is compared like a ticket.
    let record = second(ChangePullRequestMatch::Trailer, false);
    walk.found(record.clone());
    assert_eq!(walk.projected()["change_pull_requests"][0]["proven"], false);
    walk.compare();
    walk.report(PlaybookStepVerdict::Passed, "The same work.")
        .unwrap();
    assert_eq!(walk.answer().verdict, PlaybookStepVerdict::Waiting);
    walk.found(merged(record));
    assert!(walk.landed_on_master().is_some());
    walk.wait();
    assert_eq!(walk.answered().verdict, PlaybookStepVerdict::Passed);
}

#[test]
fn something_missing_blocks_until_either_pull_request_gets_a_new_commit() {
    let mut walk = Walk::new(PER_CHANGE);
    walk.merge_first();
    let mut record = second(ChangePullRequestMatch::Ticket, false);
    walk.found(record.clone());
    walk.compare();
    walk.report(PlaybookStepVerdict::Blocked, "tax.txt is missing.")
        .unwrap();
    let answer = walk.answer();
    assert_eq!(answer.verdict, PlaybookStepVerdict::Blocked);
    assert!(answer.evidence.contains("tax.txt is missing"));
    // Merging it changes nothing, and nobody is asked again.
    walk.found(merged(record.clone()));
    walk.wait();
    assert_eq!(walk.answered().verdict, PlaybookStepVerdict::Blocked);
    assert!(walk.landed_on_master().is_none());

    // The match has not been computed for the new commit yet.
    record.head_oid = SECOND_B.into();
    walk.found(record.clone());
    walk.wait();
    assert_eq!(walk.answered().verdict, PlaybookStepVerdict::Waiting);
    assert!(
        walk.projected()["change_pull_requests"][0]
            .get("comparison")
            .is_none()
    );
    record.matched_head_oid = SECOND_B.into();
    walk.found(record);
    walk.wait();
    let (_, plan) = walk.compare();
    assert_eq!(plan.evaluator().2.checkout.commit, SECOND_B);
}

#[test]
fn an_agent_that_cannot_tell_leaves_it_to_a_person_and_never_takes_the_no_exit() {
    let mut walk = Walk::new(PER_CHANGE);
    let mut playbook = walk
        .runtime
        .store
        .playbook_for_project(&walk.project)
        .unwrap()
        .clone();
    playbook.revision += 1;
    playbook.milestones[0].on_no = termloop_domain::PlaybookNoExit::Stop;
    let revision = walk.runtime.state_revision();
    walk.runtime
        .store
        .set_playbook_configuration(&walk.runtime.write_authority, playbook, revision)
        .unwrap();
    walk.merge_first();
    walk.found(second(ChangePullRequestMatch::Ticket, false));
    walk.compare();
    walk.report(PlaybookStepVerdict::Waiting, "The helper is generated.")
        .unwrap();
    for _ in 0..2 {
        let answer = walk.answer();
        assert_eq!(answer.verdict, PlaybookStepVerdict::Blocked);
        assert!(answer.evidence.starts_with("A person has to decide"));
        assert_eq!(walk.position(), PlaybookPosition::At(0));
        // Asked again, it says the same without an agent.
        walk.wait();
        walk.answered();
    }
}

#[test]
fn an_answer_for_commits_that_moved_meanwhile_is_refused() {
    let mut walk = Walk::new(PER_CHANGE);
    walk.merge_first();
    let mut record = second(ChangePullRequestMatch::Ticket, false);
    walk.found(record.clone());
    walk.compare();
    record.head_oid = SECOND_B.into();
    record.matched_head_oid = SECOND_B.into();
    walk.found(merged(record));
    assert!(matches!(
        walk.report(PlaybookStepVerdict::Passed, "The same work."),
        Err(CoreError::TrackerReportStale)
    ));
    assert!(walk.landed_on_master().is_none());

    // The same when they move before the agent starts.
    let mut walk = Walk::new(PER_CHANGE);
    walk.merge_first();
    walk.found(second(ChangePullRequestMatch::Ticket, false));
    let (mut claim, _) = walk.check();
    walk.found(second(ChangePullRequestMatch::SameCode, true));
    assert!(!walk.runtime.ask_change_comparison(&mut claim).unwrap());
    assert_eq!(claim.result["status"], "idle");
}

#[test]
fn a_closed_second_pull_request_leaves_the_step_waiting_and_starts_nobody() {
    let mut walk = Walk::new(PER_CHANGE);
    walk.merge_first();
    let mut record = second(ChangePullRequestMatch::Ticket, false);
    record.state = ChangePullRequestState::ClosedUnmerged;
    walk.found(record);
    let answer = walk.answered();
    assert_eq!(answer.verdict, PlaybookStepVerdict::Waiting);
    assert_eq!(
        answer.evidence,
        "The change of PR #7 has not reached master yet."
    );
}

#[test]
fn without_the_path_nothing_is_planned_recorded_or_shown() {
    for path in [None, Some(PlaybookChangePath::SingleBranch)] {
        let mut walk = Walk::new(path);
        let source = walk
            .runtime
            .task_source_view_by_id("pr-source")
            .unwrap()
            .configuration;
        assert!(walk.runtime.change_match_plan(&source).is_none());
        walk.merge_first();
        // One a refresh planned before the path was taken away.
        walk.found(merged(second(ChangePullRequestMatch::Trailer, true)));
        assert!(walk.runtime.store.task_change_pull_requests().is_empty());
        assert!(walk.landed_on_master().is_none());
        assert!(walk.projected().get("change_pull_requests").is_none());
        assert_eq!(walk.candidate("8").state, "new");
        assert_eq!(walk.import("8", "own-task").unwrap(), "own-task");
        let view = walk.runtime.task_source_view_by_id("pr-source").unwrap();
        let shown = crate::task_source_pull_request_view_json(&view);
        assert!(shown.get("releasePullRequests").is_none());
        assert!(shown.get("unmatchedPullRequests").is_none());
    }
}

#[test]
fn an_undecided_one_is_held_and_an_ambiguous_one_says_why_it_joined_nobody() {
    let mut walk = Walk::new(PER_CHANGE);
    walk.refresh(
        HEAD_A,
        None,
        Some(ChangePullRequestObservation {
            undecided: HashSet::from([8]),
            failure: Some(TaskSourceFailure::ProviderUnavailable),
            ..Default::default()
        }),
    );
    assert!(walk.candidate("8").undecided_change);
    assert_eq!(
        walk.runtime
            .task_source_view_by_id("pr-source")
            .unwrap()
            .failure,
        Some(TaskSourceFailure::ProviderUnavailable)
    );
    walk.refresh(
        HEAD_A,
        None,
        Some(ChangePullRequestObservation {
            unmatched: vec![(8, SECOND_A.into(), vec!["pr-task".into(), "task-1".into()])],
            ..Default::default()
        }),
    );
    let candidate = walk.candidate("8");
    assert!(!candidate.undecided_change && candidate.state == "new");
    let reason = |walk: &Walk| {
        let view = walk.runtime.task_source_view_by_id("pr-source").unwrap();
        crate::task_source_pull_request_view_json(&view)["unmatchedPullRequests"][0].clone()
    };
    assert_eq!(reason(&walk)["reason"], "severalTasks");
    assert_eq!(
        reason(&walk)["taskIds"],
        serde_json::json!(["pr-task", "task-1"])
    );
    // It becomes a Task of its own, and the reason stays with it.
    walk.import("8", "own-task").unwrap();
    walk.refresh(HEAD_A, None, Some(Default::default()));
    assert_eq!(reason(&walk)["number"], 8);
}

#[test]
fn a_moved_first_head_makes_the_match_wait_for_the_next_reading() {
    let mut walk = Walk::new(PER_CHANGE);
    walk.found(second(ChangePullRequestMatch::SameCode, true));
    walk.refresh(HEAD_B, None, None);
    assert_eq!(walk.projected()["change_pull_requests"][0]["proven"], false);
    let answer = walk.answered();
    assert_eq!(answer.verdict, PlaybookStepVerdict::Waiting);
    assert!(answer.evidence.contains("not read its newest commits"));
}

#[test]
fn only_trusted_pull_requests_of_the_repository_are_ever_looked_at() {
    let branches = ["main".to_owned(), "master".to_owned()];
    let list = |head: Option<&str>| {
        let of = |number, association, owner, fork| {
            let mut found = tracked(number, association, owner, fork);
            found.summary.base_branch = "master".into();
            found.summary.title = "PAY-79".into();
            found.head_oid = Some(HEAD_A.into());
            if let Some(head) = head {
                found.summary.head_branch = head.into();
            }
            found
        };
        TrackedBranchPullRequestList {
            pull_requests: vec![
                of(1, Association::Member, "acme", false),
                of(2, Association::None, "acme", false),
                of(3, Association::Member, "stranger", true),
                of(4, Association::Contributor, "acme", false),
            ],
            truncated: false,
        }
    };
    let observed =
        pull_request_candidates(&repository(), "/repository", &branches, &[], list(None));
    let numbers = listed_pull_requests(&observed.candidates)
        .iter()
        .map(|listed| listed.number)
        .collect::<Vec<_>>();
    assert_eq!(numbers, [1]);
    let releases = |head| {
        listed_releases(&repository(), &branches, &[], &list(head))
            .iter()
            .map(|listed| (listed.number, listed.from_branch.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(releases(Some("main")), [(1, "main".to_owned())]);
    // An ordinary change and a branch into itself are no release.
    assert!(releases(None).is_empty() && releases(Some("master")).is_empty());
}

#[test]
fn an_archived_task_takes_no_second_pull_request() {
    let mut walk = Walk::new(PER_CHANGE);
    walk.found(second(ChangePullRequestMatch::Trailer, true));
    walk.runtime
        .store
        .set_task_status(
            &walk.runtime.write_authority,
            "pr-task",
            TaskStatus::Closed,
            now(),
        )
        .unwrap();
    let preview = walk
        .runtime
        .handle(
            "task.inspectArchive",
            serde_json::json!({"taskId": "pr-task"}),
        )
        .unwrap();
    walk.runtime
        .handle(
            "task.archive",
            serde_json::json!({
                "taskId": "pr-task",
                "operationId": "archive-operation",
                "archiveTicket": preview["archive_ticket"],
            }),
        )
        .unwrap();
    let source = walk
        .runtime
        .task_source_view_by_id("pr-source")
        .unwrap()
        .configuration;
    let plan = walk.runtime.change_match_plan(&source).unwrap();
    assert!(plan.firsts.is_empty() && plan.known.is_empty());
    // Neither becomes a change of its own again.
    assert!(plan.settled_numbers.contains(&7) && plan.settled_numbers.contains(&8));
}

#[test]
fn open_release_pull_requests_are_shown_as_last_seen_and_gate_nothing() {
    let mut walk = Walk::new(Some(PlaybookChangePath::ReleasePullRequest));
    let release = crate::ReleasePullRequest {
        number: 50,
        title: "Release".into(),
        url: "https://github.com/acme/widgets/pull/50".into(),
        from_branch: "main".into(),
        to_branch: "master".into(),
        head_oid: SECOND_A.into(),
        draft: false,
        task_ids: vec!["pr-task".into()],
        complete: true,
    };
    let observed = |walk: &Walk, releases| TaskSourceObservation {
        releases: Some(crate::ReleasePullRequestObservation {
            releases,
            failure: None,
        }),
        ..pull_request_seven(&walk.root, Some(HEAD_A), 1_007)
    };
    let shown = |walk: &Walk| {
        let view = walk.runtime.task_source_view_by_id("pr-source").unwrap();
        crate::task_source_pull_request_view_json(&view)
    };
    let revision = walk.runtime.state_revision();
    walk.apply(observed(&walk, vec![release]));
    assert_eq!(walk.runtime.state_revision(), revision, "nothing is stored");
    assert_eq!(
        shown(&walk)["releasePullRequests"],
        serde_json::json!([{
            "number": 50,
            "title": "Release",
            "url": "https://github.com/acme/widgets/pull/50",
            "fromBranch": "main",
            "toBranch": "master",
            "headOid": SECOND_A,
            "draft": false,
            "taskIds": ["pr-task"],
            "complete": true,
        }])
    );
    assert!(walk.landed_on_master().is_none());
    walk.apply(observed(&walk, vec![]));
    assert!(shown(&walk).get("releasePullRequests").is_none());
}

#[test]
fn with_independent_lines_a_branch_the_change_goes_past_is_not_started() {
    let mut walk = Walk::new(PER_CHANGE);
    walk.import("8", "straight").unwrap();
    let mut playbook = walk
        .runtime
        .store
        .playbook_for_project(&walk.project)
        .unwrap()
        .clone();
    playbook.revision += 1;
    let branch = |branch: &str| {
        Some(PlaybookDeterministicCheck {
            kind: PlaybookDeterministicCheckKind::ChangeReachedBranch,
            base_branch: Some(branch.into()),
        })
    };
    playbook.milestones[0].deterministic_check = branch("main");
    playbook.milestones[1].deterministic_check = branch("master");
    playbook.independent_lines = Some(termloop_domain::PlaybookIndependentLines::from(500));
    let revision = walk.runtime.state_revision();
    walk.runtime
        .store
        .set_playbook_configuration(&walk.runtime.write_authority, playbook, revision)
        .unwrap();
    let landing = TaskLanding {
        task_id: "straight".into(),
        branch: "master".into(),
        commit_oid: MERGE_ONE.into(),
        pull_request_number: Some(8),
        landed_at_epoch_ms: 900,
        before_followed: false,
    };
    walk.refresh(
        HEAD_A,
        Some(PullRequestLandingObservation {
            landings: vec![landing],
            ..Default::default()
        }),
        None,
    );
    // The first is never asked: the only question left is the later branch.
    let steps = walk.runtime.playbook_automatic_steps_for_task("straight");
    assert_eq!(steps.len(), 1);
    let view = walk
        .runtime
        .playbook_runtime(serde_json::json!({ "projectId": walk.project }))
        .unwrap();
    let lines = view["taskLines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["taskId"] == "straight")
        .unwrap()["lines"]
        .clone();
    assert_eq!(lines[0]["state"], "notStarted");
    assert!(
        !walk
            .runtime
            .store
            .playbook_step_progress()
            .iter()
            .any(|answer| answer.task_id == "straight" && answer.milestone_id == "pr-open")
    );
}
