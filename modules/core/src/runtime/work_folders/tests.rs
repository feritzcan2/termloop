use serde_json::json;
use termloop_domain::{ProjectRunEnvironment, RunNetwork};

use super::*;
use crate::EvaluationWorkspaceStep;
use crate::runtime::playbook_evaluation::run_commands::tests::{Run, configuration};
use crate::runtime::playbook_evaluation::workspace::tests::occupy_with_containers;

fn folders(run: &Run) -> ProjectWorkFolders {
    let mut folders = run.runtime.work_folders();
    assert_eq!(folders.len(), 1);
    folders.remove(0)
}

#[test]
fn a_place_names_its_run_once_that_is_listed() {
    let mut run = Run::new("read");
    let unused = folders(&run);
    assert_eq!(unused.project_id, run.project);
    assert_eq!((unused.busy.len(), unused.waiting), (0, 0));

    let before = termloop_platform::current_epoch_ms();
    let claim = run.claim("check-1");
    let EvaluationWorkspaceStep::Prepare(plan) =
        run.runtime.lease_evaluation_workspace(&claim).unwrap()
    else {
        panic!("a workspace is free");
    };
    let place = folders(&run).busy.remove(0);
    assert!(place.since_epoch_ms >= before);
    assert!(place.step.is_some() && place.run.title.is_some());
    assert_eq!(place.run.id, None);

    let prepared = plan.prepare();
    run.runtime
        .settle_evaluation_workspace(&claim, prepared)
        .unwrap();
    run.runtime.plan_playbook_evaluation(&claim).unwrap();
    let started = folders(&run).busy.remove(0);
    assert_eq!(started.run.kind, Some(AgentRunKind::Check));
    assert_eq!(started.run.id.as_deref(), Some("check-1"));
    assert_eq!(started.since_epoch_ms, place.since_epoch_ms);
}

#[test]
fn a_check_without_a_place_waits_until_it_is_asked_again() {
    let mut run = Run::new("run");
    run.enable();
    occupy_with_containers(&mut run.runtime, 4, &configuration("elsewhere"));
    let claim = run.claim("check-1");
    assert_eq!(run.wait_reason(&claim), NO_FREE_WORKSPACE);
    let waiting = folders(&run);
    assert_eq!((waiting.busy.len(), waiting.waiting), (0, 1));

    run.runtime.end_fixer_workspace("run-0");
    let claim = run.claim("check-2");
    assert!(claim.capability.is_some());
    assert_eq!(folders(&run).waiting, 0);
}

#[test]
fn a_cache_warm_up_has_a_place_and_no_run() {
    let mut run = Run::new("read");
    let project = run.project.clone();
    run.claim("check-1");
    run.save(ProjectRunEnvironment {
        network: RunNetwork::None,
        warm_up_commands: Some(vec!["npm ci --cache /cache".into()]),
        warm_up_network: Some(RunNetwork::Open),
        ..configuration(&project)
    });
    let planned = run
        .runtime
        .begin_cache_warm_up(&json!({"projectId": project}))
        .unwrap();
    assert!(planned.is_ok());
    let place = folders(&run).busy.remove(0);
    assert!(place.warm_up);
    assert_eq!((place.run, place.step), (RunLabel::default(), None));
}
