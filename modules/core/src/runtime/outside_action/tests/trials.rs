//! An action a person tries is the real one, but follows no answer.

use super::*;

fn try_it(fixture: &mut Fixture, extra: Value) -> Result<Value, CoreError> {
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
fn a_tried_action_is_the_real_one_and_follows_no_answer() {
    let mut fixture = Fixture::new();
    fixture.runtime().keep_run_history(true);
    let position = fixture.position();
    try_it(&mut fixture, json!({})).unwrap();
    assert_eq!(trials(&fixture)[0]["state"], "waiting");
    // One at a time.
    assert!(matches!(
        try_it(&mut fixture, json!({})),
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

    // The answer still gets its own, and the action can be tried again.
    fixture.answer(PlaybookStepVerdict::Passed, now + 3);
    assert_eq!(fixture.view()["state"], "waiting");
    try_it(&mut fixture, json!({})).unwrap();
    assert_eq!(trials(&fixture).as_array().unwrap().len(), 2);
}

#[test]
fn only_an_action_the_step_has_is_tried() {
    let mut fixture = Fixture::new();
    for missing in [
        json!({"answer": "no"}),
        json!({"kind": "comment"}),
        json!({"milestoneId": "gone"}),
        json!({"taskId": "gone"}),
    ] {
        assert!(matches!(
            try_it(&mut fixture, missing),
            Err(CoreError::NotFound)
        ));
    }
    assert!(matches!(
        try_it(&mut fixture, json!({"expectedRevision": 0})),
        Err(CoreError::RevisionConflict)
    ));
    // It has no pull request.
    assert!(matches!(
        try_it(&mut fixture, json!({"taskId": "task-1"})),
        Err(CoreError::InvalidParams(_))
    ));
    assert!(trials(&fixture).is_null());
}
