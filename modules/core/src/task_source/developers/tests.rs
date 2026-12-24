use serde_json::{Value, json};
use termloop_domain::{PlaybookStepVerdict, TaskLanding};
use termloop_providers::PullRequestOpener;
use termloop_store::{PullRequestLandingUpdate, Store};

use crate::companion_integrations::playbook_runtime::StewardStepVerdict;
use crate::companion_integrations::playbook_runtime::exits::tests::{Walk, step};
use crate::companion_integrations::playbook_runtime::tests::{HEAD_A, HEAD_B, pull_request_seven};
use crate::companion_integrations::tracker_runtime::TrackerCheckCapability;
use crate::{CoreError, CoreRuntime, TaskSourceRefreshOutcome};
use PlaybookStepVerdict::{Blocked, Passed};

const DAY_MS: u64 = 86_400_000;
const TASK: &str = "pr-task";
/// Who opened pull request 7.
pub(crate) const AUTHOR: &str = "octo-cat";

/// Whether the Project of `pr-source` works for chosen developers only.
pub(crate) fn choose_developers(runtime: &mut CoreRuntime, only: bool, now: u64) {
    let source = runtime
        .task_source_view_by_id("pr-source")
        .unwrap()
        .configuration;
    let revision = runtime.state_revision();
    runtime
        .update_pull_request_task_source(
            "pr-source",
            source.name.clone(),
            true,
            source.tracked_branches.clone(),
            "review",
            5,
            300,
            source.generation,
            revision,
            now,
            None,
            Some(only),
        )
        .unwrap();
}

/// One refresh that sees pull request 7 open, by `opener`.
pub(crate) fn see_seven(
    runtime: &mut CoreRuntime,
    root: &std::path::Path,
    opener: Option<&str>,
    now: u64,
) -> bool {
    let mut seen = pull_request_seven(root, Some(HEAD_A), now);
    seen.candidates[0].pull_request.as_mut().unwrap().opened_by =
        opener.map(|login| PullRequestOpener {
            login: login.into(),
            bot: false,
            opened_at_epoch_ms: Some(5),
        });
    let generation = runtime
        .task_source_view_by_id("pr-source")
        .unwrap()
        .configuration
        .generation;
    let plan = runtime
        .prepare_task_source_refresh("pr-source", generation, now)
        .unwrap();
    runtime
        .apply_task_source_refresh(
            plan,
            TaskSourceRefreshOutcome::Observed(Box::new(seen)),
            now,
        )
        .unwrap()
        .developers_changed
}

pub(crate) fn switch(runtime: &mut CoreRuntime, login: &str, enabled: bool, now: u64) -> Value {
    let project = runtime
        .task_source_view_by_id("pr-source")
        .unwrap()
        .configuration
        .project_id;
    runtime
        .set_developer_enabled_at(
            &json!({"projectId": project, "login": login, "enabled": enabled}),
            now,
        )
        .unwrap()
}

/// `pr-source` works for chosen developers only, and pull request 7 is by one
/// who is on since `now`.
pub(crate) fn only_the_author(runtime: &mut CoreRuntime, root: &std::path::Path, now: u64) {
    choose_developers(runtime, true, now);
    see_seven(runtime, root, Some(AUTHOR), now);
    switch(runtime, AUTHOR, true, now);
}

fn comments(text: &str) -> Value {
    json!({"onYesActions": [{"kind": "comment", "text": text}]})
}

fn reaches(id: &str, branch: &str) -> Value {
    let mut reached = step(id, comments("Released."));
    reached["deterministicCheck"] = json!({"kind": "changeReachedBranch", "baseBranch": branch});
    reached
}

/// review, tells -> verify
fn two_steps() -> Value {
    json!([step("review", comments("Good.")), step("verify", json!({}))])
}

/// review | on main, tells -> verify main | on master, tells -> verify master
fn three_lines() -> Walk {
    let steps = json!([
        step("review", json!({})),
        reaches("on-main", "main"),
        step("verify-main", json!({})),
        reaches("on-master", "master"),
        step("verify-master", json!({})),
    ]);
    let mut walk = Walk::new(steps.clone());
    walk.save(steps, json!({"independentLines": true})).unwrap();
    walk
}

