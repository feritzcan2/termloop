use serde_json::{Value, json};
use termloop_domain::{
    PlaybookActionRun, PlaybookPosition, PlaybookStepAnswer, PlaybookStepVerdict, TaskLanding,
};
use termloop_store::PullRequestLandingUpdate;

use super::super::StewardStepVerdict;
use super::super::exits::tests::{Walk, step};
use super::super::tests::{HEAD_A, HEAD_B, pull_request_seven};
use crate::CoreError;
use crate::companion_integrations::playbook_deterministic::DeterministicStepOutcome;
use PlaybookStepVerdict::{Blocked, Passed, Waiting};

const DAY_MS: u64 = 86_400_000;
/// `Walk` saves its Playbook at one million.
const BEFORE: u64 = 900_000;
const AFTER: u64 = 2_000_000;
const LANDED: &str = "1111111111111111111111111111111111111111";

fn reaches(id: &str, branch: &str, more: Value) -> Value {
    let mut reached = step(id, more);
    reached["deterministicCheck"] = json!({"kind": "changeReachedBranch", "baseBranch": branch});
    reached
}

fn tells(text: &str) -> Value {
    json!({"onYesActions": [{"kind": "comment", "text": text}]})
}

/// review | on main, tells -> verify main | on master, tells -> verify master
fn three_lines() -> Value {
    json!([
        step("review", json!({})),
        reaches("on-main", "main", tells("Merged.")),
        step("verify-main", json!({})),
        reaches("on-master", "master", tells("Released.")),
        step("verify-master", json!({})),
    ])
}

fn lines_on() -> Value {
    json!({"independentLines": true})
}

fn with_lines(milestones: Value) -> Walk {
    let mut walk = Walk::new(milestones.clone());
    walk.save(milestones, lines_on()).unwrap();
    walk
}

fn land(walk: &mut Walk, task_id: &str, branch: &str, at: u64) {
    walk.runtime
        .store
        .apply_pull_request_landing_update(
            &walk.runtime.write_authority,
            PullRequestLandingUpdate {
                landings: vec![TaskLanding {
                    task_id: task_id.into(),
                    branch: branch.into(),
                    commit_oid: LANDED.into(),
                    pull_request_number: Some(7),
                    landed_at_epoch_ms: at,
                    before_followed: false,
                }],
                ..Default::default()
            },
        )
        .unwrap();
}

/// A day later everything due is asked once. Returns the steps an agent was
/// asked, as `task step`; one without a verdict here says "not yet".
pub(crate) fn day(walk: &mut Walk, verdicts: &[(&str, PlaybookStepVerdict)]) -> Vec<String> {
    walk.now += DAY_MS;
    let mut asked = Vec::new();
    let sorted = |mut asked: Vec<String>| {
        asked.sort();
        asked
    };
    for round in 0..200 {
        let id = format!("check-{}-{round}", walk.now);
        let claim = walk
            .runtime
            .claim_next_playbook_step_or_idle(&walk.project, id.clone(), walk.now)
            .unwrap();
        let Some(capability) = claim.capability else {
            return sorted(asked);
        };
        if let Some(plan) = walk.runtime.plan_deterministic_step_check(&capability)
            && let DeterministicStepOutcome::Recorded { .. } = walk
                .runtime
                .apply_deterministic_step_check(plan.observe(), walk.now)
                .unwrap()
        {
            continue;
        }
        let milestone = walk.runtime.claimed_step_milestone_id(&capability).unwrap();
        let task_id = walk.runtime.claimed_step_task_id(&capability).unwrap();
        let verdict = verdicts
            .iter()
            .find(|(step, _)| *step == milestone)
            .map_or(Waiting, |(_, verdict)| *verdict);
        asked.push(format!("{task_id} {milestone}"));
        walk.runtime
            .report_steward_step_verdicts(
                &capability,
                vec![StewardStepVerdict {
                    task_id,
                    verdict,
                    evidence: "What was seen.".into(),
                    due_in_seconds: None,
                    waiting_on: None,
                }],
                format!("report-{id}"),
                walk.now + 1,
            )
            .unwrap();
    }
    panic!("a step is asked without end");
}

