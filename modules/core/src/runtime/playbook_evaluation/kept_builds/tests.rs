use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::json;
use termloop_domain::{ProvedCommands, RunNetwork};
use termloop_teams_containers::test_support::{FakeCli, exited};
use termloop_teams_containers::{ContainerProgram, ContainerRuntime};

use super::*;
use crate::runtime::playbook_evaluation::run_commands::tests::{Run, configuration};
use crate::runtime::playbook_evaluation::workspace::EvaluationWorkspaceStep;
use crate::runtime::playbook_evaluation::workspace::tests::install_fake_for;

const GB_IN_KB: u64 = 1_024 * 1_024;

/// A Project with a warm cache whose setup proved `make`. `make` ends with
/// `code`, and the engine has `free_gb` of disk left.
struct Fixture {
    run: Run,
    code: Arc<AtomicU64>,
    free_gb: Arc<AtomicU64>,
}

fn ready() -> Fixture {
    let mut run = Run::new("run");
    let (code, free_gb) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(100)));
    run.save(ProjectRunEnvironment {
        workspace_storage: Some(RunWorkspaceStorage::Disk),
        warm_up_commands: Some(vec!["warm".into()]),
        warm_up_network: Some(RunNetwork::Open),
        ..configuration(&run.project)
    });
    install_fake_for(&mut run.runtime, &run.project.clone());
    let (ends, free) = (code.clone(), free_gb.clone());
    let cli = FakeCli::new(move |call| {
        let last = call.last().unwrap();
        if call.iter().any(|part| part.contains("statfs")) {
            let free = free.load(Ordering::Relaxed) * GB_IN_KB;
            return exited(0, &format!("{free}\n"));
        }
        if call.iter().any(|part| part.contains("MemTotal")) {
            return exited(0, "8\t8589934592\t/engine\tOrbStack\n");
        }
        if last.ends_with("du -sk /workspace") {
            return exited(0, "3000\t/workspace\n");
        }
        if call.iter().any(|part| part.contains("du -sk")) {
            let folders = call.iter().skip_while(|part| *part != "termloop").skip(1);
            return exited(0, &"1 x\n".repeat(folders.count()));
        }
        let is_make = last == "make";
        let code = if is_make {
            ends.load(Ordering::Relaxed)
        } else {
            0
        };
        exited(i32::try_from(code).unwrap(), "")
    });
    run.runtime
        .configure_run_containers(Arc::new(ContainerRuntime::with_cli(
            ContainerProgram::Docker,
            &run.root,
            cli.clone(),
        )));
    run.cli = cli;
    let project = run.project.clone();
    let plan = run
        .runtime
        .begin_cache_warm_up(&json!({"projectId": project}))
        .unwrap()
        .unwrap_or_else(|reason| panic!("{reason}"));
    let run_id = plan.run_id().to_owned();
    let end = plan.run();
    run.runtime
        .finish_cache_warm_up(&project, &run_id, end)
        .unwrap();
    let mut fixture = Fixture { run, code, free_gb };
    fixture.proves("make");
    fixture
}

impl Fixture {
    fn proves(&mut self, build: &str) {
        let project = self.run.project.clone();
        let proved = ProvedCommands {
            image: "node:22".into(),
            build: build.into(),
            test: None,
            configuration: None,
            foreign_runtimes: vec![],
        };
        let runtime = &mut self.run.runtime;
        runtime
            .keep_proved_commands(&project, Some(proved))
            .unwrap();
    }

    fn cache(&self) -> ProjectRunCache {
        let project = &self.run.project;
        self.run.runtime.saved_run_cache(project).unwrap().clone()
    }

    fn builds(&self) -> KeptBuilds {
        self.cache().builds.unwrap_or_default()
    }

    fn change(&mut self, change: impl FnOnce(&mut KeptBuilds)) {
        let mut cache = self.cache();
        change(cache.builds.get_or_insert_default());
        self.run.runtime.keep_run_cache(cache).unwrap();
    }

    /// As the end of a run does that had something to build.
    fn wants(&mut self, at: u64) {
        self.change(|builds| builds.wanted_at_epoch_ms = Some(at));
    }

