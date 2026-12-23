//! What is judged after the server itself pushed a fix.

use super::*;
use crate::companion_integrations::tracker_runtime::StewardRoutineClaim;
use crate::runtime::playbook_evaluation::workspace::tests::prepare;

const TASK: &str = "pr-task";

fn now() -> u64 {
    termloop_platform::current_epoch_ms()
}

impl Fixing {
    /// Blocked at `HEAD_A`, and its fixer pushed `HEAD_B`. No refresh has
    /// asked GitHub since.
    fn pushed() -> Self {
        let mut fixing = Self::new();
        fixing.judge(PlaybookStepVerdict::Blocked);
        fixing.started();
        fixing.push();
        fixing
    }

    fn push(&mut self) {
        let runtime = &mut self.run.runtime;
        let submission = runtime.plan_change_submission(FIXER, "Fix it").unwrap();
        let answer = runtime.settle_change_submission(
            &submission,
            Ok(PushedChange {
                commit: HEAD_B.into(),
                files: 1,
                ignored: 0,
            }),
        );
        assert_eq!(answer["status"], "pushed");
        self.sweep();
    }

    /// The commit each check the scheduler starts by `at` would judge.
    fn admitted(&mut self, at: u64) -> Vec<Option<String>> {
        let claims = self.run.runtime.admit_due_playbook_steps(at);
        claims.iter().map(|claim| self.head_of(claim)).collect()
    }

    fn head_of(&self, claim: &StewardRoutineClaim) -> Option<String> {
        self.run
            .runtime
            .claimed_step_head_oid(claim.capability.as_ref().unwrap())
    }

    fn head(&self) -> Option<&str> {
        self.run.runtime.pull_request_task_head_oid(TASK)
    }

    /// A refresh at `at` in which GitHub names `head`.
    fn refresh(&mut self, head: &str, updated: u64, at: u64) {
        refresh_pull_request_seven(
            &mut self.run.runtime,
            &self.run.root,
            Some(head),
            updated,
            at,
        );
    }

    /// Makes the blocked step due again now.
    fn claim_again(&mut self, check: &str) -> StewardRoutineClaim {
        let at = now();
        self.run.runtime.forget_answered_steps(&[TASK.to_owned()]);
        self.run
            .runtime
            .nudge_playbook_steps_after(&[TASK.to_owned()], at, 0);
        self.run.claim(check)
    }
}

#[test]
fn the_next_check_after_a_push_is_at_once_and_for_the_pushed_commit() {
    let mut fixing = Fixing::pushed();
    // No refresh happened, and no re-check delay is waited out.
    assert_eq!(fixing.head(), Some(HEAD_B));
    assert_eq!(fixing.admitted(now()), [Some(HEAD_B.to_owned())]);
    // It is the only one, also once the blocked answer's own re-check is due.
    assert!(fixing.admitted(now() + 24 * 3_600_000).is_empty());
}

#[test]
fn the_pushed_commit_is_judged_on_its_own() {
    let mut fixing = Fixing::pushed();
    fixing.judge(PlaybookStepVerdict::Passed);
    let runtime = &fixing.run.runtime;
    let passed = runtime
        .store
        .playbook_step_progress()
        .iter()
        .find(|answer| answer.task_id == TASK)
        .unwrap();
    assert_eq!(passed.verdict, PlaybookStepVerdict::Passed);
    assert_eq!(passed.reviewed_head_oid.as_deref(), Some(HEAD_B));
}

#[test]
fn a_refresh_that_still_names_the_replaced_commit_starts_no_check_of_it() {
    let mut fixing = Fixing::pushed();
    // Asked before the push, or answered from a copy that lags behind.
    fixing.refresh(HEAD_A, 1_007, now());
    fixing.refresh(HEAD_A, 2_000, now());
    assert_eq!(fixing.head(), Some(HEAD_B));
    assert_eq!(fixing.admitted(now()), [Some(HEAD_B.to_owned())]);
    // GitHub catching up asks for nothing more.
    fixing.refresh(HEAD_B, 2_001, now());
    assert!(fixing.admitted(now()).is_empty());
    // A person's later commit is believed at once, and is not undone by an
    // answer from before the push.
    let third = "c".repeat(40);
    fixing.refresh(&third, 2_002, now());
    assert_eq!(fixing.head(), Some(third.as_str()));
    fixing.refresh(HEAD_A, 2_000, now());
    assert_eq!(fixing.head(), Some(third.as_str()));
}

#[test]
fn a_person_can_put_the_replaced_commit_back() {
    let mut fixing = Fixing::pushed();
    fixing.refresh(HEAD_A, 2_000, now() + 3 * 60_000);
    assert_eq!(fixing.head(), Some(HEAD_A));
}

#[test]
fn a_push_never_replaces_a_newer_commit_someone_else_made() {
    let mut fixing = Fixing::new();
    fixing.judge(PlaybookStepVerdict::Blocked);
    fixing.started();
    let runtime = &mut fixing.run.runtime;
    let submission = runtime.plan_change_submission(FIXER, "Fix it").unwrap();
    let third = "c".repeat(40);
    fixing.refresh(&third, 2_000, now());
    fixing.run.runtime.settle_change_submission(
        &submission,
        Ok(PushedChange {
            commit: HEAD_B.into(),
            files: 1,
            ignored: 0,
        }),
    );
    assert_eq!(fixing.head(), Some(third.as_str()));
}

#[test]
fn a_check_of_the_replaced_commit_still_being_prepared_never_starts() {
    let mut fixing = Fixing::new();
    fixing.judge(PlaybookStepVerdict::Blocked);
    fixing.started();
    let claim = fixing.claim_again("in-preparation");
    assert_eq!(fixing.head_of(&claim).as_deref(), Some(HEAD_A));
    let prepared = prepare(&mut fixing.run.runtime, &claim);
    fixing.push();
    let settled = fixing
        .run
        .runtime
        .settle_evaluation_workspace(&claim, prepared)
        .unwrap();
    assert_eq!(settled.unwrap()["status"], "idle");
    assert!(
        !fixing
            .run
            .runtime
            .playbook_evaluation
            .evaluations
            .contains_key("in-preparation")
    );
    assert_eq!(fixing.admitted(now()), [Some(HEAD_B.to_owned())]);
}

#[test]
fn a_running_check_of_the_replaced_commit_is_given_up_and_decides_nothing() {
    let mut fixing = Fixing::new();
    fixing.judge(PlaybookStepVerdict::Blocked);
    fixing.started();
    let claim = fixing.claim_again("running");
    let plan = fixing.run.plan(&claim);
    fixing.run.register(&plan.session_id, "running", "late");
    fixing.run.runtime.read_playbook_evaluation("late").unwrap();
    fixing.push();
    // The new commit does not wait for it.
    assert_eq!(fixing.admitted(now()), [Some(HEAD_B.to_owned())]);
    let late = fixing.run.runtime.complete_playbook_evaluation(
        "late",
        "running",
        PlaybookStepVerdict::Passed,
        "Looks good".into(),
        vec![],
        None,
        None,
        None,
        None,
    );
    assert!(matches!(late, Err(CoreError::TrackerReportStale)));
    let swept = fixing
        .run
        .runtime
        .obsolete_playbook_evaluator_sessions()
        .unwrap();
    assert!(swept.contains(&plan.session_id));
    // Sweeping it leaves the new commit's check alone.
    assert_eq!(
        fixing
            .run
            .runtime
            .current_step_checks(&claim.capability.unwrap().tracker_id)
            .len(),
        1
    );
}
