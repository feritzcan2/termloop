use super::super::images::{EngineKind, EngineMachine};
use super::super::test_support::exited;
use super::*;

#[test]
fn two_jobs_share_the_engine_and_one_has_it_back_when_alone() {
    let folders = Folders::new();
    let cli = FakeCli::new(|call| {
        // A gigabyte in use.
        let asks_memory = call.join(" ").contains("memory.current");
        exited(0, if asks_memory { "1073741824 0 0" } else { "" })
    });
    let runtime = runtime(&folders, cli.clone());
    let mut asked = request(&folders, environment());
    asked.environment.memory_mb = 6_000;
    let first = runtime.start(&asked).unwrap().container;
    runtime.balance_once();
    assert!(cli.calls_of("update").is_empty());

    asked.run_id = "check-2".into();
    let second = runtime.start(&asked).unwrap().container;
    runtime.gate.note_machine(Some(EngineMachine {
        kind: EngineKind::NativeLinux,
        cpus: 4,
        memory_mb: 8_192,
        free_disk_mb: None,
    }));
    runtime.balance_once();
    assert_eq!(first.allowed_mb(), (8_192 - 512) / 2);
    assert_eq!(second.allowed_mb(), first.allowed_mb());

    second.remove();
    runtime
        .gate
        .note_use([(first.name.clone(), 1_024), ("other".into(), 3_000)].into());
    runtime.balance_once();
    assert_eq!(first.allowed_mb(), 8_192 - 512 - 3_000);
    runtime.gate.note_use(Default::default());
    runtime.balance_once();
    assert_eq!(first.allowed_mb(), 6_000);
    let last = cli.calls_of("update").pop().unwrap();
    assert_eq!(last[1..3], ["--memory", "6000m"]);
}

#[test]
fn the_servers_own_build_gives_back_what_a_run_wants() {
    let folders = Folders::new();
    let cli = FakeCli::new(|call| {
        if let Some(at) = call.iter().position(|part| part == crate::disk::MEASURE) {
            return exited(0, &"1 /x\n".repeat(call.len() - at - 2));
        }
        let asks_memory = call.join(" ").contains("memory.current");
        exited(0, if asks_memory { "1073741824 0 0" } else { "" })
    });
    let runtime = runtime(&folders, cli);
    let mut asked = request(&folders, environment());
    asked.environment.memory_mb = 3_000;
    let run = runtime.start(&asked).unwrap().container;
    asked.run_id = "kept-build".into();
    asked.tree = KeptTree::Fill("termloop-run-7-tree".into());
    let build = runtime.create(&asked).unwrap();
    for (memory_mb, left_mb) in [(4_096, 4_096 - 512 - 1_024 - 256), (2_048, 256)] {
        runtime.gate.note_machine(Some(EngineMachine {
            kind: EngineKind::NativeLinux,
            cpus: 4,
            memory_mb,
            free_disk_mb: None,
        }));
        runtime.balance_once();
        // The run has all there is, as if it were alone.
        assert_eq!(run.allowed_mb(), 3_000.min(memory_mb - 512));
        assert_eq!(build.allowed_mb(), left_mb);
    }
}

/// Runs with `cargo test -p termloop-teams-containers --lib real_engine -- --ignored`.
#[test]
#[ignore = "needs a Docker engine with debian:13"]
fn a_real_engine_loses_no_job_when_two_want_more_than_there_is() {
    struct Removed(Arc<RunContainer>);
    impl Drop for Removed {
        fn drop(&mut self) {
            assert!(self.0.remove());
        }
    }
    let folders = Folders::new();
    let runtime = real_runtime(&folders);
    let mut asked = request(&folders, environment());
    asked.environment.image = "debian:13".into();
    asked.environment.memory_mb = 1_400;
    asked.environment.workspace_storage = Some(termloop_domain::RunWorkspaceStorage::Disk);
    let jobs = ["check-1", "check-2"].map(|run_id| {
        asked.run_id = run_id.into();
        Removed(runtime.start(&asked).unwrap().container)
    });
    // Taken for smaller than it is, as a test must not fill the real one.
    let memory_mb = 2_048;
    runtime.gate.note_machine(Some(EngineMachine {
        kind: EngineKind::Unknown,
        cpus: 4,
        memory_mb,
        free_disk_mb: None,
    }));
    let grows =
        "perl -e 'for (1..20) { $x .= q(a) x 50_000_000; select undef, undef, undef, 0.5 }'";
    let ran = std::thread::scope(|scope| {
        let running = jobs
            .each_ref()
            .map(|job| scope.spawn(|| job.0.run_command(grows, Some(120), CommandUser::Own)));
        while running.iter().any(|job| !job.is_finished()) {
            std::thread::sleep(Duration::from_secs(1));
            let used = jobs.each_ref().map(|job| job.0.memory_of(&job.0.name));
            let allowed = jobs.each_ref().map(|job| job.0.allowed_mb());
            println!("{used:?} of {allowed:?}");
        }
        running.map(|job| job.join().unwrap().unwrap())
    });
    println!("{ran:?}");
    assert!(ran.iter().all(|ran| ran.exit_code == Some(0)));
    assert!(ran.iter().any(|ran| ran.output.contains("once more")));
    assert!(jobs.iter().all(|job| job.0.is_running()));
}