fn states_of(walk: &Walk, task_id: &str) -> Vec<String> {
    walk.view()["taskLines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["taskId"] == task_id)
        .unwrap()["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| {
            let state = line["state"].as_str().unwrap();
            line["milestoneId"]
                .as_str()
                .map_or(state.to_owned(), |step| format!("{state} {step}"))
        })
        .collect()
}

fn states(walk: &Walk) -> Vec<String> {
    states_of(walk, "pr-task")
}

fn actions(walk: &Walk) -> Vec<&PlaybookActionRun> {
    walk.runtime.store.playbook_action_runs().iter().collect()
}

#[test]
fn a_change_merged_in_spite_of_a_no_starts_its_next_line_and_acts_once() {
    let mut walk = with_lines(three_lines());
    assert_eq!(states(&walk), ["at review", "notStarted", "notStarted"]);
    assert_eq!(day(&mut walk, &[("review", Blocked)]), ["pr-task review"]);

    land(&mut walk, "pr-task", "main", AFTER);
    // The review of a merged pull request is asked no more and keeps its no.
    assert_eq!(day(&mut walk, &[]), ["pr-task verify-main"]);
    assert_eq!(states(&walk), ["at review", "at verify-main", "notStarted"]);
    // No commit is written for a merged pull request, nor for a branch.
    for step in ["review", "verify-main"] {
        assert!(!walk.runtime.fixer_may_push_for("pr-task", step));
    }
    assert_eq!(walk.position(), PlaybookPosition::At(2));
    let row = &walk.view()["taskLines"][0]["lines"];
    assert_eq!(row[0]["startMilestoneId"], Value::Null);
    assert_eq!(row[1]["startMilestoneId"], "on-main");
    assert_eq!(row[1]["startedAtEpochMs"], AFTER);
    let told = actions(&walk);
    assert_eq!(told.len(), 1);
    assert_eq!(
        (told[0].milestone_id.as_str(), told[0].answer),
        ("on-main", PlaybookStepAnswer::Yes)
    );

    assert_eq!(
        day(&mut walk, &[("verify-main", Passed)]),
        ["pr-task verify-main"]
    );
    // Nothing is asked only to wait for the next branch.
    assert!(day(&mut walk, &[]).is_empty());
    assert_eq!(states(&walk), ["at review", "done", "notStarted"]);
    assert_eq!(actions(&walk).len(), 1);
    // A person still has to say what becomes of the open no.
    assert_eq!(walk.position(), PlaybookPosition::At(0));
    assert_eq!(walk.view()["doneTaskIds"], json!([]));
}

#[test]
fn master_starts_while_main_still_says_no() {
    let mut walk = with_lines(three_lines());
    day(&mut walk, &[("review", Passed)]);
    land(&mut walk, "pr-task", "main", AFTER);
    day(&mut walk, &[("verify-main", Blocked)]);
    // By whatever way it got there: a landing is a landing.
    land(&mut walk, "pr-task", "master", AFTER + 1);
    assert_eq!(
        day(&mut walk, &[("verify-main", Blocked)]),
        ["pr-task verify-main", "pr-task verify-master"]
    );
    assert_eq!(
        states(&walk),
        ["done", "at verify-main", "at verify-master"]
    );
    day(
        &mut walk,
        &[("verify-main", Blocked), ("verify-master", Passed)],
    );
    assert_eq!(states(&walk), ["done", "at verify-main", "done"]);
    // The one position is the furthest line that is not over.
    assert_eq!(walk.position(), PlaybookPosition::At(2));
    day(&mut walk, &[("verify-main", Passed)]);
    assert_eq!(walk.view()["doneTaskIds"], json!(["pr-task"]));
    assert_eq!(actions(&walk).len(), 2);
}

