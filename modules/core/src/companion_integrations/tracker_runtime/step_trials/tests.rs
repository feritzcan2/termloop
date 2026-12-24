use serde_json::{Value, json};
use termloop_domain::{
    PlaybookEvaluationOutcome, PlaybookFixerOutcome, PlaybookNoExit, PlaybookStepAction,
    PlaybookStepVerdict,
};

use super::{STEP_TRIAL_CHANGED, StewardRoutineClaim};
use crate::CoreError;
use crate::runtime::playbook_evaluation::run_commands::tests::Run;
use crate::runtime::playbook_evaluation::workspace::tests::install_fake;

const TASK: &str = "pr-task";

/// Two agent steps whose no stops the change and comments. The change stands
/// at the first.
fn with_steps() -> Run {
    let mut run = Run::new("read");
    edit(&mut run, |steps| {
        for step in steps.iter_mut().take(2) {
            step.on_no = PlaybookNoExit::Stop;
            step.on_no_actions = vec![PlaybookStepAction::Comment {
                text: "Please look".into(),
            }];
        }
    });
    run
}

fn edit(run: &mut Run, change: impl FnOnce(&mut Vec<termloop_domain::PlaybookMilestone>)) {
    let store = &run.runtime.store;
    let mut playbook = store.playbook_for_project(&run.project).unwrap().clone();
    playbook.revision += 1;
    change(&mut playbook.milestones);
    let revision = run.runtime.state_revision();
    run.runtime
        .store
        .set_playbook_configuration(&run.runtime.write_authority, playbook, revision)
        .unwrap();
}

fn step_id(run: &Run, index: usize) -> String {
    let playbook = run.runtime.store.playbook_for_project(&run.project);
    playbook.unwrap().milestones[index].id.clone()
}

fn try_step(run: &mut Run, index: usize) -> Result<Value, CoreError> {
    let step = step_id(run, index);
    run.runtime.handle(
        "playbook.tryStep",
        json!({"projectId": run.project, "taskId": TASK, "milestoneId": step}),
    )
}

/// Asks for a trial and takes it as the server does.
fn requested(run: &mut Run, index: usize) -> (String, StewardRoutineClaim) {
    let id = try_step(run, index).unwrap()["trialId"]
        .as_str()
        .unwrap()
        .to_owned();
    // The server's loop wakes for it at once.
    let due = run.runtime.next_tracker_deadline_epoch_ms().unwrap();
    assert!(due <= termloop_platform::current_epoch_ms());
    let mut claims = run.runtime.take_requested_step_trials();
    assert_eq!(claims.len(), 1);
    assert!(run.runtime.take_requested_step_trials().is_empty());
    let claim = claims.remove(0);
    install_fake(&mut run.runtime, &claim);
    (id, claim)
}

fn view(run: &Run) -> Value {
    run.runtime
        .playbook_runtime(json!({"projectId": run.project}))
        .unwrap()
}

/// The view without what a trial may change.
fn board(run: &Run) -> Value {
    let mut view = view(run);
    let fields = view.as_object_mut().unwrap();
    fields.remove("stepTrials");
    fields.remove("stateRevision");
    view
}

fn trial(run: &Run) -> Value {
    view(run)["stepTrials"][0].clone()
}

#[test]
fn a_trial_shows_the_answer_and_nothing_follows_from_it() {
    for (verdict, outcome) in [
        (PlaybookStepVerdict::Passed, "passed"),
        (PlaybookStepVerdict::Blocked, "blocked"),
        (PlaybookStepVerdict::Waiting, "waiting"),
    ] {
        let mut run = with_steps();
        let before = board(&run);
        // Not the step the change stands at.
        let (id, claim) = requested(&mut run, 1);
        assert_eq!(trial(&run)["outcome"], "inProgress");
        assert_eq!(trial(&run)["hasRun"], false);
        let planned = run.plan(&claim);
        assert_eq!(trial(&run)["hasRun"], true);
        assert_eq!(board(&run), before);
        assert!(
            run.runtime
                .plan_deterministic_step_check(claim.capability.as_ref().unwrap())
                .is_none()
        );
        run.answer(&planned.session_id, &id, verdict);

        let shown = trial(&run);
        assert_eq!(shown["outcome"], outcome);
        assert_eq!(shown["evidence"], "Read the change.");
        assert_eq!(shown["milestoneId"], step_id(&run, 1));
        assert_eq!(board(&run), before);
        let store = &run.runtime.store;
        assert!(store.playbook_step_progress().is_empty());
        assert!(store.playbook_task_routes().is_empty());
        assert!(store.playbook_action_runs().is_empty());
        assert!(store.playbook_step_conversations().is_empty());
        assert!(
            store
                .playbook_fixer_runs()
                .iter()
                .all(|run| run.outcome != PlaybookFixerOutcome::InProgress)
        );
        assert!(!run.runtime.is_step_trial(&id));
        // It is no part of the change's history, but its run can be read.
        let project = run.project.clone();
        let timeline = run
            .runtime
            .handle(
                "playbook.taskTimeline",
                json!({"projectId": project, "taskId": TASK}),
            )
            .unwrap();
        assert_eq!(timeline["entries"], json!([]));
        let listed = run
            .runtime
            .handle(
                "agentRun.get",
                json!({"projectId": project, "kind": "check", "id": id}),
            )
            .unwrap();
        assert_eq!(listed["run"]["trial"], true);
        // The step itself is still asked, by a check of its own.
        assert!(run.claim("real").capability.is_some());
        assert!(try_step(&mut run, 1).is_ok());
    }
}

