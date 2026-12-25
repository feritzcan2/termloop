//! The trial of an action a person starts is the real one, but follows no answer.

use super::*;

fn run_trial(fixture: &mut Fixture, extra: Value) -> Result<Value, CoreError> {
    let project = fixture.run.project.clone();
    let playbook = fixture.runtime().store.playbook_for_project(&project);
    let step = playbook.unwrap().milestones[0].id.clone();
    let mut params = json!({
        "projectId": project, "taskId": "pr-task", "milestoneId": step,
        "answer": "yes", "kind": "agent",
    });
    for (name, value) in extra.as_object().unwrap() {
        params[name] = value.clone();
    }
    fixture.runtime().handle("playbook.tryAction", params)
}

fn trials(fixture: &Fixture) -> Value {
    let project = &fixture.run.project;
    let params = json!({"projectId": project});
    fixture.run.runtime.playbook_runtime(params).unwrap()["actionTrials"].clone()
}

#[test]
fn a_trial_by_hand_acts_once_for_real_and_follows_no_answer() {
    let mut fixture = Fixture::new();
    fixture.runtime().keep_run_history(true);
    let position = fixture.position();
    run_trial(&mut fixture, json!({})).unwrap();
    assert_eq!(trials(&fixture)[0]["state"], "waiting");
    // One at a time.
    assert!(matches!(
        run_trial(&mut fixture, json!({})),
        Err(CoreError::InvalidParams(_))
    ));

    let now = termloop_platform::current_epoch_ms();
    let (_, planned) = fixture.start(now);
    let prompt = planned.launch.delivered_prompt().unwrap();
    assert!(prompt.contains("Write Dana.") && prompt.contains(HEAD_A));
    assert!(planned.launch.args().join(" ").contains(SEND));
    let done = json!({"outcome": "done", "message": "Wrote Dana."});
    fixture.report(done, now + 2).unwrap();
    assert_eq!(trials(&fixture)[0]["message"], "Wrote Dana.");
    // Nothing the change's own actions, answers, or place are read from.
    assert!(fixture.view().is_null());
    assert_eq!(fixture.position(), position);
    let store = &fixture.run.runtime.store;
    assert!(store.playbook_step_progress().is_empty());
    let listed = fixture.runtime().handle("agentRun.list", json!({}));
    assert_eq!(listed.unwrap()["entries"][0]["trial"], true);

    // It acts once, and no helper has it act again.
    fixture.runtime().advance_step_trials(now + 3);
    let trial = first_run(&fixture);
    assert_eq!(
        (trial.state, trial.by_hand),
        (termloop_domain::PlaybookStepTrialState::Done, false)
    );
    assert!(fixture.runtime().plan_due_step_helps(now + 3).0.is_empty());
    assert!(fixture.nothing_starts(now + 3));

    // The answer still gets its own, and the trial can run again.
    fixture.answer(PlaybookStepVerdict::Passed, now + 3);
    assert_eq!(fixture.view()["state"], "waiting");
    run_trial(&mut fixture, json!({})).unwrap();
    assert_eq!(trials(&fixture).as_array().unwrap().len(), 2);
}

#[test]
fn only_an_action_the_step_has_gets_a_trial() {
    let mut fixture = Fixture::new();
    for missing in [
        json!({"answer": "no"}),
        json!({"kind": "comment"}),
        json!({"milestoneId": "gone"}),
        json!({"taskId": "gone"}),
    ] {
        assert!(matches!(
            run_trial(&mut fixture, missing),
            Err(CoreError::NotFound)
        ));
    }
    assert!(matches!(
        run_trial(&mut fixture, json!({"expectedRevision": 0})),
        Err(CoreError::RevisionConflict)
    ));
    // It has no pull request.
    assert!(matches!(
        run_trial(&mut fixture, json!({"taskId": "task-1"})),
        Err(CoreError::InvalidParams(_))
    ));
    assert!(trials(&fixture).is_null());
}

fn first_run(fixture: &Fixture) -> termloop_domain::PlaybookStepTrial {
    let playbook = fixture
        .run
        .runtime
        .store
        .playbook_for_project(&fixture.run.project);
    let trials = &playbook.unwrap().milestones[0].trials;
    let trial = trials.iter().find(|trial| trial.action.is_some());
    trial.unwrap().clone()
}

#[test]
fn an_actions_first_run_is_its_trial_and_is_never_done_twice() {
    use termloop_domain::PlaybookStepTrialState as State;
    for (outcome, state) in [("done", State::Done), ("failed", State::Failed)] {
        let mut fixture = Fixture::new();
        let now = termloop_platform::current_epoch_ms();
        fixture.runtime().advance_step_trials(now);
        assert_eq!(first_run(&fixture).state, State::Open);
        fixture.answer(PlaybookStepVerdict::Passed, now + 1);
        let (_, planned) = fixture.start(now + 2);
        fixture.runtime().advance_step_trials(now + 3);
        assert_eq!(first_run(&fixture).state, State::Running);
        assert_eq!(trials(&fixture)[0]["first"], true);
        let report = json!({"outcome": outcome, "message": "Dana is away."});
        fixture.report(report, now + 4).unwrap();
        fixture.runtime().advance_step_trials(now + 5);
        let trial = first_run(&fixture);
        assert_eq!(trial.state, state);
        let missing = trial.missing.as_deref();
        assert_eq!(missing, (state == State::Failed).then_some("Dana is away."));
        // No helper and no other run, now or later.
        let later = now + 48 * 60 * 60_000;
        fixture.runtime().advance_step_trials(later);
        assert!(fixture.runtime().plan_due_step_helps(later).0.is_empty());
        assert_eq!(first_run(&fixture).runs, trial.runs);
        assert_eq!(fixture.runtime().store.playbook_action_runs().len(), 1);
        assert!(fixture.nothing_starts(later));
        if state == State::Failed {
            // A person repeats it, and it works.
            fixture.agent_ends(&planned.session_id);
            let project = fixture.run.project.clone();
            let run_id = trial.runs[0].clone();
            let again = json!({"projectId": project, "actionRunId": run_id});
            let runtime = fixture.runtime();
            runtime.handle("playbook.actionRunAgain", again).unwrap();
            fixture.start(now + 10);
            let report = json!({"outcome": "done", "message": "Wrote Dana."});
            fixture.report(report, now + 11).unwrap();
            fixture.runtime().advance_step_trials(now + 12);
            let trial = first_run(&fixture);
            assert_eq!((trial.state, trial.missing), (State::Done, None));
        }
    }
}