#[test]
fn a_new_commit_restarts_only_the_line_of_the_pull_request() {
    let mut walk = with_lines(json!([
        step("review", json!({})),
        step("tests", json!({})),
        reaches("on-main", "main", json!({})),
        step("verify-main", json!({})),
    ]));
    day(&mut walk, &[("review", Passed), ("tests", Blocked)]);
    // Taken there by another pull request: its own is still open, which only
    // a person can say today.
    let mut passes = walk.runtime.store.playbook_step_progress().to_vec();
    let mut on_main = passes.remove(0);
    let playbook = walk
        .runtime
        .store
        .playbook_for_project(&walk.project)
        .unwrap()
        .clone();
    on_main.milestone_id = "on-main".into();
    on_main.routine_id = playbook.milestones[2].routine_id.clone();
    on_main.verdict = Passed;
    on_main.evaluator = termloop_domain::PlaybookStepEvaluator::User;
    on_main.reviewed_head_oid = None;
    on_main.next_attempt_at_epoch_ms = None;
    on_main.hand_decision = Some(termloop_domain::PlaybookHandDecision::local());
    let revision = walk.runtime.state_revision();
    let project = walk.project.clone();
    walk.runtime
        .store
        .record_playbook_step_progress(
            &walk.runtime.write_authority,
            &project,
            vec![on_main],
            revision,
        )
        .unwrap();
    day(&mut walk, &[("tests", Blocked), ("verify-main", Passed)]);
    assert_eq!(states(&walk), ["at tests", "done"]);

    walk.push(HEAD_B);
    assert_eq!(states(&walk), ["at review", "done"]);
    assert_eq!(day(&mut walk, &[]), ["pr-task review"]);
}

#[test]
fn both_lines_are_asked_in_one_pass_with_one_run_each() {
    let mut walk = with_lines(three_lines());
    day(&mut walk, &[("review", Passed)]);
    land(&mut walk, "pr-task", "main", AFTER);
    land(&mut walk, "pr-task", "master", AFTER);
    let asked = day(&mut walk, &[]);
    assert_eq!(asked, ["pr-task verify-main", "pr-task verify-master"]);
    assert_eq!(
        walk.runtime
            .playbook_automatic_steps_for_task("pr-task")
            .len(),
        2
    );
}

#[test]
fn an_exit_out_of_its_line_is_refused_by_name() {
    let crossing = json!([
        step("review", json!({})),
        reaches("on-main", "main", json!({})),
        step(
            "verify-main",
            json!({"onNo": {"kind": "goTo", "milestoneId": "review"}})
        ),
    ]);
    let mut walk = Walk::new(crossing.clone());
    let refused = walk.save(crossing, lines_on()).unwrap_err();
    assert!(matches!(refused, CoreError::PlaybookExitInvalid(_)));
    assert!(refused.to_string().contains("verify-main step"));
}

#[test]
fn exits_and_stops_stay_within_their_line_and_each_line_keeps_its_path() {
    let steps = json!([
        step("review", json!({"onNo": {"kind": "stop"}})),
        reaches("on-main", "main", json!({})),
        step("verify-main", json!({})),
        step(
            "logs",
            json!({"onNo": {"kind": "goTo", "milestoneId": "verify-main"}})
        ),
    ]);
    let mut walk = with_lines(steps);
    day(&mut walk, &[("review", Blocked)]);
    assert_eq!(states(&walk), ["stopped review", "notStarted"]);
    land(&mut walk, "pr-task", "main", AFTER);
    day(&mut walk, &[("verify-main", Passed)]);
    day(&mut walk, &[("logs", Blocked)]);
    assert_eq!(states(&walk), ["stopped review", "at verify-main"]);
    let paths = walk.runtime.store.playbook_task_routes();
    assert_eq!(paths.len(), 2);
    assert_eq!(
        walk.runtime
            .store
            .playbook_line_route("pr-task", Some("on-main"))
            .unwrap()
            .entries_of("verify-main"),
        2
    );
}

