use serde_json::json;
use termloop_domain::RunNetwork;

use super::*;
use crate::runtime::playbook_evaluation::run_commands::tests::{Run, configuration};
use crate::runtime::playbook_evaluation::run_commands::{
    RUN_CONTAINERS_MAX, RUN_ENVIRONMENT_MISSING,
};
use crate::runtime::playbook_evaluation::run_container::ContainerProgram;
use crate::runtime::playbook_evaluation::run_container::tests::{FakeCli, exited};
use crate::runtime::playbook_evaluation::workspace::NO_FREE_WORKSPACE;
use crate::runtime::playbook_evaluation::workspace::tests::{
    install_fake_for, occupy_with_containers,
};

fn warmed(project: &str) -> ProjectRunEnvironment {
    ProjectRunEnvironment {
        network: RunNetwork::None,
        warm_up_commands: Some(vec!["npm ci --cache /cache".into()]),
        warm_up_network: Some(RunNetwork::Open),
        ..configuration(project)
    }
}

fn ready() -> Run {
    let mut run = Run::new("run");
    let environment = warmed(&run.project);
    run.save(environment);
    install_fake_for(&mut run.runtime, &run.project.clone());
    run
}

fn begin(run: &mut Run) -> Result<CacheWarmUpPlan, &'static str> {
    let params = json!({"projectId": run.project});
    run.runtime.begin_cache_warm_up(&params).unwrap()
}

fn warm(run: &mut Run) {
    let plan = begin(run).unwrap_or_else(|reason| panic!("{reason}"));
    finish(run, plan);
}

fn finish(run: &mut Run, plan: CacheWarmUpPlan) {
    let (project, run_id) = (plan.project_id().to_owned(), plan.run_id().to_owned());
    let end = plan.run();
    run.runtime
        .finish_cache_warm_up(&project, &run_id, end)
        .unwrap();
}

fn status(run: &Run) -> Value {
    run.runtime
        .get_project_run_environment(json!({"projectId": run.project}))
        .unwrap()["cache"]
        .clone()
}

fn current(run: &Run) -> Option<String> {
    Some(
        run.runtime
            .saved_run_cache(&run.project)?
            .current
            .as_ref()?
            .volume
            .clone(),
    )
}

/// An engine on which a warm-up's own command ends with `code`.
fn engine(run: &mut Run, code: i32) {
    let cli = FakeCli::new(move |call| {
        let command = call
            .last()
            .is_some_and(|last| last == "npm ci --cache /cache");
        exited(
            if command { code } else { 0 },
            if call.iter().any(|part| part.contains("du -sk")) {
                "1 /cache\n"
            } else if command {
                "from the tool"
            } else {
                ""
            },
        )
    });
    run.runtime
        .configure_run_containers(Arc::new(ContainerRuntime::with_cli(
            ContainerProgram::Docker,
            &run.root,
            cli.clone(),
        )));
    run.cli = cli;
}