/// The Project works for chosen developers only, and knows pull request 7.
fn chosen(mut walk: Walk) -> Walk {
    choose_developers(&mut walk.runtime, true, walk.now);
    see_seven(&mut walk.runtime, &walk.root, Some(AUTHOR), walk.now + 1);
    walk.now += 1;
    walk
}

fn turn(walk: &mut Walk, enabled: bool) -> Value {
    walk.now += 1_000;
    switch(&mut walk.runtime, AUTHOR, enabled, walk.now)
}

fn land(walk: &mut Walk, branch: &str) {
    walk.now += 1_000;
    let update = PullRequestLandingUpdate {
        landings: vec![TaskLanding {
            task_id: TASK.into(),
            branch: branch.into(),
            commit_oid: "1".repeat(40),
            pull_request_number: Some(7),
            landed_at_epoch_ms: walk.now,
            before_followed: false,
        }],
        ..Default::default()
    };
    walk.runtime
        .store
        .apply_pull_request_landing_update(&walk.runtime.write_authority, update)
        .unwrap();
}

/// What is asked by itself a day later.
fn claim(walk: &mut Walk) -> Option<TrackerCheckCapability> {
    walk.now += DAY_MS;
    walk.runtime
        .claim_next_playbook_step_or_idle(&walk.project, format!("check-{}", walk.now), walk.now)
        .unwrap()
        .capability
}

fn report(
    walk: &mut Walk,
    capability: &TrackerCheckCapability,
    verdict: PlaybookStepVerdict,
) -> Value {
    walk.now += 1;
    walk.runtime
        .report_steward_step_verdicts(
            capability,
            vec![StewardStepVerdict {
                task_id: TASK.into(),
                verdict,
                evidence: "What was seen.".into(),
                due_in_seconds: None,
                waiting_on: None,
            }],
            format!("report-{}", walk.now),
            walk.now,
        )
        .unwrap()
}

/// Checks what is due by itself until an agent would be asked: its step.
fn asked(walk: &mut Walk) -> Option<String> {
    for _ in 0..10 {
        let capability = claim(walk)?;
        let step = walk.runtime.claimed_step_milestone_id(&capability).unwrap();
        let Some(plan) = walk.runtime.plan_deterministic_step_check(&capability) else {
            report(walk, &capability, Blocked);
            return Some(step);
        };
        walk.runtime
            .apply_deterministic_step_check(plan.observe(), walk.now)
            .unwrap();
    }
    panic!("a step is asked without end");
}

