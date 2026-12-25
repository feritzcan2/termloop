//! The dependency cache: what fills it, and that no run can write it.

use termloop_domain::RunWorkspaceStorage;
use termloop_invocation::{PlaybookEvaluatorRunCache, PlaybookEvaluatorSetupOutcome as Outcome};

use super::super::arguments::{prepare_arguments, writable_volumes};
use super::super::disk::MEASURE;
use super::*;

const VOLUME: &str = "termloop-run-7-cache";

fn reading(folders: &Folders, cache: RunCacheMount, copies: bool) -> RunContainerRequest {
    let mut environment = environment();
    if copies {
        environment.workspace_storage = Some(RunWorkspaceStorage::Disk);
        environment.cache_copy = Some(true);
    }
    RunContainerRequest {
        cache,
        ..request(folders, environment)
    }
}

fn filling(folders: &Folders) -> RunContainerRequest {
    let mut environment = environment();
    environment.setup_commands = vec!["first".into(), "second".into(), "third".into()];
    RunContainerRequest {
        run_id: "warm-up-1".into(),
        cache: RunCacheMount::Fill(VOLUME.into()),
        ..request(folders, environment)
    }
}

/// Measures as nearly empty, and answers everything else with `other`.
fn engine(
    other: impl Fn(&[String]) -> Option<ContainerAnswer> + Send + Sync + 'static,
) -> Arc<FakeCli> {
    FakeCli::new(
        move |call| match call.iter().position(|part| part == MEASURE) {
            Some(at) => exited(0, &"1 /x\n".repeat(call.len() - at - 2)),
            None => other(call),
        },
    )
}

fn user(folders: &Folders) -> String {
    container_user(termloop_platform::path_owner(&folders.source()), false)
}

fn mounts(call: &[String]) -> Vec<&str> {
    call.windows(2)
        .filter(|pair| matches!(pair[0].as_str(), "--volume" | "--tmpfs"))
        .map(|pair| pair[1].as_str())
        .filter(|mount| mount.contains(":/cache:") || mount.starts_with("/cache"))
        .collect()
}

#[test]
fn a_run_finds_the_cache_read_only_or_not_at_all() {
    let folders = Folders::new();
    let created = |cache: RunCacheMount| {
        create_arguments(
            ContainerProgram::Docker,
            "server-1",
            "name-1",
            &reading(&folders, cache, false),
            WayOut::Engine,
            false,
        )
        .unwrap()
    };
    let without = created(RunCacheMount::None);
    assert!(mounts(&without).is_empty());
    let empty = created(RunCacheMount::Empty);
    assert_eq!(
        mounts(&empty),
        ["/cache:ro,noexec,nosuid,nodev,size=4k,mode=755"]
    );
    let cached = created(RunCacheMount::ReadOnly(VOLUME.into()));
    assert_eq!(mounts(&cached), ["termloop-run-7-cache:/cache:ro,nocopy"]);
    // The mount is all that differs.
    let mut stripped = cached.clone();
    let at = stripped
        .iter()
        .position(|part| part.contains("/cache"))
        .unwrap();
    stripped.drain(at - 1..=at);
    assert_eq!(stripped, without);
    // Its volume is neither readied, nor measured, nor removed with a run.
    let request = reading(&folders, RunCacheMount::ReadOnly(VOLUME.into()), true);
    assert!(
        writable_volumes("name-1", &request)
            .iter()
            .all(|(volume, _)| volume != VOLUME)
    );
}

