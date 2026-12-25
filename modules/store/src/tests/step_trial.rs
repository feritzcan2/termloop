use termloop_domain::{PlaybookStepTrial, StepHelpRecord, StepHelpState};

use super::playbook::project_with_pipeline;
use super::*;

fn help(id: &str, state: StepHelpState) -> StepHelpRecord {
    StepHelpRecord {
        id: id.into(),
        project_id: "project-a".into(),
        milestone_id: "pr-approved".into(),
        milestone_title: "PR approved".into(),
        action: None,
        run_id: "check-1".into(),
        started_at_epoch_ms: 5,
        finished_at_epoch_ms: (state != StepHelpState::Running).then_some(9),
        state,
        detail: None,
        commands: None,
    }
}

#[test]
fn a_helpers_run_and_its_trial_are_one_commit_beside_the_document() {
    let (path, mut store, authority) = project_with_pipeline("step-trial");
    let before = store.playbook_configurations()[0].clone();
    // A state without any reads as before.
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(!written.contains("step_helps") && !written.contains("\"trials\""));

    let trial = PlaybookStepTrial::open(None, "asked".into(), 3);
    store
        .keep_step_help(
            &authority,
            help("one", StepHelpState::Running),
            Some(vec![trial.clone()]),
        )
        .unwrap();
    let kept = store.playbook_configurations()[0].clone();
    assert_eq!(kept.revision, before.revision);
    assert_eq!(kept.milestones[0].trials, vec![trial.clone()]);

    // Neither is there without the other.
    let twice = vec![trial.clone(), trial];
    assert!(matches!(
        store.keep_step_help(&authority, help("two", StepHelpState::Running), Some(twice)),
        Err(StoreError::ConstraintViolation)
    ));
    assert_eq!(store.step_helps(), [help("one", StepHelpState::Running)]);
    assert_eq!(store.playbook_configurations()[0], kept);

    drop(store);
    let mut store = Store::open(&path).unwrap();
    store
        .interrupt_step_helps_on_restart(&authority, 20)
        .unwrap();
    assert_eq!(store.step_helps()[0].state, StepHelpState::Interrupted);
    assert_eq!(store.playbook_configurations()[0], kept);
    store
        .delete_project_and_related_records(&authority, "project-a")
        .unwrap();
    assert!(store.step_helps().is_empty());
    let _ = std::fs::remove_file(&path);
}
