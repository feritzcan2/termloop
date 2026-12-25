//! Runs whose files are in volumes of the engine.

use termloop_domain::RunWorkspaceStorage;

use super::super::arguments::{prepare_arguments, run_volumes, volume_arguments};
use super::super::disk::{MEASURE, MEASURE_ATTEMPTS};
use super::*;

fn on_disk() -> ProjectRunEnvironment {
    ProjectRunEnvironment {
        workspace_storage: Some(RunWorkspaceStorage::Disk),
        disk_mb: Some(1_024),
        ..environment()
    }
}

fn is_measure(call: &[String]) -> bool {
    call.iter().any(|argument| argument == MEASURE)
}

/// An engine whose volumes hold `kilobytes` each.
fn holding(kilobytes: u64) -> Arc<FakeCli> {
    FakeCli::new(move |call| {
        if is_measure(call) {
            exited(0, &format!("{kilobytes}\t/a\n{kilobytes}\t/b\n"))
        } else {
            exited(0, "")
        }
    })
}

#[test]
fn one_the_engine_holds_still_for_its_image_is_not_over_the_budget() {
    let folders = Folders::new();
    let held = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let is_held = held.clone();
    let cli = FakeCli::new(move |call| match is_measure(call) {
        true if is_held.load(std::sync::atomic::Ordering::SeqCst) => exited(1, ""),
        true => exited(0, "1\t/a\n1\t/b\n"),
        false => exited(0, ""),
    });
    let container = started(&folders, on_disk(), cli);
    held.store(true, std::sync::atomic::Ordering::SeqCst);
    lock(&container.state).becomes_an_image = true;
    assert_eq!(container.keep_disk_budget(), Ok(()));
    assert!(!container.is_closed());
}