#[test]
fn a_step_sends_a_change_back_within_its_line_only() {
    let mut verify = step("verify-main", json!({}));
    verify["rewind"] = json!({
        "toMilestoneId": "deployed", "when": "The deployment is broken.", "maxTimes": 2,
    });
    let mut walk = with_lines(json!([
        step("review", json!({})),
        reaches("on-main", "main", json!({})),
        step("deployed", json!({})),
        verify,
    ]));
    day(&mut walk, &[("review", Blocked)]);
    land(&mut walk, "pr-task", "main", AFTER);
    day(&mut walk, &[("deployed", Passed)]);
    assert_eq!(states(&walk), ["at review", "at verify-main"]);
    let before = walk.runtime.store.playbook_step_progress().to_vec();

    walk.now += DAY_MS;
    let claim = walk
        .runtime
        .claim_next_playbook_step_or_idle(&walk.project, "back".into(), walk.now)
        .unwrap();
    walk.runtime
        .apply_playbook_step_rewind(
            &claim.capability.unwrap(),
            "pr-task",
            "It does not start.".into(),
            "report-back".into(),
            walk.now + 1,
        )
        .unwrap();
    assert_eq!(states(&walk), ["at review", "at deployed"]);
    let after = walk.runtime.store.playbook_step_progress();
    for kept in before
        .iter()
        .filter(|answer| ["review", "on-main"].contains(&answer.milestone_id.as_str()))
    {
        assert!(after.contains(kept));
    }
}

#[test]
fn a_decision_by_hand_stays_in_its_line_and_starts_none() {
    let mut walk = with_lines(three_lines());
    let decide = |walk: &mut Walk, passed: u64| {
        let playbook = walk
            .runtime
            .store
            .playbook_for_project(&walk.project)
            .unwrap()
            .revision;
        let revision = walk.runtime.state_revision();
        let (project, now) = (walk.project.clone(), walk.now);
        walk.runtime
            .set_task_playbook_position(&project, "pr-task", passed, playbook, revision, now)
    };
    let refused = |outcome: Result<Value, CoreError>, says: &str| {
        let message = outcome.unwrap_err().to_string();
        assert!(message.contains(says), "{message}");
    };
    // Past the end of the review's line, whether or not its step passes.
    refused(decide(&mut walk, 2), "between the steps of the line");
    decide(&mut walk, 1).unwrap();
    assert_eq!(states(&walk), ["done", "notStarted", "notStarted"]);
    refused(decide(&mut walk, 2), "cannot be decided by hand");
    land(&mut walk, "pr-task", "main", AFTER);
    refused(decide(&mut walk, 2), "cannot be decided by hand");
    day(&mut walk, &[("verify-main", Blocked)]);
    refused(decide(&mut walk, 0), "between the steps of the line");
    decide(&mut walk, 3).unwrap();
    assert_eq!(states(&walk), ["done", "done", "notStarted"]);
    refused(decide(&mut walk, 4), "cannot be decided by hand");
}

/// Twenty more changes of the same Project, as pull requests 100 and up.
fn import_twenty(walk: &mut Walk) -> Vec<String> {
    let mut observed = pull_request_seven(&walk.root, Some(HEAD_A), 1_007);
    for number in 100..120_u64 {
        let mut more = observed.candidates[0].clone();
        more.external_id = number.to_string();
        more.external_ref = format!("acme/widgets#{number}");
        more.url = format!("https://github.com/acme/widgets/pull/{number}");
        let facts = more.pull_request.as_mut().unwrap();
        facts.number = number;
        facts.head.name = format!("feature/{number}");
        observed.candidates.push(more);
    }
    let generation = walk
        .runtime
        .task_source_view_by_id("pr-source")
        .unwrap()
        .configuration
        .generation;
    walk.now += DAY_MS;
    let plan = walk
        .runtime
        .prepare_task_source_refresh("pr-source", generation, walk.now)
        .unwrap();
    walk.runtime
        .apply_task_source_refresh(
            plan,
            crate::TaskSourceRefreshOutcome::Observed(Box::new(observed)),
            walk.now,
        )
        .unwrap();
    (100..120)
        .map(|number| {
            let candidate = walk
                .runtime
                .task_source_candidates("pr-source")
                .unwrap()
                .into_iter()
                .find(|candidate| candidate.candidate.external_id == number.to_string())
                .unwrap();
            let revision = walk.runtime.state_revision();
            let task_id = format!("pr-{number}");
            walk.runtime
                .import_task_source_candidate(
                    "pr-source",
                    &number.to_string(),
                    candidate.observed_generation,
                    candidate.observation_sequence,
                    revision,
                    task_id.clone(),
                    30,
                )
                .unwrap();
            task_id
        })
        .collect()
}

