use serde_json::{Value, json};
use termloop_domain::{PlaybookNoExit, PlaybookStepAction, PlaybookStepVerdict};

use crate::CoreError;
use crate::runtime::playbook_evaluation::run_commands::tests::Run;
use crate::runtime::playbook_evaluation::workspace::tests::free_workspaces;

const TOKEN: &str = "first-token";

/// A step whose no comments and stops the change.
fn with_a_no() -> Run {
    let mut run = Run::new("read");
    let mut playbook = run
        .runtime
        .store
        .playbook_for_project(&run.project)
        .unwrap()
        .clone();
    playbook.revision += 1;
    playbook.milestones[0].on_no = PlaybookNoExit::Stop;
    playbook.milestones[0].on_no_actions = vec![PlaybookStepAction::Comment {
        text: "Please look".into(),
    }];
    let revision = run.runtime.state_revision();
    run.runtime
        .store
        .set_playbook_configuration(&run.runtime.write_authority, playbook, revision)
        .unwrap();
    run
}

fn start(run: &mut Run, check: &str) {
    free_workspaces(&mut run.runtime);
    let claim = run.claim(check);
    let planned = run.plan(&claim);
    run.register(&planned.session_id, check, &format!("{check}-token"));
}

fn view(run: &Run) -> Value {
    run.runtime
        .playbook_runtime(json!({"projectId": run.project}))
        .unwrap()
}

fn row(run: &Run) -> Value {
    view(run)["steps"][0]["progress"][0].clone()
}

fn answer(run: &mut Run, token: &str, check: &str, waiting_on: Option<Value>) {
    run.runtime.read_playbook_evaluation(token).unwrap();
    run.runtime
        .complete_playbook_evaluation(
            token,
            check,
            PlaybookStepVerdict::Blocked,
            "The log service did not answer.".into(),
            vec![],
            None,
            waiting_on,
            None,
            None,
        )
        .unwrap();
}

fn nothing_followed(run: &Run) {
    assert!(run.runtime.store.playbook_action_runs().is_empty());
    let view = view(run);
    assert!(
        view["steps"][0]["waitingTaskIds"]
            .as_array()
            .unwrap()
            .contains(&json!("pr-task"))
    );
    assert!(
        view.get("stoppedTasks")
            .is_none_or(|tasks| tasks == &json!([]))
    );
}

fn ask_again(run: &mut Run) -> Result<Value, CoreError> {
    let step = run.runtime.playbook_value(&run.project).unwrap()["milestones"][0]["id"].clone();
    run.runtime.handle(
        "playbook.checkAgain",
        json!({"projectId": run.project, "taskId": "pr-task", "milestoneId": step}),
    )
}

#[test]
fn a_service_the_agent_could_not_reach_is_a_technical_error_and_no_no() {
    let mut run = with_a_no();
    start(&mut run, "first");
    answer(
        &mut run,
        TOKEN,
        "first",
        Some(json!({"kind": "connector", "reference": "new-logs"})),
    );
    let row = row(&run);
    assert_eq!(row["technicalError"]["needs"], "new-logs");
    assert_eq!(
        row["technicalError"]["message"],
        "The log service did not answer."
    );
    nothing_followed(&run);
}

#[test]
fn a_real_no_is_none_and_its_actions_follow() {
    let mut run = with_a_no();
    start(&mut run, "first");
    answer(&mut run, TOKEN, "first", None);
    assert!(row(&run).get("technicalError").is_none());
    assert_eq!(run.runtime.store.playbook_action_runs().len(), 1);
}

#[test]
fn a_failed_start_is_told_once_and_an_admin_asks_again() {
    let mut run = with_a_no();
    let claim = run.claim("first");
    run.plan(&claim);
    // While it is checked, asking again is refused.
    assert!(matches!(
        ask_again(&mut run),
        Err(CoreError::InvalidParams(_))
    ));
    run.runtime
        .fail_playbook_evaluation_launch("first")
        .unwrap();
    let failed = row(&run);
    assert!(failed["technicalError"].get("needs").is_none());
    nothing_followed(&run);
    // It is not started again before the step's own delay.
    let next = failed["nextAttemptAtEpochMs"].as_u64().unwrap();
    assert!(next >= failed["decidedAtEpochMs"].as_u64().unwrap() + 60_000);
    let now = termloop_platform::current_epoch_ms();
    let idle = run
        .runtime
        .claim_next_playbook_step_or_idle(&run.project, "early".into(), now)
        .unwrap();
    assert!(idle.capability.is_none());

    ask_again(&mut run).unwrap();
    // Twice before it starts is once.
    ask_again(&mut run).unwrap();
    start(&mut run, "second");
    run.runtime
        .fail_playbook_evaluation_launch("second")
        .unwrap();
    // One problem has one beginning.
    assert_eq!(
        row(&run)["technicalError"]["sinceEpochMs"],
        failed["technicalError"]["sinceEpochMs"]
    );

    // An answer ends it, and the no then counts.
    ask_again(&mut run).unwrap();
    start(&mut run, "third");
    answer(&mut run, "third-token", "third", None);
    assert!(row(&run).get("technicalError").is_none());
    assert_eq!(run.runtime.store.playbook_action_runs().len(), 1);
}

#[test]
fn asking_again_needs_the_step_the_change_stands_at() {
    let mut run = with_a_no();
    let steps = run.runtime.playbook_value(&run.project).unwrap()["milestones"].clone();
    let ask = |run: &mut Run, task: &str, step: &Value, revision: Option<u64>| {
        let mut params = json!({"projectId": run.project, "taskId": task, "milestoneId": step});
        if let Some(revision) = revision {
            params["expectedRevision"] = json!(revision);
        }
        run.runtime.handle("playbook.checkAgain", params)
    };
    assert!(matches!(
        ask(&mut run, "pr-task", &json!("no-step"), None),
        Err(CoreError::NotFound)
    ));
    assert!(matches!(
        ask(&mut run, "no-task", &steps[0]["id"], None),
        Err(CoreError::NotFound)
    ));
    assert!(matches!(
        ask(&mut run, "pr-task", &steps[1]["id"], None),
        Err(CoreError::PlaybookStepIdle)
    ));
    let revision = run.runtime.state_revision();
    assert!(matches!(
        ask(&mut run, "pr-task", &steps[0]["id"], Some(revision + 1)),
        Err(CoreError::RevisionConflict)
    ));
    assert_eq!(
        ask(&mut run, "pr-task", &steps[0]["id"], Some(revision)).unwrap(),
        json!({"stateRevision": revision})
    );
}
