use serde_json::{Value, json};
use termloop_domain::{
    PlaybookEvaluationOutcome, PlaybookFixerOutcome, PlaybookNoExit, PlaybookStepAction,
    PlaybookStepTrialState as State, PlaybookStepVerdict,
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

fn run_trial(run: &mut Run, index: usize) -> Result<Value, CoreError> {
    let step = step_id(run, index);
    run.runtime.handle(
        "playbook.tryStep",
        json!({"projectId": run.project, "taskId": TASK, "milestoneId": step}),
    )
}

/// Asks for a trial and takes it as the server does.
fn requested(run: &mut Run, index: usize) -> (String, StewardRoutineClaim) {
    let started = run_trial(run, index).unwrap();
    // The change stands at the first step.
    assert_eq!(started["counts"], index == 0);
    let id = started["trialId"].as_str().unwrap().to_owned();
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

fn look(run: &mut Run) {
    let now = termloop_platform::current_epoch_ms();
    run.runtime.advance_step_trials(now);
}

fn state(run: &Run, index: usize) -> State {
    let playbook = run.runtime.store.playbook_for_project(&run.project);
    playbook.unwrap().milestones[index].trials[0].state
}

/// Somebody else's answer lets the change go on to the second step.
fn moves_on(run: &mut Run) {
    let playbook = run.runtime.store.playbook_for_project(&run.project);
    let step = &playbook.unwrap().milestones[0];
    let answer = serde_json::from_value(json!({
        "taskId": TASK, "milestoneId": step.id, "routineId": step.routine_id,
        "verdict": "passed", "evidence": "Dana looked.",
        "decidedAtEpochMs": termloop_platform::current_epoch_ms(),
    }))
    .unwrap();
    let (runtime, project) = (&mut run.runtime, &run.project);
    let revision = runtime.store.revision();
    runtime
        .store
        .record_playbook_step_progress(&runtime.write_authority, project, vec![answer], revision)
        .unwrap();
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
        look(&mut run);
        assert_eq!(state(&run, 1), State::Done);
        assert!(run_trial(&mut run, 1).is_ok());
    }
}

#[test]
fn a_trial_the_change_waits_for_is_the_steps_own_check() {
    let mut run = with_steps();
    let (id, claim) = requested(&mut run, 0);
    assert!(!run.runtime.is_step_trial(&id));
    assert_eq!(trial(&run)["outcome"], "inProgress");
    assert_eq!(
        (&trial(&run)["first"], &trial(&run)["hasRun"]),
        (&json!(true), &json!(false))
    );
    // It is not asked a second time beside it.
    let now = termloop_platform::current_epoch_ms();
    let project = run.project.clone();
    let another = run
        .runtime
        .claim_next_playbook_step_or_idle(&project, "another".into(), now);
    assert!(another.unwrap().capability.is_none());
    let planned = run.plan(&claim);
    run.answer(&planned.session_id, &id, PlaybookStepVerdict::Passed);
    look(&mut run);
    assert_eq!(state(&run, 0), State::Done);
    assert_eq!(trial(&run)["first"], true);
    let rows = run.runtime.store.playbook_step_progress();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].verdict, PlaybookStepVerdict::Passed);
    // The change went on, so another one is only shown.
    assert_eq!(run_trial(&mut run, 0).unwrap()["counts"], false);
    assert_eq!(run.runtime.store.playbook_evaluations().len(), 1);
}

#[test]
fn a_check_that_runs_already_becomes_the_trial() {
    let mut run = with_steps();
    let claim = run.claim("real");
    let started = run_trial(&mut run, 0).unwrap();
    assert_eq!(
        (&started["trialId"], &started["counts"]),
        (&json!("real"), &json!(true))
    );
    assert!(run.runtime.take_requested_step_trials().is_empty());
    let planned = run.plan(&claim);
    look(&mut run);
    assert_eq!(state(&run, 0), State::Running);
    run.answer(&planned.session_id, "real", PlaybookStepVerdict::Passed);
    look(&mut run);
    assert_eq!(state(&run, 0), State::Done);
    assert_eq!(run.runtime.store.playbook_step_progress().len(), 1);
}

