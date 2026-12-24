use crate::runtime::playbook_evaluation::run_commands::tests::Run;

#[test]
fn a_run_is_at_work_until_it_is_answered_and_names_its_change() {
    let mut run = Run::new("read");
    assert!(run.runtime.server_activity().containers.is_none());
    run.enable();
    assert!(run.runtime.server_activity().containers.is_some());

    let claim = run.claim("check-1");
    let planned = run.plan(&claim);
    run.register(&planned.session_id, "check-1", "token");
    let activity = run.runtime.server_activity();
    let label = &activity.runs["check-1"];
    assert_eq!(label.project_id.as_deref(), Some(run.project.as_str()));
    let agent = activity
        .agents
        .iter()
        .find(|agent| agent.key.starts_with(&planned.session_id))
        .unwrap();
    assert!(agent.at_work);
    assert_eq!(agent.root_process, None);
    assert_eq!(agent.label.id.as_deref(), Some("check-1"));
    assert!(agent.label.title.is_some());

    // Its run is forgotten, its Session is not.
    run.runtime.playbook_evaluation.evaluations.clear();
    let activity = run.runtime.server_activity();
    let agent = activity
        .agents
        .iter()
        .find(|agent| agent.key.starts_with(&planned.session_id))
        .unwrap();
    assert!(!agent.at_work);
}
