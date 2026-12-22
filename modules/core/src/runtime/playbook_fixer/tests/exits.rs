//! A step with a fixer and a no exit: the fixer acts first.

use termloop_domain::{PlaybookNoExit, PlaybookPosition};

use super::*;

impl Fixing {
    fn stop_on_no(&mut self) {
        let runtime = &mut self.run.runtime;
        let mut playbook = runtime
            .store
            .playbook_for_project(&self.run.project)
            .unwrap()
            .clone();
        playbook.revision += 1;
        playbook.milestones[0].on_no = PlaybookNoExit::Stop;
        let revision = runtime.state_revision();
        runtime
            .store
            .set_playbook_configuration(&runtime.write_authority, playbook, revision)
            .unwrap();
    }

    fn position(&self) -> PlaybookPosition {
        self.run
            .runtime
            .task_playbook_position("pr-task")
            .unwrap()
            .0
    }
}

#[test]
fn a_no_takes_the_exit_once_the_fixer_ends_without_a_push() {
    let mut fixing = Fixing::new();
    fixing.stop_on_no();
    fixing.judge(PlaybookStepVerdict::Blocked);
    assert_eq!(fixing.position(), PlaybookPosition::At(0));
    let run = fixing.started();
    assert_eq!(fixing.position(), PlaybookPosition::At(0));
    fixing.run.runtime.fail_fixer_launch(&run);
    assert_eq!(fixing.position(), PlaybookPosition::Stopped);
    assert_eq!(fixing.view()["stoppedTasks"][0]["reason"], "stepAnsweredNo");
    assert!(fixing.preparation().is_none());
}

#[test]
fn a_pushed_fix_is_judged_before_any_exit_and_a_spent_budget_takes_it() {
    let mut fixing = Fixing::new();
    fixing.stop_on_no();
    fixing.judge(PlaybookStepVerdict::Blocked);
    fixing.started();
    let submission = fixing
        .run
        .runtime
        .plan_change_submission(FIXER, "Fix it")
        .unwrap();
    fixing.run.runtime.settle_change_submission(
        &submission,
        Ok(PushedChange {
            commit: HEAD_B.into(),
            files: 1,
            ignored: 0,
        }),
    );
    assert_eq!(fixing.position(), PlaybookPosition::At(0));
    fixing.move_head(HEAD_B, 2_000);
    // The second of the two default attempts is still open.
    fixing.judge(PlaybookStepVerdict::Blocked);
    assert_eq!(fixing.position(), PlaybookPosition::At(0));
    let (second, _) = fixing.start();
    fixing.move_head(&"c".repeat(40), 3_000);
    // The no was about a commit that is no longer the head.
    fixing.run.runtime.fail_fixer_launch(&second);
    assert_eq!(fixing.position(), PlaybookPosition::At(0));
    // The budget is spent: the next no decides.
    fixing.judge(PlaybookStepVerdict::Blocked);
    assert_eq!(fixing.position(), PlaybookPosition::Stopped);
}

#[test]
fn a_fixer_that_waits_for_setup_keeps_the_task_at_the_step() {
    let mut fixing = Fixing::new();
    fixing.stop_on_no();
    fixing.judge(PlaybookStepVerdict::Blocked);
    *fixing.host.access.lock().unwrap() = GitHubAppContentsAccess::NoApp;
    assert_eq!(fixing.waits_after_a_try(), GITHUB_APP_MISSING);
    assert_eq!(fixing.position(), PlaybookPosition::At(0));
}

#[test]
fn the_comment_on_a_no_waits_until_the_fixer_did_not_help() {
    let mut fixing = Fixing::new();
    let runtime = &mut fixing.run.runtime;
    let mut playbook = runtime
        .store
        .playbook_for_project(&fixing.run.project)
        .unwrap()
        .clone();
    playbook.revision += 1;
    playbook.milestones[0].on_no_actions = vec![termloop_domain::PlaybookStepAction::Comment {
        text: "A person is needed.".into(),
    }];
    let revision = runtime.state_revision();
    runtime
        .store
        .set_playbook_configuration(&runtime.write_authority, playbook, revision)
        .unwrap();
    fixing.judge(PlaybookStepVerdict::Blocked);
    let run = fixing.started();
    assert!(fixing.view().get("actionRuns").is_none());
    // The step has no exit on no; its action runs all the same.
    fixing.run.runtime.fail_fixer_launch(&run);
    assert_eq!(fixing.position(), PlaybookPosition::At(0));
    assert_eq!(fixing.view()["actionRuns"][0]["answer"], "no");
    assert_eq!(fixing.view()["actionRuns"][0]["headCommit"], HEAD_A);
    // The same no, given again, is the same answer.
    fixing.judge(PlaybookStepVerdict::Blocked);
    assert_eq!(
        fixing.view()["actionRuns"].as_array().map(Vec::len),
        Some(1)
    );
}