/// Every whole argument vector: a new argument must be decided here.
#[test]
fn volumes_are_made_readied_and_mounted_with_exactly_these_arguments() {
    let request = RunContainerRequest {
        run_id: "check-1".into(),
        environment: on_disk(),
        source: "/state/slot".into(),
        git: None,
        cache: RunCacheMount::None,
        makes_image: false,
        tree: KeptTree::None,
        docker: OwnDocker::Off,
    };
    let volumes = run_volumes("name-1", &request);
    assert_eq!(
        volumes,
        [
            ("name-1-workspace".to_owned(), "/workspace"),
            ("name-1-home".to_owned(), "/home/termloop"),
        ]
    );
    let labels = [
        "--label",
        "dev.termloop.server=server-1",
        "--label",
        "dev.termloop.run=check-1",
        "--label",
        "dev.termloop.project=project-1",
    ];
    assert_eq!(
        volume_arguments("server-1", "name-1-home", &request),
        [&["volume", "create"][..], &labels, &["--", "name-1-home"]].concat()
    );
    let limits = [
        "--cap-drop=ALL",
        "--security-opt=no-new-privileges",
        "--pids-limit",
        "1024",
        "--memory",
        "4096m",
        "--memory-swap",
        "4096m",
        "--cpus",
        "2",
        "--oom-score-adj=500",
        "--read-only",
        "--volume",
        "name-1-workspace:/workspace:rw,nocopy",
        "--volume",
        "name-1-home:/home/termloop:rw,nocopy",
    ];
    assert_eq!(
        prepare_arguments("server-1", "name-1", &request, &volumes, false),
        [
            &["run", "--rm", "--pull=never", "--name", "name-1-prepare"][..],
            &labels,
            &["--network", "none", "--user", "0:0"],
            &limits,
            &["--no-healthcheck", "--entrypoint", "sh", "--", "node:22"],
            &["-c", r#"chmod 1777 "$@""#, "termloop"],
            &["/workspace", "/home/termloop"],
        ]
        .concat()
    );
    let created = create_arguments(
        ContainerProgram::Docker,
        "server-1",
        "name-1",
        &request,
        WayOut::Engine,
        false,
    )
    .unwrap();
    let expected = [
        &[
            "run",
            "--detach",
            "--rm",
            "--pull=never",
            "--name",
            "name-1",
        ][..],
        &labels,
        &["--network", "none", "--user", "10001:10001"],
        &limits,
        // The temporary folder stays in memory.
        &["--tmpfs", "/tmp:rw,exec,nosuid,nodev,size=1024m,mode=1777"],
        &[
            "--mount",
            "type=bind,source=/state/slot,target=/source,readonly",
        ],
    ]
    .concat();
    assert_eq!(created[..expected.len()], expected);
    // The host is reached by the one read-only mount alone.
    assert!(
        created
            .windows(2)
            .filter(|pair| pair[0] == "--volume")
            .all(|pair| pair[1].starts_with("name-1-"))
    );
}

#[test]
fn a_run_on_disk_is_built_in_order_and_removed_whole() {
    let folders = Folders::new();
    let cli = holding(1);
    let container = started(&folders, on_disk(), cli.clone());
    let name = container.name.clone();
    let made = cli
        .calls
        .lock()
        .unwrap()
        .iter()
        .skip(4)
        .map(|call| call[..2].join(" "))
        .collect::<Vec<_>>();
    assert_eq!(
        made,
        [
            "info --format",
            "volume create",
            "volume create",
            "run --rm",
            "run --detach",
            "exec --",
            "exec --",
            // What the processor is.
            "exec --"
        ]
    );
    assert_eq!(
        *cli.calls.lock().unwrap().iter().nth_back(1).unwrap(),
        [
            "exec",
            "--",
            &name,
            "sh",
            "-c",
            MEASURE,
            "termloop",
            "/workspace",
            "/home/termloop"
        ]
    );
    cli.calls.lock().unwrap().clear();
    assert!(container.remove());
    assert_eq!(
        *cli.calls.lock().unwrap(),
        [
            vec![
                "inspect",
                "--type",
                "container",
                "--format",
                "{{.State.OOMKilled}}",
                "--",
                &name
            ],
            vec!["rm", "--force", "--volumes", "--", &name],
            vec![
                "rm",
                "--force",
                "--volumes",
                "--",
                &format!("{name}-prepare")
            ],
            vec!["volume", "rm", "--", &format!("{name}-workspace")],
            vec!["volume", "rm", "--", &format!("{name}-home")],
        ]
    );
}

#[test]
fn a_volume_that_stays_keeps_the_run_unremoved() {
    let folders = Folders::new();
    let cli = FakeCli::new(|call| {
        if is_measure(call) {
            exited(0, "1 /a\n1 /b\n")
        } else if call[..2] == ["volume", "rm"] && call[3].ends_with("-home") {
            failed("volume is in use")
        } else if call[..2] == ["volume", "rm"] {
            failed("Error response from daemon: get x: no such volume")
        } else {
            exited(0, "")
        }
    });
    let container = started(&folders, on_disk(), cli.clone());
    assert!(!container.remove());
    let removals = cli.calls_of("volume");
    assert_eq!(removals.iter().filter(|call| call[1] == "rm").count(), 4);
}

#[test]
fn every_failed_step_of_a_start_on_disk_leaves_nothing() {
    for (failing, expected) in [
        ("volume create", RunContainerFailure::CreateFailed),
        ("run --rm", RunContainerFailure::CreateFailed),
        ("run --detach", RunContainerFailure::CreateFailed),
        ("exec --", RunContainerFailure::CopyFailed),
    ] {
        let folders = Folders::new();
        let cli = FakeCli::new(move |call| {
            if call[..2].join(" ") == failing {
                timed_out("")
            } else {
                exited(0, "")
            }
        });
        assert_eq!(
            runtime(&folders, cli.clone()).start(&request(&folders, on_disk())),
            Err(expected),
            "{failing}"
        );
        assert_eq!(cli.calls_of("rm").len(), 2);
        let removed = cli.calls_of("volume");
        assert_eq!(removed.iter().filter(|call| call[1] == "rm").count(), 2);
    }
}

#[test]
fn a_command_that_leaves_too_much_fails_and_ends_the_run() {
    let folders = Folders::new();
    let used = Arc::new(Mutex::new(0_u64));
    let cli = FakeCli::new({
        let used = used.clone();
        move |call| {
            if is_measure(call) {
                exited(
                    0,
                    &format!("{} /workspace\n0 /home\n", used.lock().unwrap()),
                )
            } else {
                if is_command(call) && call.last().unwrap() == "fill" {
                    *used.lock().unwrap() = 1_024 * 1_024 + 1;
                }
                exited(0, "")
            }
        }
    });
    let container = started(&folders, on_disk(), cli.clone());
    // Exactly the budget is allowed.
    *used.lock().unwrap() = 1_024 * 1_024;
    container
        .run_command("true", None, CommandUser::Own)
        .unwrap();
    assert!(!container.is_over_disk_budget());
    assert_eq!(
        container.run_command("fill", None, CommandUser::Own),
        Err(RunCommandRefusal::DiskLimit)
    );
    assert!(container.is_over_disk_budget());
    // The container and its volumes are gone, and the reason stays.
    assert_eq!(cli.calls_of("rm").len(), 2);
    let commands = cli.calls_of("exec").len();
    assert_eq!(
        container.run_command("true", None, CommandUser::Own),
        Err(RunCommandRefusal::DiskLimit)
    );
    assert!(container.changed_files().is_err());
    assert_eq!(cli.calls_of("exec").len(), commands);
}

#[test]
fn the_watchdog_ends_a_command_that_is_still_running() {
    let folders = Folders::new();
    let (entered, wait_entered) = std::sync::mpsc::channel();
    let (removed, wait_removed) = std::sync::mpsc::channel::<()>();
    let wait_removed = Mutex::new(wait_removed);
    let filling = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let cli = FakeCli::new({
        let filling = filling.clone();
        move |call| {
            if is_command(call) {
                filling.store(true, std::sync::atomic::Ordering::SeqCst);
                entered.send(()).unwrap();
                // The engine ends it once its container is removed.
                wait_removed
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(10))
                    .unwrap();
                Some(ContainerAnswer {
                    code: Some(137),
                    ..Default::default()
                })
            } else if is_measure(call) {
                let full = filling.load(std::sync::atomic::Ordering::SeqCst);
                exited(
                    0,
                    if full {
                        "9999999 /a\n1 /b\n"
                    } else {
                        "1 /a\n1 /b\n"
                    },
                )
            } else {
                if call[0] == "rm" && !call[4].ends_with("-prepare") {
                    removed.send(()).unwrap();
                }
                exited(0, "")
            }
        }
    });
    let container = started(&folders, on_disk(), cli);
    let running = std::thread::spawn({
        let container = container.clone();
        move || container.run_command("fill forever", None, CommandUser::Own)
    });
    wait_entered.recv_timeout(Duration::from_secs(10)).unwrap();
    // One round of the watchdog.
    assert_eq!(
        container.keep_disk_budget(),
        Err(RunCommandRefusal::DiskLimit)
    );
    assert_eq!(running.join().unwrap(), Err(RunCommandRefusal::DiskLimit));
}