#[test]
fn a_run_gets_its_own_copy_before_its_setup() {
    let folders = Folders::new();
    for (cache, copies, expected) in [
        (RunCacheMount::None, true, 0),
        (RunCacheMount::Empty, true, 1),
        (RunCacheMount::ReadOnly(VOLUME.into()), true, 1),
        (RunCacheMount::ReadOnly(VOLUME.into()), false, 0),
    ] {
        let mut request = reading(&folders, cache, copies);
        request.environment.setup_commands = vec!["npm ci".into()];
        let cli = engine(|_| exited(0, ""));
        let run = runtime(&folders, cli.clone()).start(&request).unwrap();
        let calls = cli.calls.lock().unwrap();
        let at = |script: &str| {
            calls
                .iter()
                .position(|call| call.iter().any(|part| part == script))
        };
        assert_eq!(usize::from(at(COPY_CACHE).is_some()), expected);
        if let Some(copied) = at(COPY_CACHE) {
            assert!(at(COPY).unwrap() < copied && copied < at(EXECUTE).unwrap());
        }
        let told = run.container.evaluator_context(&run.setup).cache;
        assert_eq!(
            told,
            match (&request.cache, copies) {
                (RunCacheMount::None, _) => PlaybookEvaluatorRunCache::None,
                (_, true) => PlaybookEvaluatorRunCache::Copied,
                (_, false) => PlaybookEvaluatorRunCache::ReadOnly,
            }
        );
    }
    // A copy that fails starts no run.
    let cli = engine(|call| exited(i32::from(call.iter().any(|part| part == COPY_CACHE)), ""));
    assert_eq!(
        runtime(&folders, cli).start(&reading(&folders, RunCacheMount::Empty, true)),
        Err(RunContainerFailure::CopyFailed)
    );
}

#[test]
fn a_cache_the_engine_lost_is_never_replaced_by_an_empty_one() {
    let folders = Folders::new();
    let request = reading(&folders, RunCacheMount::ReadOnly(VOLUME.into()), false);
    let cli = engine(|call| {
        if call[..2] == ["volume", "inspect"] {
            failed("no such volume")
        } else {
            exited(0, "")
        }
    });
    assert_eq!(
        runtime(&folders, cli.clone()).start(&request),
        Err(RunContainerFailure::CacheMissing)
    );
    assert!(cli.calls_of("run").is_empty());
    assert_eq!(
        cli.calls_of("volume").last().unwrap(),
        &["volume", "inspect", "--format", "{{.Name}}", "--", VOLUME]
    );
    let cli = engine(|call| {
        if call[..2] == ["volume", "inspect"] {
            timed_out("")
        } else {
            exited(0, "")
        }
    });
    assert_eq!(
        runtime(&folders, cli).start(&request),
        Err(RunContainerFailure::RuntimeUnavailable)
    );
}

#[test]
fn a_warm_up_fills_a_new_volume_and_leaves_only_that() {
    let folders = Folders::new();
    let cli = engine(|call| exited(0, if is_command(call) { "done" } else { "" }));
    let request = filling(&folders);
    let warmed = runtime(&folders, cli.clone()).warm_up(&request, &[]);
    assert!(warmed.failure.is_none() && warmed.leftover.is_none());
    assert_eq!(
        warmed
            .commands
            .iter()
            .map(|command| (command.command.as_str(), command.outcome, &*command.output))
            .collect::<Vec<_>>(),
        [
            ("first", Outcome::Exited(0), "done"),
            ("second", Outcome::Exited(0), "done"),
            ("third", Outcome::Exited(0), "done"),
        ]
    );
    let server = server_id(&folders);
    assert_eq!(
        cli.calls_of("volume")[1..],
        [[
            "volume",
            "create",
            "--label",
            &format!("dev.termloop.server={server}"),
            "--label",
            "dev.termloop.cache=project-1",
            "--label",
            &format!("dev.termloop.cache-user={}", user(&folders)),
            "--",
            VOLUME
        ]]
    );
    let runs = cli.calls_of("run");
    let name = &runs[1][5];
    assert_eq!(
        runs[0],
        prepare_arguments(
            &server,
            name,
            &request,
            &[(VOLUME.to_owned(), "/cache")],
            false
        )
    );
    assert_eq!(runs[0].last().unwrap(), "/cache");
    assert_eq!(mounts(&runs[1]), ["termloop-run-7-cache:/cache:rw,nocopy"]);
    // Apart from the cache it is a run like any other.
    let mut plain = request.clone();
    plain.cache = RunCacheMount::None;
    let mut stripped = runs[1].clone();
    let at = stripped
        .iter()
        .position(|part| part.contains(":/cache:"))
        .unwrap();
    stripped.drain(at - 1..=at);
    assert_eq!(
        stripped,
        create_arguments(
            ContainerProgram::Docker,
            &server,
            name,
            &plain,
            WayOut::Engine,
            false
        )
        .unwrap()
    );
    // Its containers are removed; the volume is what it was for.
    assert_eq!(cli.calls_of("rm").len(), 2);
}