fn lines(walk: &Walk) -> Vec<String> {
    walk.view()["taskLines"][0]["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| line["state"].as_str().unwrap().to_owned())
        .collect()
}

fn told(walk: &Walk) -> usize {
    walk.runtime.store.playbook_action_runs().len()
}

fn list(walk: &mut Walk) -> Value {
    let project = walk.project.clone();
    walk.runtime
        .handle("developer.list", json!({"projectId": project}))
        .unwrap()
}

#[test]
fn everyone_starts_off_and_turning_one_on_starts_their_open_pull_request() {
    let mut walk = Walk::new(two_steps());
    choose_developers(&mut walk.runtime, true, walk.now);
    // Off at once, before a refresh says whose it is.
    assert_eq!(walk.view()["offTaskIds"], json!([TASK]));
    assert!(claim(&mut walk).is_none());
    let now = walk.now;
    assert!(see_seven(&mut walk.runtime, &walk.root, Some(AUTHOR), now));
    assert!(!see_seven(
        &mut walk.runtime,
        &walk.root,
        Some(AUTHOR),
        now + 1
    ));
    let off = list(&mut walk);
    assert_eq!(off["onlyEnabled"], true);
    assert_eq!(
        off["developers"],
        json!([{
            "login": AUTHOR, "bot": false, "enabled": false,
            "openPullRequests": 1, "lastPullRequestAtEpochMs": 5,
        }])
    );
    assert_eq!(walk.view()["offTaskIds"], json!([TASK]));
    assert!(claim(&mut walk).is_none());

    // Whatever the case, and once.
    let now = walk.now;
    let on = switch(&mut walk.runtime, "OCTO-Cat", true, now);
    assert_eq!(on["developers"][0]["login"], AUTHOR);
    assert_eq!(on["developers"][0]["enabled"], true);
    let state = walk.state();
    switch(&mut walk.runtime, AUTHOR, true, now + 1);
    assert_eq!(walk.state(), state);
    assert_eq!(walk.view()["offTaskIds"], json!([]));
    assert_eq!(asked(&mut walk).as_deref(), Some("review"));

    let project = walk.project.clone();
    let unknown = json!({"projectId": project, "login": "dana", "enabled": true});
    assert!(matches!(
        walk.runtime.handle("developer.setEnabled", unknown),
        Err(CoreError::DeveloperUnknown)
    ));
}

#[test]
fn a_person_learns_why_nothing_starts() {
    let mut walk = chosen(Walk::new(two_steps()));
    let (project, now) = (walk.project.clone(), walk.now);
    let revision = walk.runtime.state_revision();
    let playbook = walk
        .runtime
        .store
        .playbook_for_project(&project)
        .unwrap()
        .clone();
    let decided = walk.runtime.set_task_playbook_position(
        &project,
        TASK,
        1,
        playbook.revision,
        revision,
        now,
    );
    assert!(matches!(decided, Err(CoreError::DeveloperIsOff)));
    let routine = playbook.milestones[0].routine_id.clone();
    assert!(matches!(
        walk.runtime.run_task_routine_now(&routine, TASK, now),
        Err(CoreError::DeveloperIsOff)
    ));
    assert!(CoreError::DeveloperIsOff.to_string().contains("off"));
}

#[test]
fn without_the_choice_nothing_is_written_or_shown() {
    let mut walk = Walk::new(two_steps());
    let now = walk.now;
    assert!(!see_seven(&mut walk.runtime, &walk.root, Some(AUTHOR), now));
    asked(&mut walk);
    let state = walk.state();
    for name in ["projectDevelopers", "onlyEnabledDevelopers"] {
        assert!(!state.contains(name), "{name}");
    }
    assert!(walk.view().get("offTaskIds").is_none());
    let source = crate::task_source_pull_request_view_json(
        &walk.runtime.task_source_view_by_id("pr-source").unwrap(),
    );
    assert!(source.get("onlyEnabledDevelopers").is_none());
    let nobody = list(&mut walk);
    assert_eq!(nobody["onlyEnabled"], false);
    assert_eq!(nobody["developers"], json!([]));
}

#[test]
fn what_was_reached_while_off_is_not_followed_and_tells_nobody() {
    let mut walk = chosen(three_lines());
    land(&mut walk, "main");
    assert!(claim(&mut walk).is_none());
    turn(&mut walk, true);
    assert_eq!(lines(&walk)[1..], ["notFollowed", "notStarted"]);
    assert_eq!(asked(&mut walk), None);
    assert_eq!(told(&walk), 0);
    // What happens from now on is followed.
    land(&mut walk, "master");
    assert_eq!(asked(&mut walk).as_deref(), Some("verify-master"));
    assert_eq!(told(&walk), 1);
}

#[test]
fn a_line_that_had_started_goes_on_after_a_pause() {
    let mut walk = chosen(three_lines());
    turn(&mut walk, true);
    land(&mut walk, "main");
    assert_eq!(asked(&mut walk).as_deref(), Some("verify-main"));
    assert_eq!(told(&walk), 1);
    turn(&mut walk, false);
    land(&mut walk, "master");
    assert!(claim(&mut walk).is_none());
    turn(&mut walk, true);
    assert_eq!(lines(&walk)[1..], ["at", "notFollowed"]);
    assert_eq!(asked(&mut walk).as_deref(), Some("verify-main"));
    assert_eq!(told(&walk), 1);
}

#[test]
fn a_single_chain_tells_nothing_late_either() {
    let mut walk = Walk::new(json!([
        step("review", json!({})),
        reaches("on-main", "main"),
        step("verify", json!({})),
    ]));
    walk.answer(Passed);
    let mut walk = chosen(walk);
    land(&mut walk, "main");
    turn(&mut walk, true);
    assert_eq!(asked(&mut walk), None);
    assert_eq!(told(&walk), 0);
}

#[test]
fn an_answer_that_comes_in_while_off_is_kept_and_starts_nothing() {
    let mut walk = chosen(Walk::new(two_steps()));
    turn(&mut walk, true);
    let running = claim(&mut walk).unwrap();
    turn(&mut walk, false);
    let kept = report(&mut walk, &running, Passed);
    assert_eq!(kept["stewardWakes"][0]["requested"], false);
    assert_eq!(
        walk.runtime.store.playbook_step_progress()[0].verdict,
        Passed
    );
    assert_eq!(told(&walk), 0);
    assert!(claim(&mut walk).is_none());
    turn(&mut walk, true);
    assert_eq!(asked(&mut walk).as_deref(), Some("verify"));
    assert_eq!(told(&walk), 0, "nothing is sent late");
}

#[test]
fn a_claimed_check_does_not_start_once_its_developer_is_off() {
    let mut walk = chosen(three_lines());
    turn(&mut walk, true);
    land(&mut walk, "main");
    let claimed = claim(&mut walk).unwrap();
    assert_eq!(
        walk.runtime.claimed_step_milestone_id(&claimed).as_deref(),
        Some("on-main")
    );
    turn(&mut walk, false);
    assert!(
        walk.runtime
            .plan_deterministic_step_check(&claimed)
            .is_none()
    );
    assert!(walk.runtime.hand_back_off_change(&claimed));
    assert!(claim(&mut walk).is_none());
    assert_eq!(told(&walk), 0);
}

#[test]
fn a_new_commit_while_off_asks_nothing_until_they_are_on() {
    let mut walk = chosen(Walk::new(two_steps()));
    turn(&mut walk, true);
    let running = claim(&mut walk).unwrap();
    report(&mut walk, &running, Passed);
    turn(&mut walk, false);
    walk.push(HEAD_B);
    assert!(claim(&mut walk).is_none());
    turn(&mut walk, true);
    assert_eq!(asked(&mut walk).as_deref(), Some("review"));
}

#[test]
fn a_later_author_changes_nothing_and_an_unknown_one_has_no_row() {
    let mut walk = Walk::new(two_steps());
    let now = walk.now;
    choose_developers(&mut walk.runtime, true, now);
    see_seven(&mut walk.runtime, &walk.root, None, now);
    assert_eq!(list(&mut walk)["developers"], json!([]));
    assert_eq!(walk.view()["offTaskIds"], json!([TASK]));
    assert!(claim(&mut walk).is_none());

    let now = walk.now;
    see_seven(&mut walk.runtime, &walk.root, Some(AUTHOR), now);
    see_seven(&mut walk.runtime, &walk.root, Some("dana"), now + 1);
    let known = list(&mut walk);
    assert_eq!(known["developers"].as_array().unwrap().len(), 1);
    assert_eq!(known["developers"][0]["login"], AUTHOR);
}

#[test]
fn a_restart_keeps_who_is_on() {
    let mut walk = chosen(Walk::new(two_steps()));
    turn(&mut walk, true);
    let before = list(&mut walk);
    walk.runtime.store = Store::open(walk.root.join("state.json")).unwrap();
    assert_eq!(list(&mut walk), before);
    assert_eq!(walk.view()["offTaskIds"], json!([]));
    turn(&mut walk, false);
    walk.runtime.store = Store::open(walk.root.join("state.json")).unwrap();
    assert_eq!(walk.view()["offTaskIds"], json!([TASK]));
    assert!(claim(&mut walk).is_none());
}

#[test]
fn working_for_everybody_again_makes_up_for_nothing() {
    let mut walk = chosen(three_lines());
    land(&mut walk, "main");
    walk.now += 1_000;
    let now = walk.now;
    choose_developers(&mut walk.runtime, false, now);
    assert!(walk.view().get("offTaskIds").is_none());
    assert_eq!(lines(&walk)[1], "notFollowed");
    assert_eq!(asked(&mut walk), None);
    assert_eq!(told(&walk), 0);
    // Choosing again starts with nobody.
    let now = walk.now;
    choose_developers(&mut walk.runtime, true, now);
    assert_eq!(list(&mut walk)["developers"][0]["enabled"], false);
}