#[test]
fn turning_lines_on_does_nothing_for_twenty_changes_merged_before() {
    let mut walk = Walk::new(three_lines());
    let tasks = import_twenty(&mut walk);
    // Their review never passed, so the one chain never saw the merges.
    day(&mut walk, &[("review", Blocked)]);
    for task_id in &tasks {
        land(&mut walk, task_id, "main", BEFORE);
    }
    let answers = walk.runtime.store.playbook_step_progress().to_vec();
    walk.save(three_lines(), lines_on()).unwrap();

    for _ in 0..3 {
        assert_eq!(day(&mut walk, &[("review", Blocked)]), ["pr-task review"]);
    }
    assert!(actions(&walk).is_empty());
    for task_id in &tasks {
        assert_eq!(
            states_of(&walk, task_id),
            ["at review", "notFollowed", "notStarted"]
        );
        // Every answer stays as it was.
        for answer in answers.iter().filter(|answer| answer.task_id == *task_id) {
            assert!(walk.runtime.store.playbook_step_progress().contains(answer));
        }
    }
    // One of them goes on to master: that is news, and only that.
    land(&mut walk, &tasks[0], "master", AFTER);
    let asked = day(&mut walk, &[("review", Blocked)]);
    assert_eq!(asked.len(), 2);
    assert!(asked.contains(&format!("{} verify-master", tasks[0])));
    assert_eq!(actions(&walk).len(), 1);
    assert_eq!(
        states_of(&walk, &tasks[0]),
        ["at review", "notFollowed", "at verify-master"]
    );
    // A landing that is only seen now, but is older, stays old.
    land(&mut walk, &tasks[1], "master", BEFORE);
    assert_eq!(day(&mut walk, &[("review", Blocked)]).len(), 2);
    assert_eq!(actions(&walk).len(), 1);
}

#[test]
fn turning_lines_on_goes_on_where_a_change_stood_and_off_again_does_too() {
    let mut walk = Walk::new(three_lines());
    day(&mut walk, &[("review", Passed)]);
    land(&mut walk, "pr-task", "main", BEFORE);
    day(&mut walk, &[("verify-main", Waiting)]);
    assert_eq!(walk.position(), PlaybookPosition::At(2));
    assert_eq!(actions(&walk).len(), 1);

    walk.save(three_lines(), lines_on()).unwrap();
    assert_eq!(states(&walk), ["done", "at verify-main", "notStarted"]);
    assert_eq!(
        day(&mut walk, &[("verify-main", Passed)]),
        ["pr-task verify-main"]
    );
    assert_eq!(states(&walk), ["done", "done", "notStarted"]);
    assert_eq!(actions(&walk).len(), 1);

    // The server starts again in the middle.
    walk.runtime.store = termloop_store::Store::open(walk.root.join("state.json")).unwrap();
    assert_eq!(states(&walk), ["done", "done", "notStarted"]);
    land(&mut walk, "pr-task", "master", AFTER);
    day(&mut walk, &[]);
    assert_eq!(actions(&walk).len(), 2);

    walk.save(three_lines(), json!({"independentLines": false}))
        .unwrap();
    assert!(walk.view().get("taskLines").is_none());
    assert_eq!(walk.position(), PlaybookPosition::At(4));
    assert_eq!(
        day(&mut walk, &[("verify-master", Passed)]),
        ["pr-task verify-master"]
    );
    assert_eq!(walk.position(), PlaybookPosition::Done);
    assert_eq!(actions(&walk).len(), 2);
    assert!(!walk.state().contains("independentLines"));
    assert!(!walk.state().contains("lineStart"));
}