#[test]
fn a_warm_up_stops_at_its_first_failure_and_says_how_it_ended() {
    let folders = Folders::new();
    let cli = engine(|call| {
        let second = is_command(call) && call.last().unwrap() == "second";
        exited(if second { 3 } else { 0 }, "")
    });
    let warmed = runtime(&folders, cli).warm_up(&filling(&folders), &[]);
    assert!(warmed.failure.is_none());
    assert_eq!(
        warmed
            .commands
            .iter()
            .map(|command| command.outcome)
            .collect::<Vec<_>>(),
        [Outcome::Exited(0), Outcome::Exited(3), Outcome::NotRun]
    );

    // Too large a cache.
    let cli = FakeCli::new(|call| {
        exited(
            0,
            if call.iter().any(|part| part == MEASURE) {
                "999999999 /cache\n"
            } else {
                ""
            },
        )
    });
    let warmed = runtime(&folders, cli).warm_up(&filling(&folders), &[]);
    assert_eq!(warmed.failure, Some(RunContainerFailure::DiskLimit));

    // A container that stays could still write the volume.
    let cli = engine(|call| {
        if call[0] == "rm" {
            failed("the engine is stuck")
        } else {
            exited(0, "")
        }
    });
    let warmed = runtime(&folders, cli).warm_up(&filling(&folders), &[]);
    assert_eq!(warmed.failure, Some(RunContainerFailure::CreateFailed));
    assert!(warmed.leftover.is_some());
}

#[test]
fn only_this_servers_cache_volumes_are_listed_and_removed() {
    let folders = Folders::new();
    let cli = engine(|_| exited(0, ""));
    // Without a first run there can be none, and the engine is not asked.
    assert_eq!(runtime(&folders, cli.clone()).cache_volumes(), Some(vec![]));
    assert!(cli.calls.lock().unwrap().is_empty());

    started(&folders, environment(), cli);
    let server = server_id(&folders);
    let cli = engine(|call| {
        let caches = call.last().unwrap() == "label=dev.termloop.cache";
        exited(0, if caches { "termloop-run-7-cache\n" } else { "" })
    });
    let runtime = runtime(&folders, cli.clone());
    assert_eq!(runtime.cache_volumes(), Some(vec![VOLUME.to_owned()]));
    assert_eq!(
        cli.calls.lock().unwrap().last().unwrap(),
        &[
            "volume",
            "ls",
            "--quiet",
            "--filter",
            &format!("label=dev.termloop.server={server}"),
            "--filter",
            "label=dev.termloop.cache"
        ]
    );
    cli.calls.lock().unwrap().clear();
    assert!(runtime.remove_cache_volume(VOLUME));
    assert!(!runtime.remove_cache_volume("postgres-data"));
    assert_eq!(*cli.calls.lock().unwrap(), [["volume", "rm", "--", VOLUME]]);
}