    fn build(&mut self, now: u64) -> bool {
        let Some(plan) = self.run.runtime.begin_kept_build(now) else {
            return false;
        };
        let run_id = plan.run_id().to_owned();
        let end = plan.run();
        let project = self.run.project.clone();
        let runtime = &mut self.run.runtime;
        runtime.finish_kept_build(&project, &run_id, end).unwrap();
        assert!(runtime.playbook_evaluation.workspaces.leases.is_empty());
        true
    }

    fn made(&self) -> usize {
        let calls = self.run.cli.calls_of("exec");
        let makes = |call: &&Vec<String>| call.last().unwrap() == "make";
        calls.iter().filter(makes).count()
    }
}

fn now() -> u64 {
    termloop_platform::current_epoch_ms()
}

#[test]
fn a_branch_is_built_once_a_run_wanted_it_and_kept() {
    let mut fixture = ready();
    assert!(!fixture.build(now()));
    fixture.wants(now());
    assert!(fixture.build(now()));
    let kept = fixture.builds().current.unwrap();
    assert_eq!(
        (kept.place.size_mb, kept.made_with.build.as_str()),
        (Some(3), "make")
    );
    // Its own volume, which no collection takes.
    let volume = kept.place.volume;
    let created = fixture.run.cli.calls_of("volume");
    assert!(created.iter().any(|call| call.last() == Some(&volume)));
    let runtime = &fixture.run.runtime;
    assert!(
        runtime
            .unneeded_cache_volumes(vec![volume.clone()])
            .is_empty()
    );

    // Unchanged sources are not built again, however often runs want it.
    fixture.wants(now() + HOUR_MS);
    assert!(!fixture.build(now() + HOUR_MS / 2));
    assert!(fixture.build(now() + 2 * HOUR_MS));
    assert_eq!(fixture.made(), 1);
    assert_eq!(fixture.builds().current.unwrap().place.volume, volume);
}

#[test]
fn what_a_helper_finds_out_and_its_proof_never_begin_from_a_kept_build() {
    let mut fixture = ready();
    fixture.wants(now());
    assert!(fixture.build(now()));
    let volume = fixture.builds().current.unwrap().place.volume;
    let claim = fixture.run.claim("first");
    let planned = fixture
        .run
        .runtime
        .lease_evaluation_workspace(&claim)
        .unwrap();
    let EvaluationWorkspaceStep::Prepare(plan) = planned else {
        panic!("it has a workspace");
    };
    let project = fixture.run.project.clone();
    assert_ne!(fixture.run.runtime.kept_tree(&project), KeptTree::None);
    let looked_for = |cli: &FakeCli| {
        let asked = cli.calls_of("volume").into_iter();
        asked
            .filter(|call| call[1] == "inspect" && call.last() == Some(&volume))
            .count()
    };
    let before = looked_for(&fixture.run.cli);
    let (_prepared, proof) = plan.prepare_to_prove().unwrap();
    let way = serde_json::from_value(json!({"commands": [{"command": "make"}]})).unwrap();
    assert!(proof.repeats(&way).is_ok());
    assert_eq!(looked_for(&fixture.run.cli), before);
}

#[test]
fn a_build_makes_way_for_every_run() {
    let mut fixture = ready();
    fixture.wants(now());
    let claim = fixture.run.claim("first");
    fixture.run.plan(&claim);
    assert!(fixture.run.runtime.begin_kept_build(now()).is_none());
    let runtime = &mut fixture.run.runtime;
    runtime.playbook_evaluation.workspaces.leases.clear();
    let plan = runtime.begin_kept_build(now()).unwrap();
    // It takes no place of a run and is in no list of theirs.
    assert!(runtime.place_for_container(&fixture.run.project).is_ok());
    assert!(runtime.work_folders()[0].busy.is_empty());
    let status = runtime.run_cache_status(&fixture.run.project);
    assert!(status["buildingSinceEpochMs"].is_u64());
    assert_eq!(
        runtime.container_runs_at_work()[0].0.kind,
        ContainerRunKind::BranchBuild
    );
    // The volume it fills stays, also when another collection looks.
    let volume = plan.volume.clone();
    assert!(runtime.unneeded_cache_volumes(vec![volume]).is_empty());
}