#[test]
fn a_warm_up_runs_at_a_tracked_branch_and_becomes_what_runs_read() {
    let mut run = ready();
    engine(&mut run, 0);
    assert_eq!(
        run.runtime.run_cache_mount(&run.project),
        RunCacheMount::Empty
    );
    let branch = status(&run)["branches"][0].as_str().unwrap().to_owned();
    let plan = begin(&mut run).unwrap_or_else(|reason| panic!("{reason}"));
    // Never a pull request's code, and with its own network and commands.
    assert_eq!(plan.request.pull_request_number, None);
    assert_eq!(
        plan.request.commit,
        EvaluationCommit::Landed {
            branch: branch.clone(),
            commit: None,
            change: None,
        }
    );
    assert_eq!(plan.environment.network, RunNetwork::Open);
    assert!(status(&run)["warmingSinceEpochMs"].is_u64());
    assert!(matches!(begin(&mut run), Err(ALREADY_WARMING)));
    // It holds its place, and runs starting meanwhile are not affected.
    assert_eq!(run.runtime.playbook_evaluation.workspaces.leases.len(), 1);
    assert_eq!(
        run.runtime.run_cache_mount(&run.project),
        RunCacheMount::Empty
    );
    let volume = plan.volume.clone();
    finish(&mut run, plan);
    assert!(run.runtime.playbook_evaluation.workspaces.leases.is_empty());
    assert_eq!(
        run.runtime.run_cache_mount(&run.project),
        RunCacheMount::ReadOnly(volume.clone())
    );
    let status = status(&run);
    assert!(status.get("warmingSinceEpochMs").is_none());
    assert_eq!(status["current"]["branch"], branch.as_str());
    assert_eq!(status["lastWarmUp"]["outcome"], "succeeded");
    assert_eq!(
        status["lastWarmUp"]["commands"],
        json!([{"command": "npm ci --cache /cache", "outcome": "exited", "exitCode": 0, "output": "from the tool"}])
    );
    // The name on the engine is the server's own business.
    assert!(!status.to_string().contains(&volume));
    // The next run of the Project mounts it.
    let claim = run.claim("first");
    run.plan(&claim);
    let created = run.cli.calls_of("run").pop().unwrap();
    assert!(created.contains(&format!("{volume}:/cache:ro,nocopy")));
}

#[test]
fn only_a_whole_success_replaces_the_cache() {
    let mut run = ready();
    engine(&mut run, 0);
    warm(&mut run);
    let first = current(&run).unwrap();

    engine(&mut run, 1);
    warm(&mut run);
    assert_eq!(current(&run).as_ref(), Some(&first));
    let failed = status(&run);
    assert_eq!(failed["lastWarmUp"]["outcome"], "commandFailed");
    assert_eq!(failed["lastWarmUp"]["commands"][0]["exitCode"], 1);
    assert!(failed["current"].is_object());

    // Changed while it ran: what it made is not what the admin asked for.
    engine(&mut run, 0);
    let plan = begin(&mut run).unwrap_or_else(|reason| panic!("{reason}"));
    let mut changed = warmed(&run.project);
    changed.image = "node:24".into();
    run.save(changed);
    finish(&mut run, plan);
    assert_eq!(current(&run).as_ref(), Some(&first));
    assert_eq!(
        status(&run)["lastWarmUp"]["outcome"],
        "configurationChanged"
    );

    // A worker that did not come back.
    let plan = begin(&mut run).unwrap_or_else(|reason| panic!("{reason}"));
    run.runtime
        .finish_cache_warm_up(&run.project.clone(), plan.run_id(), CacheWarmUpEnd::lost())
        .unwrap();
    assert_eq!(current(&run).as_ref(), Some(&first));

    warm(&mut run);
    assert_ne!(current(&run), Some(first));
}

#[test]
fn a_warm_up_that_cannot_start_says_why() {
    let mut run = Run::new("run");
    assert!(matches!(begin(&mut run), Err(RUN_ENVIRONMENT_MISSING)));
    run.enable();
    assert!(matches!(begin(&mut run), Err(NO_WARM_UP_COMMANDS)));
    let mut elsewhere = warmed(&run.project);
    elsewhere.warm_up_branch = Some("not-tracked".into());
    run.save(elsewhere);
    install_fake_for(&mut run.runtime, &run.project.clone());
    assert!(matches!(begin(&mut run), Err(BRANCH_NOT_TRACKED)));
    let environment = warmed(&run.project);
    // The saved branch stays for a client that does not send one.
    run.save(ProjectRunEnvironment {
        warm_up_branch: Some(String::new()),
        ..environment.clone()
    });
    // Runs and warm-ups share the server's places.
    occupy_with_containers(&mut run.runtime, RUN_CONTAINERS_MAX, &environment);
    assert!(matches!(begin(&mut run), Err(NO_FREE_WORKSPACE)));
    run.runtime.playbook_evaluation.workspaces.leases.clear();
    assert!(begin(&mut run).is_ok());
    let configured = run.runtime.playbook_evaluation.workspaces.containers.take();
    run.runtime
        .playbook_evaluation
        .workspaces
        .caches
        .warming
        .clear();
    assert!(matches!(
        begin(&mut run),
        Err(CONTAINER_RUNTIME_UNAVAILABLE)
    ));
    assert!(configured.is_some());
    assert!(matches!(
        run.runtime
            .begin_cache_warm_up(&json!({"projectId": "absent"})),
        Err(CoreError::NotFound)
    ));
}