#[test]
fn a_trial_whose_change_moved_on_is_only_shown() {
    for (reads_before, sweeps) in [(true, true), (true, false), (false, false)] {
        let mut run = with_steps();
        let (id, claim) = requested(&mut run, 0);
        let planned = run.plan(&claim);
        let token = format!("{id}-token");
        if reads_before {
            run.register(&planned.session_id, &id, &token);
            run.runtime.read_playbook_evaluation(&token).unwrap();
        }
        moves_on(&mut run);
        if sweeps {
            run.runtime.obsolete_playbook_evaluator_sessions().unwrap();
            assert!(run.runtime.is_step_trial(&id));
        }
        let before = board(&run);
        if reads_before {
            run.runtime
                .complete_playbook_evaluation(
                    &token,
                    &id,
                    PlaybookStepVerdict::Blocked,
                    "Read the change.".into(),
                    vec![],
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap();
        } else {
            run.answer(&planned.session_id, &id, PlaybookStepVerdict::Blocked);
        }
        let shown = trial(&run);
        assert_eq!(shown["outcome"], "blocked");
        assert_eq!(shown.get("first"), None);
        assert!(run.runtime.store.playbook_evaluations()[0].trial);
        // No answer, no way back, and no action of its no.
        let store = &run.runtime.store;
        assert_eq!(store.playbook_step_progress().len(), 1);
        assert_eq!(store.playbook_step_progress()[0].evidence, "Dana looked.");
        assert!(store.playbook_action_runs().is_empty());
        assert!(store.playbook_fixer_runs().is_empty());
        if sweeps {
            assert_eq!(board(&run), before);
        }
        look(&mut run);
        assert_eq!(state(&run, 0), State::Done);
        // The next step is asked by itself.
        assert!(run.claim("next").capability.is_some());
    }
}

#[test]
fn a_check_nobody_started_ends_when_its_change_moves_on() {
    let mut run = with_steps();
    let claim = run.claim("real");
    let planned = run.plan(&claim);
    run.register(&planned.session_id, "real", "token");
    moves_on(&mut run);
    run.runtime.obsolete_playbook_evaluator_sessions().unwrap();
    assert!(!run.runtime.is_step_trial("real"));
    assert!(run.runtime.playbook_evaluation.evaluations.is_empty());
}

#[test]
fn a_trial_turned_off_runs_by_hand_and_is_off_again() {
    let mut run = with_steps();
    look(&mut run);
    let step = step_id(&run, 1);
    let off = json!({"projectId": run.project, "milestoneId": step, "on": false});
    run.runtime.handle("playbook.stepTrialSet", off).unwrap();
    let (id, claim) = requested(&mut run, 1);
    look(&mut run);
    assert_eq!(state(&run, 1), State::Running);
    let planned = run.plan(&claim);
    run.answer(&planned.session_id, &id, PlaybookStepVerdict::Passed);
    look(&mut run);
    assert_eq!(state(&run, 1), State::Off);
}

#[test]
fn a_trial_the_restart_lost_says_so() {
    let mut run = with_steps();
    run_trial(&mut run, 1).unwrap();
    look(&mut run);
    assert_eq!(state(&run, 1), State::Running);
    run.runtime.tracker_runtime = Default::default();
    look(&mut run);
    assert_eq!(state(&run, 1), State::Failed);
    let playbook = run.runtime.store.playbook_for_project(&run.project);
    let trial = &playbook.unwrap().milestones[1].trials[0];
    assert!(
        trial
            .missing
            .as_deref()
            .unwrap()
            .contains("Run the trial again")
    );
    assert!(!trial.by_hand && !trial.only_shown);
}

#[test]
fn a_step_has_one_trial_at_a_time_and_only_where_an_agent_answers() {
    let mut run = with_steps();
    run_trial(&mut run, 0).unwrap();
    assert!(matches!(
        run_trial(&mut run, 0),
        Err(CoreError::InvalidParams(_))
    ));
    // Another step is another trial.
    run_trial(&mut run, 1).unwrap();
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
        run_trial(&mut run, 1),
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
    let (id, claim) = requested(&mut run, 1);
    run.plan(&claim);
    run.runtime.fail_playbook_evaluation_launch(&id).unwrap();
    let shown = trial(&run);
    assert_eq!(shown["outcome"], "failed");
    let evidence = shown["evidence"].as_str().unwrap();
    assert!(evidence.contains("could not start") && !evidence.contains("later"));
    assert_eq!(board(&run), before);
    assert!(run.runtime.playbook_evaluation.evaluations.is_empty());

    look(&mut run);
    assert_eq!(state(&run, 1), State::Failed);

    // Without a run there is no receipt either.
    let (_, claim) = requested(&mut run, 1);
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

    look(&mut run);

    // A route that broke is told too, and the trial can run again.
    let (_, claim) = requested(&mut run, 1);
    run.runtime
        .postpone_playbook_step(claim.capability.as_ref().unwrap(), u64::MAX);
    assert_eq!(trial(&run)["evidence"], STEP_TRIAL_CHANGED);
    assert_eq!(board(&run), before);
    assert!(run.claim("real").capability.is_some());
    look(&mut run);
    assert!(run_trial(&mut run, 1).is_ok());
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
    look(&mut run);
    assert!(run_trial(&mut run, 1).is_ok());
}