#[test]
fn a_real_check_of_the_same_step_goes_on_beside_a_trial() {
    let mut run = with_steps();
    let real = run.claim("real");
    let checked = board(&run);
    let (id, claim) = requested(&mut run, 0);
    assert_eq!(board(&run), checked);
    let tried = run.plan(&claim);
    run.answer(&tried.session_id, &id, PlaybookStepVerdict::Blocked);
    assert_eq!(board(&run), checked);

    crate::runtime::playbook_evaluation::workspace::tests::free_workspaces(&mut run.runtime);
    let planned = run.plan(&real);
    run.answer(&planned.session_id, "real", PlaybookStepVerdict::Passed);
    let rows = run.runtime.store.playbook_step_progress();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].verdict, PlaybookStepVerdict::Passed);
}

#[test]
fn a_step_is_tried_once_at_a_time_and_only_where_an_agent_answers() {
    let mut run = with_steps();
    try_step(&mut run, 0).unwrap();
    assert!(matches!(
        try_step(&mut run, 0),
        Err(CoreError::InvalidParams(_))
    ));
    // Another step is another trial.
    try_step(&mut run, 1).unwrap();
    assert_eq!(view(&run)["stepTrials"].as_array().unwrap().len(), 2);

    let mut run = with_steps();
    edit(&mut run, |steps| {
        steps[1].gate = termloop_domain::PlaybookGateKind::Human;
        steps[1].approver = Some("QA".into());
        steps[1].on_no = PlaybookNoExit::default();
        steps[1].on_no_actions.clear();
        steps[1].team_agent_id = None;
    });
    assert!(matches!(
        try_step(&mut run, 1),
        Err(CoreError::InvalidParams(_))
    ));
    let (project, step) = (run.project.clone(), step_id(&run, 0));
    let mut ask = |params: Value| run.runtime.handle("playbook.tryStep", params);
    let stale =
        json!({"projectId": project, "taskId": TASK, "milestoneId": step, "expectedRevision": 0});
    assert!(matches!(ask(stale), Err(CoreError::RevisionConflict)));
    for (task, step) in [("gone", step.as_str()), (TASK, "gone")] {
        let params = json!({"projectId": project, "taskId": task, "milestoneId": step});
        assert!(matches!(ask(params), Err(CoreError::NotFound)));
    }
    // A Task of the desktop has no pull request to look at.
    let params = json!({"projectId": project, "taskId": "task-1", "milestoneId": step});
    assert!(matches!(ask(params), Err(CoreError::InvalidParams(_))));
}

#[test]
fn a_trial_that_cannot_start_says_why_and_leaves_the_step_alone() {
    let mut run = with_steps();
    let before = board(&run);
    let (id, claim) = requested(&mut run, 0);
    run.plan(&claim);
    run.runtime.fail_playbook_evaluation_launch(&id).unwrap();
    let shown = trial(&run);
    assert_eq!(shown["outcome"], "failed");
    let evidence = shown["evidence"].as_str().unwrap();
    assert!(evidence.contains("could not start") && !evidence.contains("later"));
    assert_eq!(board(&run), before);
    assert!(run.runtime.playbook_evaluation.evaluations.is_empty());

    // Without a run there is no receipt either.
    let (_, claim) = requested(&mut run, 0);
    run.runtime
        .defer_playbook_evaluation(&claim, "evaluationCapacity")
        .unwrap();
    let shown = trial(&run);
    assert_eq!(
        (&shown["outcome"], &shown["hasRun"]),
        (&json!("failed"), &json!(false))
    );
    assert!(shown["evidence"].as_str().unwrap().contains("work folder"));
    assert_eq!(board(&run), before);

    // A route that broke is told too, and the step can be tried again.
    let (_, claim) = requested(&mut run, 0);
    run.runtime
        .postpone_playbook_step(claim.capability.as_ref().unwrap(), u64::MAX);
    assert_eq!(trial(&run)["evidence"], STEP_TRIAL_CHANGED);
    assert_eq!(board(&run), before);
    assert!(run.claim("real").capability.is_some());
    assert!(try_step(&mut run, 0).is_ok());
}

#[test]
fn a_trial_ends_when_its_step_is_changed_meanwhile() {
    let mut run = with_steps();
    let (id, claim) = requested(&mut run, 1);
    let planned = run.plan(&claim);
    run.register(&planned.session_id, &id, "token");
    edit(&mut run, |steps| {
        steps.remove(1);
    });
    run.runtime.obsolete_playbook_evaluator_sessions().unwrap();
    let record = &run.runtime.store.playbook_evaluations()[0];
    assert_eq!(record.outcome, PlaybookEvaluationOutcome::Failed);
    assert_eq!(record.evidence, STEP_TRIAL_CHANGED);
    assert!(!run.runtime.is_step_trial(&id));
    assert!(run.runtime.playbook_evaluation.evaluations.is_empty());
    assert!(run.runtime.store.playbook_step_progress().is_empty());
}

#[test]
fn a_trial_whose_agent_ended_without_an_answer_says_so() {
    let mut run = with_steps();
    let before = board(&run);
    let (id, claim) = requested(&mut run, 1);
    let planned = run.plan(&claim);
    run.register(&planned.session_id, &id, "token");
    run.runtime
        .playbook_evaluation
        .evaluations
        .get_mut(&id)
        .unwrap()
        .read = true;
    let store = &mut run.runtime.store;
    store
        .mark_session_exited(&run.runtime.write_authority, &planned.session_id)
        .unwrap();
    run.runtime.obsolete_playbook_evaluator_sessions().unwrap();
    let shown = trial(&run);
    assert_eq!(shown["outcome"], "failed");
    assert!(shown["evidence"].as_str().unwrap().contains("exited"));
    assert_eq!(board(&run), before);
    assert!(try_step(&mut run, 1).is_ok());
}