/// `cargo test -p termloop-teams-containers --lib a_real_engine -- --ignored`
#[test]
#[ignore = "needs a Docker engine with the alpine image"]
fn a_real_engine_shares_a_warmed_cache_that_no_run_can_write() {
    let folders = Folders::new();
    std::fs::write(folders.source().join("lockfile"), "one package\n").unwrap();
    let runtime = real_runtime(&folders);
    struct Volume(Arc<ContainerRuntime>, String);
    impl Drop for Volume {
        fn drop(&mut self) {
            assert!(self.0.remove_cache_volume(&self.1));
        }
    }
    let small = |storage, commands: &[&str], cache| RunContainerRequest {
        makes_image: false,
        tree: KeptTree::None,
        docker: OwnDocker::Off,
        run_id: "termloop-test-cache".into(),
        environment: ProjectRunEnvironment {
            image: real_image(),
            memory_mb: 1_024,
            cpus: 1,
            command_timeout_seconds: 60,
            total_seconds: 300,
            workspace_storage: Some(storage),
            cache_copy: Some(storage == RunWorkspaceStorage::Disk),
            setup_commands: commands.iter().map(ToString::to_string).collect(),
            ..environment()
        },
        source: folders.source(),
        git: None,
        cache,
    };
    let volume = Volume(runtime.clone(), runtime.cache_volume_name());
    let warmed = runtime.warm_up(&small(
        RunWorkspaceStorage::Memory,
        &[
            "mkdir -p /cache/store && cp lockfile /cache/store/package && chmod -R a-w /cache/store",
            "test $(id -u) != 0 && cat /cache/store/package",
        ],
        RunCacheMount::Fill(volume.1.clone()),
    ), &[]);
    assert!(warmed.failure.is_none() && warmed.leftover.is_none());
    assert!(
        warmed
            .commands
            .iter()
            .all(|command| command.outcome == Outcome::Exited(0)),
        "{:?}",
        warmed.commands
    );
    assert_eq!(runtime.cache_volumes(), Some(vec![volume.1.clone()]));

    struct Removed(Arc<RunContainer>);
    impl Drop for Removed {
        fn drop(&mut self) {
            assert!(self.0.remove());
        }
    }
    let output = |run: &Removed, command: &str| {
        let output = run.0.run_command(command, None, CommandUser::Own).unwrap();
        (output.exit_code, output.output.trim().to_owned())
    };
    for storage in [RunWorkspaceStorage::Memory, RunWorkspaceStorage::Disk] {
        let run = Removed(
            runtime
                .start(&small(
                    storage,
                    &[],
                    RunCacheMount::ReadOnly(volume.1.clone()),
                ))
                .unwrap()
                .container,
        );
        assert_eq!(
            output(&run, "cat /cache/store/package"),
            (Some(0), "one package".into())
        );
        for poison in [
            "echo bad > /cache/store/package",
            "echo bad > /cache/new",
            "chmod -R u+w /cache/store",
            "rm -rf /cache/store",
            "mount -o remount,rw /cache",
        ] {
            assert_ne!(output(&run, poison).0, Some(0), "{poison}");
        }
        let copy = output(
            &run,
            "echo mine >> ~/cache/store/package && cat ~/cache/store/package",
        );
        match storage {
            RunWorkspaceStorage::Memory => assert_ne!(copy.0, Some(0)),
            RunWorkspaceStorage::Disk => {
                assert_eq!(copy, (Some(0), "one package\nmine".into()));
            }
        }
        assert_eq!(
            output(&run, "cat /cache/store/package"),
            (Some(0), "one package".into())
        );
    }
    // Before the first warm-up there is an empty folder nobody can write.
    let run = Removed(
        runtime
            .start(&small(
                RunWorkspaceStorage::Memory,
                &[],
                RunCacheMount::Empty,
            ))
            .unwrap()
            .container,
    );
    assert_eq!(output(&run, "ls -A /cache"), (Some(0), String::new()));
    assert_ne!(output(&run, "touch /cache/x").0, Some(0));
    // The sweep of a next daemon keeps the cache.
    drop(run);
    assert!(real_runtime(&folders).sweep_orphans());
    assert_eq!(runtime.cache_volumes(), Some(vec![volume.1.clone()]));
}