#[test]
fn a_failed_build_leaves_nothing_and_waits_for_other_sources() {
    let mut fixture = ready();
    fixture.code.store(1, Ordering::Relaxed);
    fixture.wants(now());
    assert!(fixture.build(now()));
    let builds = fixture.builds();
    assert_eq!(builds.current, None);
    let last = builds.last_try.unwrap();
    assert_eq!(last.outcome, KeptBuildOutcome::Failed);
    fixture.wants(now() + HOUR_MS);
    assert!(fixture.build(now() + 2 * HOUR_MS));
    assert_eq!(fixture.made(), 1);
    // Another command is another matter.
    fixture.proves("make all");
    fixture.wants(now() + 3 * HOUR_MS);
    assert!(fixture.build(now() + 4 * HOUR_MS));
    assert!(fixture.builds().current.is_some());
}

#[test]
fn what_other_rules_refused_is_built_again() {
    let mut fixture = ready();
    fixture.code.store(1, Ordering::Relaxed);
    fixture.wants(now());
    assert!(fixture.build(now()));
    let mut cache = fixture.run.runtime.store.project_run_caches()[0].clone();
    let last = cache.builds.as_mut().unwrap().last_try.as_mut().unwrap();
    last.rules = None;
    fixture.run.runtime.keep_run_cache(cache).unwrap();
    fixture.code.store(0, Ordering::Relaxed);
    // At once, as that try says nothing about these rules.
    let soon = now() + 60_000;
    fixture.wants(soon);
    assert!(fixture.build(soon));
    assert!(fixture.builds().current.is_some());
}

#[test]
fn a_build_that_gave_way_did_not_fail() {
    let killed = |gave_way| BuiltTree {
        failure: None,
        commands: vec![termloop_invocation::PlaybookEvaluatorSetupCommand {
            command: "make".into(),
            outcome: Outcome::Exited(137),
            output: String::new(),
        }],
        kept_mb: None,
        gave_way,
        leftover: None,
    };
    assert!(failed_itself(&killed(false)) && !failed_itself(&killed(true)));
}

#[test]
fn without_room_on_the_disk_nothing_is_built() {
    let mut fixture = ready();
    fixture.free_gb.store(24, Ordering::Relaxed);
    fixture.wants(now());
    assert!(fixture.build(now()));
    assert_eq!(fixture.made(), 0);
    let last = fixture.builds().last_try.unwrap();
    assert_eq!(last.outcome, KeptBuildOutcome::Interrupted);
}

#[test]
fn what_no_run_can_begin_from_any_more_goes() {
    let mut fixture = ready();
    fixture.wants(now());
    assert!(fixture.build(now()));
    let volume = fixture.builds().current.unwrap().place.volume;
    // The setup proved something else.
    fixture.proves("make release");
    let project = fixture.run.project.clone();
    assert_eq!(fixture.run.runtime.kept_tree(&project), KeptTree::None);
    assert!(!fixture.build(now()));
    assert_eq!(fixture.builds().current, None);
    let runtime = &mut fixture.run.runtime;
    assert_eq!(
        runtime.unneeded_cache_volumes(vec![volume.clone()]),
        [volume]
    );

    fixture.wants(now() + HOUR_MS);
    assert!(fixture.build(now() + 2 * HOUR_MS));
    assert!(fixture.builds().current.is_some());
    // Nobody wants it, so it only grows old.
    fixture.change(|builds| builds.wanted_at_epoch_ms = None);
    assert!(!fixture.build(now() + USED_FOR_MS));
    assert_eq!(fixture.builds().current, None);
}

#[test]
fn a_build_whose_worker_is_lost_changes_nothing() {
    let mut fixture = ready();
    fixture.wants(now());
    let plan = fixture.run.runtime.begin_kept_build(now()).unwrap();
    let project = fixture.run.project.clone();
    let runtime = &mut fixture.run.runtime;
    runtime
        .finish_kept_build(&project, plan.run_id(), KeptBuildEnd::lost())
        .unwrap();
    assert_eq!(fixture.builds().current, None);
    assert!(!fixture.build(now()));
}

#[test]
fn a_run_begins_from_what_was_kept() {
    let mut fixture = ready();
    fixture.wants(now());
    assert!(fixture.build(now()));
    let volume = fixture.builds().current.unwrap().place.volume;
    let claim = fixture.run.claim("first");
    fixture.run.plan(&claim);
    let asked = fixture.run.cli.calls_of("volume");
    // The fake says of no volume whose it is, so the run copies its commit.
    assert!(
        asked
            .iter()
            .any(|call| call[1] == "inspect" && call.last() == Some(&volume))
    );
}
