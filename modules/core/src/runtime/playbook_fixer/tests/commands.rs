//! What a run's record says about its time and its commands.

use super::*;
use crate::RunCommandOutput;

/// The agent of `token` runs a command that ends with `exit_code`, as the
/// server reports it.
fn ran(fixing: &mut Fixing, token: &str, exit_code: Option<i32>) {
    let runtime = &mut fixing.run.runtime;
    let container = runtime.run_container_of(token).unwrap();
    runtime.note_run_command(
        &container,
        &RunCommandOutput {
            exit_code,
            timed_out: exit_code.is_none(),
            output: "all 12 tests passed".into(),
            output_bytes_left_out: 0,
            commands_left: 9,
            seconds_left: 60,
        },
    );
}

#[test]
fn a_pushed_run_says_what_its_commands_did_before_it_submitted() {
    let mut fixing = Fixing::new();
    fixing.judge(PlaybookStepVerdict::Blocked);
    let before = termloop_platform::current_epoch_ms();
    fixing.started();
    for exit_code in [Some(0), None, Some(101), Some(0)] {
        ran(&mut fixing, FIXER, exit_code);
    }
    let running = fixing.view()["fixerRuns"][0].clone();
    assert!(running["startedAtEpochMs"].as_u64().unwrap() >= before);
    assert!(running.get("finishedAtEpochMs").is_none());
    assert!(running.get("commands").is_none());
    let container = fixing.run.runtime.run_container_of(FIXER).unwrap();
    let submission = fixing
        .run
        .runtime
        .plan_change_submission(FIXER, "All tests pass")
        .unwrap();
    // Not part of what was submitted.
    ran(&mut fixing, FIXER, Some(7));
    fixing.run.runtime.settle_change_submission(
        &submission,
        Ok(PushedChange {
            commit: HEAD_B.into(),
            files: 1,
            ignored: 0,
        }),
    );
    let expected = json!({ "ran": 4, "failed": 2, "lastExitCode": 0 });
    assert_eq!(fixing.view()["fixerRuns"][0]["commands"], expected);
    // A command that outlived its run changes no record.
    let late = RunCommandOutput {
        exit_code: Some(1),
        timed_out: false,
        output: String::new(),
        output_bytes_left_out: 0,
        commands_left: 0,
        seconds_left: 0,
    };
    fixing.run.runtime.note_run_command(&container, &late);
    fixing.sweep();
    fixing.run.runtime.note_run_command(&container, &late);
    assert_eq!(fixing.view()["fixerRuns"][0]["commands"], expected);
}

#[test]
fn a_run_that_ran_nothing_or_pushed_nothing_says_so() {
    let mut fixing = Fixing::new();
    fixing.judge(PlaybookStepVerdict::Blocked);
    let run_id = fixing.started();
    fixing.run.runtime.fail_fixer_launch(&run_id);
    assert_eq!(
        fixing.view()["fixerRuns"][0]["commands"],
        json!({ "ran": 0, "failed": 0 })
    );

    let mut fixing = Fixing::new();
    fixing.judge(PlaybookStepVerdict::Blocked);
    let run_id = fixing.started();
    ran(&mut fixing, FIXER, None);
    fixing.run.runtime.fail_fixer_launch(&run_id);
    assert_eq!(
        fixing.view()["fixerRuns"][0]["commands"],
        json!({ "ran": 1, "failed": 1 })
    );
    // The judge here may only read, so its record has none.
    let history = fixing
        .run
        .runtime
        .playbook_evaluation_history(json!({"projectId": fixing.run.project}))
        .unwrap();
    assert!(
        history["entries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry.get("commands").is_none())
    );
}
