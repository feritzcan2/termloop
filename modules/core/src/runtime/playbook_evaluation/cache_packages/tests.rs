use serde_json::json;
use termloop_domain::ProjectRunEnvironment;
use termloop_teams_containers::ContainerProgram;
use termloop_teams_containers::test_support::{FakeCli, exited};

use super::*;
use crate::runtime::playbook_evaluation::run_commands::tests::{Run, configuration};
use crate::runtime::playbook_evaluation::workspace::tests::install_fake_for;

const LATER: u64 = u64::MAX / 2;

/// A Project with a warm cache on an engine whose runs name `missing`.
fn ready(missing: &'static str, comes: bool) -> Run {
    let mut run = Run::new("run");
    let environment = ProjectRunEnvironment {
        warm_up_commands: Some(vec!["warm".into()]),
        warm_up_network: Some(RunNetwork::Open),
        ..configuration(&run.project)
    };
    run.save(environment);
    install_fake_for(&mut run.runtime, &run.project.clone());
    let cli = FakeCli::new(move |call| {
        let last = call.last().unwrap();
        if call.iter().any(|part| part.contains("du -sk")) {
            let folders = call.iter().skip_while(|part| *part != "termloop").skip(1);
            return exited(0, &"1 x\n".repeat(folders.count()));
        }
        if last.starts_with("[ -d /cache ] && cd /cache") {
            return exited(0, missing);
        }
        let packages = last
            .split_once("\nset -- ")
            .and_then(|(_, rest)| rest.lines().next())
            .filter(|_| comes);
        let came = packages
            .into_iter()
            .flat_map(|packages| packages.split(' '));
        exited(
            0,
            &came
                .map(|one| format!("termloop-fetched {one}\n"))
                .collect::<String>(),
        )
    });
    run.runtime
        .configure_run_containers(Arc::new(ContainerRuntime::with_cli(
            ContainerProgram::Docker,
            &run.root,
            cli.clone(),
        )));
    run.cli = cli;
    warm(&mut run);
    run
}

fn warm(run: &mut Run) {
    let project = run.project.clone();
    let plan = run
        .runtime
        .begin_cache_warm_up(&json!({"projectId": project}))
        .unwrap();
    let plan = plan.unwrap_or_else(|reason| panic!("{reason}"));
    let run_id = plan.run_id().to_owned();
    let end = plan.run();
    run.runtime
        .finish_cache_warm_up(&project, &run_id, end)
        .unwrap();
}

/// A whole run of an agent, up to the removal of its container.
fn agent_runs(run: &mut Run) {
    let claim = run.claim("first");
    run.plan(&claim);
    // Nothing the server does by itself begins beside it.
    assert!(run.runtime.begin_package_fetch(LATER).is_none());
    let run_id = claim.capability.unwrap().check_id;
    run.runtime.playbook_evaluation.evaluations.clear();
    run.runtime.end_evaluation_workspace_lease(&run_id);
    for ended in run.runtime.take_ended_run_containers() {
        let removed = ended.remove();
        run.runtime.settle_ended_run_container(ended, removed);
    }
    assert!(run.runtime.playbook_evaluation.workspaces.leases.is_empty());
}

/// As the end of one more run does.
fn names_again(run: &mut Run, packages: &[RunPackage]) {
    let project = run.project.clone();
    run.runtime
        .note_missing_packages(&project, packages.to_vec());
}

fn cache(run: &Run) -> ProjectRunCache {
    run.runtime.saved_run_cache(&run.project).unwrap().clone()
}

fn fetch(run: &mut Run, now: u64) -> bool {
    let Some(plan) = run.runtime.begin_package_fetch(now) else {
        return false;
    };
    let run_id = plan.run_id().to_owned();
    let end = plan.run();
    let project = run.project.clone();
    run.runtime
        .finish_package_fetch(&project, &run_id, end)
        .unwrap();
    assert!(run.runtime.playbook_evaluation.workspaces.leases.is_empty());
    true
}

const MISSING: &str = "nuget\txunit/2.9.0/.nupkg.metadata\nnuget\t$(id)/1.0.0/.nupkg.metadata\ncargo\tserde-1.0.0.crate\n";

#[test]
fn what_one_run_downloaded_is_there_for_the_next_ones() {
    let mut run = ready(MISSING, true);
    let first = cache(&run).current.unwrap();
    assert!(!fetch(&mut run, LATER));
    agent_runs(&mut run);
    let wanted = cache(&run).packages.unwrap().wanted;
    let names = wanted.iter().map(|package| package.name.as_str());
    assert_eq!(names.collect::<Vec<_>>(), ["xunit", "serde"]);
    // Its names only; the new cache is made by the server.
    assert_eq!(cache(&run).current.unwrap(), first);

    assert!(fetch(&mut run, LATER));
    let kept = cache(&run);
    let current = kept.current.unwrap();
    assert_ne!(current.volume, first.volume);
    assert_eq!(
        (current.branch, current.commit),
        (first.branch, first.commit)
    );
    assert_eq!(kept.packages.as_ref().unwrap().kept, wanted);
    let created = run.cli.calls_of("run");
    let filled = created
        .iter()
        .find(|call| call.iter().any(|part| part.contains("/cache-before")))
        .unwrap();
    assert!(filled.contains(&format!("{}:/cache-before:ro,nocopy", first.volume)));
    assert!(filled.contains(&format!("{}:/cache:rw,nocopy", current.volume)));
    // The old one is of no use any more.
    assert_eq!(
        run.runtime
            .unneeded_cache_volumes(vec![first.volume.clone(), current.volume]),
        [first.volume]
    );
    // It has them now, and so has every later cache.
    names_again(&mut run, &wanted);
    assert!(!fetch(&mut run, u64::MAX));
    warm(&mut run);
    assert_eq!(cache(&run).packages.unwrap().kept, wanted);
}

#[test]
fn what_does_not_come_changes_nothing_and_is_not_asked_for_again_and_again() {
    let mut run = ready(MISSING, false);
    let first = cache(&run).current.unwrap();
    agent_runs(&mut run);
    let wanted = cache(&run).packages.unwrap().wanted;
    assert!(fetch(&mut run, LATER));
    assert_eq!(cache(&run).current.unwrap(), first);
    assert!(cache(&run).packages.unwrap().wanted.is_empty());
    names_again(&mut run, &wanted);
    let fetched = cache(&run).packages.unwrap().fetched_at_epoch_ms.unwrap();
    assert!(!fetch(&mut run, fetched + FETCH_EVERY_MS - 1));
    assert!(fetch(&mut run, fetched + FETCH_EVERY_MS));
}

#[test]
fn another_cache_made_meanwhile_stays() {
    let mut run = ready(MISSING, true);
    agent_runs(&mut run);
    let plan = run.runtime.begin_package_fetch(LATER).unwrap();
    // A run that starts now does not wait for it.
    assert!(run.runtime.place_for_container(&run.project).is_ok());
    let mut other = cache(&run);
    other.current.as_mut().unwrap().volume = "termloop-run-9-cache".into();
    run.runtime.keep_run_cache(other.clone()).unwrap();
    let run_id = plan.run_id().to_owned();
    let end = plan.run();
    let project = run.project.clone();
    run.runtime
        .finish_package_fetch(&project, &run_id, end)
        .unwrap();
    let now = cache(&run);
    assert_eq!(now.current, other.current);
    assert_eq!(now.packages.unwrap().wanted, other.packages.unwrap().wanted);
}
