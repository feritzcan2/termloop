//! Fix pull requests of a Project that works for chosen developers only.

use super::*;
use crate::task_source::developers::tests::{AUTHOR, choose_developers, only_the_author, switch};

/// A no of pull request 7, whose developer is on, just asked for a fix.
fn asked_for_a_fix() -> Flow {
    let mut flow = Flow::new();
    let root = flow.working.run.root.clone();
    // On since before it landed.
    only_the_author(flow.runtime(), &root, 50);
    flow.no(TASK);
    assert_eq!(flow.row(TASK)["state"], "waiting");
    flow
}

fn turn(flow: &mut Flow, enabled: bool) {
    flow.now += 1_000;
    let now = flow.now;
    switch(flow.runtime(), AUTHOR, enabled, now);
}

fn is_dropped(flow: &Flow) {
    let row = flow.row(TASK);
    assert_eq!(
        (&row["state"], &row["reason"]),
        (&json!("done"), &json!("noLongerNeeded"))
    );
    assert!(row.get("holds").is_none());
}

#[test]
fn a_fix_that_waits_is_dropped_and_not_opened_later() {
    let mut flow = asked_for_a_fix();
    turn(&mut flow, false);
    assert!(flow.advance());
    is_dropped(&flow);
    assert!(flow.work().is_empty());
    turn(&mut flow, true);
    assert!(!flow.advance());
    assert!(flow.work().is_empty());
}

#[test]
fn work_that_is_queued_or_prepared_does_not_start() {
    let mut flow = asked_for_a_fix();
    assert!(flow.advance());
    assert_eq!(flow.work()[0].state, AgentWorkState::Queued);
    let now = termloop_platform::current_epoch_ms();
    let (due, _) = flow.runtime().plan_due_agent_work(now);
    assert_eq!(due.len(), 1);
    turn(&mut flow, false);
    for preparation in due {
        let prepared = preparation.prepare();
        assert!(flow.runtime().settle_agent_work(prepared).is_none());
    }
    assert!(flow.runtime().plan_due_agent_work(now).0.is_empty());
    assert!(flow.advance());
    is_dropped(&flow);
    turn(&mut flow, true);
    assert!(flow.runtime().plan_due_agent_work(now).0.is_empty());
}

#[test]
fn an_agent_at_work_finishes_and_its_pull_request_belongs_to_the_changes_developer() {
    let mut flow = asked_for_a_fix();
    flow.agent_starts();
    turn(&mut flow, false);
    assert!(!flow.advance());
    flow.working.submit(pushed(Ok(9)));
    flow.working.sweep();
    assert!(flow.advance());
    assert_eq!(flow.row(TASK)["pullRequest"]["number"], 9);

    flow.import(9, OTHER);
    // A message about it goes to whoever opened the change it fixes.
    let developer = flow.runtime().developer_of_change(OTHER).ok().unwrap();
    assert_eq!(
        (developer.login.as_str(), developer.task_id.as_str()),
        (AUTHOR, TASK)
    );
    let project = flow.working.run.project.clone();
    let off = flow.view()["offTaskIds"].clone();
    assert!(off.as_array().unwrap().contains(&json!(OTHER)), "{off}");
    turn(&mut flow, true);
    assert!(flow.runtime().change_is_on(OTHER));
    let known = flow
        .runtime()
        .handle("developer.list", json!({"projectId": project}))
        .unwrap();
    assert_eq!(known["developers"].as_array().unwrap().len(), 1, "{known}");
}

#[test]
fn what_an_agent_action_opened_leads_to_the_changes_developer() {
    let mut flow = asked_for_a_fix();
    let project = flow.working.run.project.clone();
    let revision = flow.runtime().state_revision();
    let answers = flow.runtime().task_playbook_position(TASK).unwrap().1;
    let runtime = flow.runtime();
    let asked = runtime.store.playbook_action_runs()[0].clone();
    let picked = PlaybookActionRun {
        id: "picked".into(),
        entry: asked.entry + 1,
        kind: PlaybookStepActionKind::Agent,
        waits: false,
        opened: vec![termloop_domain::PlaybookAgentPullRequest {
            repository: "acme/widgets".into(),
            number: 9,
            branch: "termloop/workflow-action-1-pick".into(),
            base_branch: "release".into(),
            commits: vec![HEAD_A.into()],
        }],
        ..asked
    };
    runtime
        .store
        .settle_playbook_answer(
            &runtime.write_authority,
            &project,
            TASK,
            answers,
            None,
            vec![picked],
            revision,
        )
        .unwrap();
    flow.import(9, OTHER);
    let developer = flow.runtime().developer_of_change(OTHER).ok().unwrap();
    assert_eq!(
        (developer.login.as_str(), developer.task_id.as_str()),
        (AUTHOR, TASK)
    );
    assert!(flow.runtime().change_is_on(OTHER));
}

#[test]
fn work_started_by_hand_is_always_on() {
    let mut flow = Flow::new();
    let now = flow.now;
    choose_developers(flow.runtime(), true, now);
    let asked = json!({
        "projectId": flow.working.run.project, "requestId": "by-hand", "source": "dashboard",
        "baseBranch": "main", "title": "Add a page", "instructions": "Add it.",
        "teamAgentId": flow.working.writer,
    });
    let actor = termloop_domain::PlaybookDecisionActor::Local;
    let answer = flow.runtime().start_agent_work(asked, actor).unwrap();
    assert_eq!(answer["accepted"], true);
    flow.working.started();
    flow.working.submit(pushed(Ok(9)));
    flow.working.sweep();
    flow.import(9, OTHER);
    assert!(flow.runtime().change_is_on(OTHER));
    assert!(flow.runtime().developer_of_change(OTHER).is_err());
    assert!(!flow.runtime().change_is_on(TASK));
}
