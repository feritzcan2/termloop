use super::*;
use crate::companion_integrations::playbook_runtime::tests::{
    HEAD_A, import_pull_request_task, pipeline_runtime, pipeline_runtime_with_steward,
};
use termloop_terminal::TerminalService;

const NOW: u64 = 1_000_000;

fn reopened(root: &std::path::Path, product: DaemonProduct) -> CoreRuntime {
    CoreRuntime::open_for(
        product,
        root.join("state.json"),
        TerminalService::default(),
        2,
    )
    .unwrap()
}

#[test]
fn a_desktop_daemon_walks_its_own_tasks_and_leaves_imported_ones_alone() {
    let (mut teams, root, project_id) = pipeline_runtime();
    import_pull_request_task(&mut teams, &root, &project_id, Some(HEAD_A));
    drop(teams);

    let mut desktop = reopened(&root, DaemonProduct::Desktop);
    assert!(desktop.holds_teams_data());
    let mut asked = desktop
        .admit_due_playbook_steps(NOW)
        .iter()
        .map(|claim| claim.result["step"]["tasks"][0]["taskId"].clone())
        .collect::<Vec<_>>();
    asked.sort_by_key(ToString::to_string);
    assert_eq!(asked, ["task-1", "task-2"]);
    assert!(!desktop.playbook_automation_covers_task(&project_id, "pr-task"));
    drop(desktop);

    let mut teams = reopened(&root, DaemonProduct::Teams);
    let asked = teams.admit_due_playbook_steps(NOW);
    assert_eq!(asked.len(), 3);
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn a_desktop_daemon_follows_no_pull_requests_and_changes_nothing_of_them() {
    let (mut teams, root, project_id) = pipeline_runtime_with_steward(false);
    import_pull_request_task(&mut teams, &root, &project_id, Some(HEAD_A));
    drop(teams);
    let state = root.join("state.json");
    let before = std::fs::read(&state).unwrap();

    let mut desktop = reopened(&root, DaemonProduct::Desktop);
    assert!(desktop.due_task_source_refreshes(u64::MAX).is_empty());
    assert!(matches!(
        desktop.prepare_task_source_refresh("pr-source", 1, NOW),
        Err(CoreError::NeedsTeams)
    ));
    assert!(!desktop.playbook_automation_enabled(&project_id));
    assert!(desktop.admit_due_playbook_steps(NOW).is_empty());
    assert_eq!(desktop.next_tracker_schedule_epoch_ms(), None);
    assert!(desktop.plan_playbook_watches(NOW).is_empty());
    assert_eq!(std::fs::read(&state).unwrap(), before);
    drop(desktop);

    let teams = reopened(&root, DaemonProduct::Teams);
    assert_eq!(teams.due_task_source_refreshes(u64::MAX).len(), 1);
    assert!(teams.playbook_automation_enabled(&project_id));
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn only_a_state_with_teams_data_says_so() {
    let (runtime, root, _) = pipeline_runtime();
    assert!(!runtime.holds_teams_data());
    std::fs::remove_dir_all(root).ok();
}