#[test]
fn turning_lines_off_goes_on_from_the_furthest_line_and_acts_never_twice() {
    let mut walk = with_lines(three_lines());
    day(&mut walk, &[("review", Blocked)]);
    land(&mut walk, "pr-task", "main", AFTER);
    day(&mut walk, &[("verify-main", Passed)]);
    assert_eq!(actions(&walk).len(), 1);
    walk.save(three_lines(), json!({"independentLines": false}))
        .unwrap();
    // The open review stays behind it.
    assert_eq!(walk.position(), PlaybookPosition::At(3));
    assert!(day(&mut walk, &[]).is_empty());
    assert_eq!(actions(&walk).len(), 1);
    // On and off once more changes nothing either.
    walk.save(three_lines(), lines_on()).unwrap();
    assert_eq!(states(&walk)[1..], ["done", "notStarted"]);
    assert!(
        day(&mut walk, &[])
            .iter()
            .all(|asked| asked != "pr-task verify-main")
    );
    assert_eq!(actions(&walk).len(), 1);
}

#[test]
fn a_branch_added_later_is_followed_from_then_on() {
    let two = || {
        json!([
            step("review", json!({})),
            reaches("on-main", "main", tells("Merged.")),
        ])
    };
    let mut walk = with_lines(two());
    day(&mut walk, &[("review", Passed)]);
    land(&mut walk, "pr-task", "main", AFTER);
    land(&mut walk, "pr-task", "master", AFTER);
    day(&mut walk, &[]);
    assert_eq!(walk.view()["doneTaskIds"], json!(["pr-task"]));
    assert_eq!(actions(&walk).len(), 1);

    let revision = walk.runtime.store.playbook_for_project(&walk.project);
    let revision = revision.unwrap().revision;
    let (project, state) = (walk.project.clone(), walk.runtime.state_revision());
    let mut steps = three_lines();
    steps.as_array_mut().unwrap().remove(2);
    walk.runtime
        .update_playbook(
            json!({
                "projectId": project,
                "activePipelineName": "Branching",
                "milestones": steps,
                "savedPipelines": [],
                "expectedPlaybookRevision": revision,
                "expectedRevision": state,
            }),
            (0..8).map(|_| uuid::Uuid::new_v4().to_string()).collect(),
            AFTER + 10,
        )
        .unwrap();
    assert_eq!(states(&walk), ["done", "done", "notFollowed"]);
    assert!(day(&mut walk, &[]).is_empty());
    assert_eq!(actions(&walk).len(), 1);
}

#[test]
fn a_playbook_that_starts_at_a_branch_has_no_line_for_the_pull_request() {
    let mut walk = with_lines(json!([
        reaches("on-main", "main", json!({})),
        step("verify-main", json!({})),
    ]));
    assert!(day(&mut walk, &[]).is_empty());
    assert_eq!(states(&walk), ["notStarted"]);
    land(&mut walk, "pr-task", "main", AFTER);
    assert_eq!(day(&mut walk, &[]), ["pr-task verify-main"]);
}

#[test]
fn a_playbook_that_keeps_one_chain_shows_no_lines_and_keeps_its_setting() {
    let mut walk = Walk::new(three_lines());
    let view = walk.view();
    assert!(view.get("taskLines").is_none());
    assert!(!walk.state().contains("independentLines"));
    // An update that does not say keeps what is set.
    walk.save(three_lines(), lines_on()).unwrap();
    let mut steps = three_lines();
    steps[0]["title"] = json!("Reviewed");
    let saved = walk.save(steps, json!({})).unwrap();
    assert_eq!(saved["playbook"]["independentLines"], true);
}