#[test]
fn a_replaced_cache_is_removed_once_no_run_reads_it() {
    let mut run = ready();
    engine(&mut run, 0);
    // The first look after a start finds what an earlier daemon left.
    assert!(run.runtime.cache_collection_is_due());
    assert!(!run.runtime.cache_collection_is_due());
    run.runtime.cache_collection_succeeded();
    warm(&mut run);
    let first = current(&run).unwrap();
    assert!(!run.runtime.cache_collection_is_due());

    let claim = run.claim("first");
    run.plan(&claim);
    let plan = begin(&mut run).unwrap_or_else(|reason| panic!("{reason}"));
    let second = plan.volume.clone();
    let everything = || vec![first.clone(), second.clone(), "older".to_owned()];
    assert_eq!(run.runtime.unneeded_cache_volumes(everything()), ["older"]);
    finish(&mut run, plan);
    // The run under way still reads the first.
    assert_eq!(run.runtime.unneeded_cache_volumes(everything()), ["older"]);
    assert!(!run.runtime.cache_collection_is_due());
    run.runtime.playbook_evaluation.workspaces.leases.clear();
    assert!(run.runtime.cache_collection_is_due());
    assert_eq!(
        run.runtime.unneeded_cache_volumes(everything()),
        [first.clone(), "older".to_owned()]
    );
    run.runtime.cache_collection_succeeded();

    // Without warm-up commands the Project has no cache.
    let mut without = warmed(&run.project);
    without.warm_up_commands = Some(vec![]);
    run.save(without);
    assert_eq!(
        run.runtime.run_cache_mount(&run.project),
        RunCacheMount::None
    );
    assert!(run.runtime.cache_collection_is_due());
    assert!(
        run.runtime
            .unneeded_cache_volumes(everything())
            .contains(&second)
    );
}

#[test]
fn a_failed_warm_ups_volume_is_unneeded() {
    let mut run = ready();
    engine(&mut run, 1);
    run.runtime.cache_collection_succeeded();
    let plan = begin(&mut run).unwrap_or_else(|reason| panic!("{reason}"));
    let volume = plan.volume.clone();
    assert!(!run.runtime.cache_collection_is_due());
    finish(&mut run, plan);
    assert!(run.runtime.cache_collection_is_due());
    assert_eq!(
        run.runtime.unneeded_cache_volumes(vec![volume.clone()]),
        [volume]
    );
}

#[test]
fn a_step_whose_cache_is_gone_waits_for_the_next_warm_up() {
    let mut run = ready();
    engine(&mut run, 0);
    let first = run.claim("first");
    let step = run.runtime.lease_evaluation_workspace(&first).unwrap();
    assert!(matches!(
        step,
        crate::runtime::playbook_evaluation::workspace::EvaluationWorkspaceStep::Prepare(_)
    ));
    let failure = crate::runtime::playbook_evaluation::workspace::EvaluationWorkspaceFailure::Run(
        RunContainerFailure::CacheMissing,
    );
    let answered = run
        .runtime
        .settle_evaluation_workspace(&first, Err(failure))
        .unwrap()
        .unwrap();
    assert_eq!(answered["evaluation"]["reason"], RUN_CACHE_MISSING);
    warm(&mut run);
    assert!(run.claim("next").capability.is_some());
}