#[test]
fn a_run_that_cannot_be_measured_is_not_trusted() {
    let folders = Folders::new();
    let broken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let cli = FakeCli::new({
        let broken = broken.clone();
        move |call| {
            if is_measure(call) {
                let left = broken.load(std::sync::atomic::Ordering::SeqCst);
                if left > 0 {
                    broken.store(left - 1, std::sync::atomic::Ordering::SeqCst);
                    return exited(0, "1 /workspace\n");
                }
                return exited(0, "1 /a\n1 /b\n");
            }
            exited(0, if call[0] == "inspect" { "true\n" } else { "" })
        }
    });
    let container = started(&folders, on_disk(), cli);
    broken.store(MEASURE_ATTEMPTS - 1, std::sync::atomic::Ordering::SeqCst);
    container
        .run_command("true", None, CommandUser::Own)
        .unwrap();
    broken.store(MEASURE_ATTEMPTS, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(
        container.run_command("true", None, CommandUser::Own),
        Err(RunCommandRefusal::DiskLimit)
    );
}

#[test]
fn an_engine_that_stands_still_for_a_while_ends_no_run() {
    let folders = Folders::new();
    let late = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let cli = FakeCli::new({
        let late = late.clone();
        move |call| match call[0].as_str() {
            _ if is_measure(call) && late.load(std::sync::atomic::Ordering::SeqCst) => {
                timed_out("")
            }
            _ if is_measure(call) => exited(0, "1 /a\n1 /b\n"),
            "inspect" => exited(0, "true\n"),
            _ => exited(0, ""),
        }
    });
    let container = started(&folders, on_disk(), cli);
    let run = || container.run_command("true", None, CommandUser::Own);
    late.store(true, std::sync::atomic::Ordering::SeqCst);
    run().unwrap();
    late.store(false, std::sync::atomic::Ordering::SeqCst);
    run().unwrap();
    assert_eq!(lock(&container.state).unmeasured_since, None);
    // No run may use the disk unseen for as long as it likes.
    late.store(true, std::sync::atomic::Ordering::SeqCst);
    let long_ago = std::time::Instant::now().checked_sub(Duration::from_secs(600));
    lock(&container.state).unmeasured_since = long_ago;
    assert_eq!(run(), Err(RunCommandRefusal::DiskLimit));
}

#[test]
fn a_commit_or_a_setup_over_the_budget_starts_no_run() {
    let folders = Folders::new();
    let cli = holding(1_024 * 1_024);
    assert_eq!(
        runtime(&folders, cli.clone()).start(&request(&folders, on_disk())),
        Err(RunContainerFailure::DiskLimit)
    );
    assert!(cli.calls_of("exec").iter().all(|call| !is_command(call)));

    let filled = std::sync::atomic::AtomicBool::new(false);
    let cli = FakeCli::new(move |call| {
        if is_command(call) {
            filled.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        let full = filled.load(std::sync::atomic::Ordering::SeqCst);
        exited(
            0,
            match (is_measure(call), full) {
                (false, _) => "",
                (true, true) => "9999999 /a\n1 /b\n",
                (true, false) => "1 /a\n1 /b\n",
            },
        )
    });
    let mut environment = on_disk();
    environment.setup_commands = vec!["npm ci".into(), "npm run build".into()];
    assert_eq!(
        runtime(&folders, cli.clone()).start(&request(&folders, environment)),
        Err(RunContainerFailure::DiskLimit)
    );
    // Nothing more is tried in a container that is gone.
    let commands = cli.calls_of("exec");
    assert_eq!(commands.iter().filter(|call| is_command(call)).count(), 1);
}

#[test]
fn a_run_in_memory_is_never_measured() {
    let folders = Folders::new();
    let cli = FakeCli::new(|_| exited(0, ""));
    let container = started(&folders, environment(), cli.clone());
    container
        .run_command("true", None, CommandUser::Own)
        .unwrap();
    assert!(!cli.calls_of("exec").iter().any(|call| is_measure(call)));
    assert!(cli.calls_of("volume").iter().all(|call| call[1] == "ls"));
}

#[test]
fn the_sweep_removes_only_this_servers_volumes() {
    let folders = Folders::new();
    started(&folders, environment(), FakeCli::new(|_| exited(0, "")));
    let server = server_id(&folders);
    let cli = FakeCli::new(|call| {
        exited(
            0,
            if call[..2] == ["volume", "ls"] {
                "termloop-run-1-home\n"
            } else {
                ""
            },
        )
    });
    assert!(runtime(&folders, cli.clone()).sweep_orphans());
    assert_eq!(
        cli.calls_of("volume"),
        [
            vec![
                "volume",
                "ls",
                "--quiet",
                "--filter",
                &format!("label=dev.termloop.server={server}"),
                "--filter",
                "label=dev.termloop.run"
            ],
            vec!["volume", "rm", "--", "termloop-run-1-home"],
        ]
    );
    // A name the daemon never gives is not removed, whatever was listed.
    let cli = FakeCli::new(|call| {
        exited(
            0,
            if call[0] == "volume" {
                "postgres-data"
            } else {
                ""
            },
        )
    });
    assert!(!runtime(&folders, cli.clone()).sweep_orphans());
    assert_eq!(cli.calls_of("volume").len(), 1);
}

/// `cargo test -p termloop-teams-containers --lib a_real_engine -- --ignored`
#[test]
#[ignore = "needs a Docker engine with the alpine image"]
fn a_real_engine_keeps_a_run_on_disk_and_within_its_budget() {
    let folders = Folders::new();
    std::fs::write(folders.source().join("file.txt"), "from the commit").unwrap();
    let runtime = real_runtime(&folders);
    let start = || {
        runtime
            .start(&RunContainerRequest {
                makes_image: false,
                tree: KeptTree::None,
                docker: OwnDocker::Off,
                run_id: "termloop-test-disk".into(),
                environment: ProjectRunEnvironment {
                    image: real_image(),
                    // Pages not yet written to the disk count as memory.
                    memory_mb: 1_024,
                    disk_mb: Some(2_048),
                    cpus: 1,
                    command_timeout_seconds: 60,
                    total_seconds: 300,
                    ..on_disk()
                },
                source: folders.source(),
                git: None,
                cache: RunCacheMount::None,
            })
            .expect("the container starts")
            .container
    };
    let volumes = || {
        let server = server_id(&folders);
        runtime
            .listed(&["volume", "ls", "--quiet"], &server, LABEL_RUN)
            .unwrap()
    };
    struct Removed(Arc<RunContainer>);
    impl Drop for Removed {
        fn drop(&mut self) {
            self.0.remove();
        }
    }
    let removed = Removed(start());
    let container = &removed.0;
    assert_eq!(volumes().len(), 2);
    // More than the memory limit fits, in both folders.
    let output = container
        .run_command(
            "cat file.txt; id -u; dd if=/dev/zero of=big bs=1M count=1200 2>/dev/null && ls -l big && touch ~/x && test $(id -u) != 0",
            None,
            CommandUser::Own,
        )
        .unwrap();
    assert_eq!(output.exit_code, Some(0), "{}", output.output);
    assert!(output.output.contains("from the commit"));
    // A closed folder hides nothing: 1,200 + 1,000 MB are over the 2,048.
    assert_eq!(
        container.run_command(
            "mkdir -p shut/in; dd if=/dev/zero of=shut/in/big bs=1M count=1000 2>/dev/null; chmod 0 shut",
            None,
            CommandUser::Own,
        ),
        Err(RunCommandRefusal::DiskLimit)
    );
    assert!(!container.is_running());
    assert_eq!(volumes(), Vec::<String>::new());

    // The watchdog ends a command that would go on.
    let filling = Removed(start());
    let began = Instant::now();
    assert_eq!(
        filling.0.run_command(
            "dd if=/dev/zero of=big bs=1M count=2200 2>/dev/null; sleep 50",
            None,
            CommandUser::Own,
        ),
        Err(RunCommandRefusal::DiskLimit)
    );
    assert!(began.elapsed() < Duration::from_secs(40));
    // The watchdog may still be removing it when the command fails.
    assert!(filling.0.remove());
    assert_eq!(volumes(), Vec::<String>::new());

    // A daemon that stopped leaves them to the next one's sweep.
    let orphan = Removed(start());
    assert_eq!(volumes().len(), 2);
    assert!(real_runtime(&folders).sweep_orphans());
    assert!(!orphan.0.is_running());
    assert_eq!(volumes(), Vec::<String>::new());
}
