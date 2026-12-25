use super::arguments::{KEEPALIVE, PROXY_VARIABLES, container_user};
use super::removal::REMOVE_ATTEMPTS;
use super::*;
use termloop_domain::RunNetwork;
use termloop_invocation::PlaybookEvaluatorSetupOutcome;

mod cache;
mod cache_layer;
mod disk;
mod downloads;
pub(crate) mod git_copy;
mod internet;
mod killed;
mod measures;
mod proxy;
mod registry_relay;
mod shown;

type Answer = dyn Fn(&[String]) -> Option<ContainerAnswer> + Send + Sync;

/// Answers like a container program and keeps every argument vector.
pub(crate) struct FakeCli {
    pub(crate) calls: Mutex<Vec<Vec<String>>>,
    /// What each call was given on its standard input.
    pub(crate) inputs: Mutex<Vec<String>>,
    timeouts: Mutex<Vec<Duration>>,
    answer: Box<Answer>,
}

impl FakeCli {
    pub(crate) fn new(
        answer: impl Fn(&[String]) -> Option<ContainerAnswer> + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::default(),
            inputs: Mutex::default(),
            timeouts: Mutex::default(),
            answer: Box::new(answer),
        })
    }

    /// The calls whose first argument is `verb`.
    pub(crate) fn calls_of(&self, verb: &str) -> Vec<Vec<String>> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|call| call[0] == verb)
            .cloned()
            .collect()
    }
}

impl ContainerCli for FakeCli {
    /// A relay's container that is ready and never has a connection.
    fn converse(&self, arguments: &[String]) -> Option<(PipedProcess, ChildStdin, ChildStdout)> {
        self.calls.lock().unwrap().push(arguments.to_vec());
        let ready = r"printf '\1\0\0\0\0\0\0\0\0'; exec cat > /dev/null";
        termloop_platform::spawn_piped(&CommandRequest::new("/bin/sh").args(["-c", ready])).ok()
    }

    fn call(
        &self,
        arguments: &[String],
        timeout: Duration,
        _output_max_bytes: usize,
    ) -> Option<ContainerAnswer> {
        self.calls.lock().unwrap().push(arguments.to_vec());
        self.timeouts.lock().unwrap().push(timeout);
        (self.answer)(arguments)
    }

    fn call_with(
        &self,
        arguments: &[String],
        input: Option<&[u8]>,
        _cancelled: &Cancellation,
        timeout: Duration,
        output_max_bytes: usize,
    ) -> Option<ContainerAnswer> {
        if let Some(input) = input {
            let input = String::from_utf8(input.to_vec()).unwrap();
            self.inputs.lock().unwrap().push(input);
        }
        self.call(arguments, timeout, output_max_bytes)
    }
}

pub(crate) fn exited(code: i32, stdout: &str) -> Option<ContainerAnswer> {
    Some(ContainerAnswer {
        code: Some(code),
        stdout: stdout.into(),
        ..Default::default()
    })
}

fn failed(stderr: &str) -> Option<ContainerAnswer> {
    Some(ContainerAnswer {
        code: Some(1),
        stderr: stderr.into(),
        ..Default::default()
    })
}

fn timed_out(stdout: &str) -> Option<ContainerAnswer> {
    Some(ContainerAnswer {
        code: None,
        stdout: stdout.into(),
        ..Default::default()
    })
}

fn is_command(call: &[String]) -> bool {
    call.iter().any(|argument| argument == EXECUTE)
}

fn is_kill(call: &[String]) -> bool {
    call.last().is_some_and(|argument| argument == KILL_ALL)
}

impl RunContainer {
    /// Ends the run as its watchdog would.
    pub(crate) fn go_over_disk_budget(&self) {
        self.end_over_disk_budget();
    }
}

/// A state directory and a checkout, removed with the value.
pub(super) struct Folders(pub(super) PathBuf);

impl Folders {
    pub(super) fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "termloop-run-container-{}",
            termloop_platform::generate_opaque_id()
        ));
        std::fs::create_dir_all(root.join("source")).unwrap();
        Self(root)
    }

    pub(super) fn source(&self) -> PathBuf {
        self.0.join("source")
    }
}

impl Drop for Folders {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(super) fn environment() -> ProjectRunEnvironment {
    ProjectRunEnvironment {
        enabled: true,
        image: "node:22".into(),
        network: RunNetwork::None,
        ..ProjectRunEnvironment::unconfigured("project-1")
    }
}

pub(super) fn request(
    folders: &Folders,
    environment: ProjectRunEnvironment,
) -> RunContainerRequest {
    RunContainerRequest {
        run_id: "check-1".into(),
        environment,
        source: folders.source(),
        git: None,
        cache: RunCacheMount::None,
        makes_image: false,
        docker: OwnDocker::Off,
    }
}

pub(super) fn runtime(folders: &Folders, cli: Arc<FakeCli>) -> Arc<ContainerRuntime> {
    Arc::new(ContainerRuntime::with_cli(
        ContainerProgram::Docker,
        &folders.0,
        cli,
    ))
}

/// This machine's own engine. Whatever it creates is named for a test and
/// carries this state directory's own server label.
pub(super) fn real_runtime(folders: &Folders) -> Arc<ContainerRuntime> {
    let mut runtime = ContainerRuntime::new(ContainerProgram::Docker, &folders.0)
        .with_warnings(|why| println!("warned: {why}"));
    runtime.name_prefix = "termloop-test-";
    Arc::new(runtime)
}

/// An image that is there already, as nothing here pulls one.
pub(super) fn real_image() -> String {
    std::env::var("TERMLOOP_TEST_RUN_IMAGE").unwrap_or_else(|_| "alpine".into())
}

fn started(
    folders: &Folders,
    environment: ProjectRunEnvironment,
    cli: Arc<FakeCli>,
) -> Arc<RunContainer> {
    runtime(folders, cli)
        .start(&request(folders, environment))
        .unwrap()
        .container
}

fn server_id(folders: &Folders) -> String {
    std::fs::read_to_string(folders.0.join(SERVER_IDENTITY_FILE)).unwrap()
}

/// `docker run`'s whole argument vector: a new argument must be decided here.
#[test]
fn the_container_is_created_with_exactly_these_arguments() {
    let source = PathBuf::from("/state/pool/slot 1");
    let request = RunContainerRequest {
        makes_image: false,
        docker: OwnDocker::Off,
        run_id: "check-1".into(),
        environment: ProjectRunEnvironment {
            memory_mb: 4_096,
            cpus: 2,
            total_seconds: 1_800,
            ..environment()
        },
        source,
        git: None,
        cache: RunCacheMount::None,
    };
    let arguments = create_arguments(
        ContainerProgram::Docker,
        "server-1",
        "name-1",
        &request,
        false,
    )
    .unwrap();
    let mut expected = [
        "run",
        "--detach",
        "--rm",
        "--pull=never",
        "--name",
        "name-1",
        "--label",
        "dev.termloop.server=server-1",
        "--label",
        "dev.termloop.run=check-1",
        "--label",
        "dev.termloop.project=project-1",
        "--network",
        "none",
        "--user",
        // The checkout does not exist here, so its owner is unknown.
        "10001:10001",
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
        "--tmpfs",
        "/workspace:rw,exec,nosuid,nodev,size=2048m,mode=1777",
        "--tmpfs",
        "/home/termloop:rw,exec,nosuid,nodev,size=2048m,mode=1777",
        "--tmpfs",
        "/tmp:rw,exec,nosuid,nodev,size=1024m,mode=1777",
        "--mount",
        "type=bind,source=/state/pool/slot 1,target=/source,readonly",
        "--workdir",
        "/workspace",
        "--env",
        "HOME=/home/termloop",
        "--env",
        "CI=1",
    ]
    .map(str::to_owned)
    .to_vec();
    for variable in PROXY_VARIABLES {
        expected.extend(["--env".into(), format!("{variable}=")]);
    }
    expected.extend(
        [
            "--no-healthcheck",
            "--entrypoint",
            "sh",
            "--",
            "node:22",
            "-c",
            KEEPALIVE,
            "termloop",
            // Its time, what its commands may wait, and what is kept to end it.
            "6000",
        ]
        .map(str::to_owned),
    );
    assert_eq!(arguments, expected);
}

#[test]
fn only_the_network_and_podman_change_the_arguments() {
    let folders = Folders::new();
    let closed = request(&folders, environment());
    let mut open = closed.clone();
    open.environment.network = RunNetwork::Open;
    let arguments = |program, request| create_arguments(program, "s", "n", request, false).unwrap();
    let docker = arguments(ContainerProgram::Docker, &closed);
    let differing = |other: &[String]| {
        other
            .iter()
            .filter(|argument| !docker.contains(argument))
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(
        differing(&arguments(ContainerProgram::Docker, &open)),
        ["bridge"]
    );
    let podman = arguments(ContainerProgram::Podman, &closed);
    assert_eq!(
        differing(&podman)
            .iter()
            .filter(|argument| !argument.ends_with(",notmpcopyup"))
            .collect::<Vec<_>>(),
        ["--userns=keep-id", "--read-only-tmpfs=false"]
    );
}

#[test]
fn nothing_that_widens_a_container_is_ever_passed() {
    let folders = Folders::new();
    let mut request = request(&folders, environment());
    request.environment.network = RunNetwork::Open;
    for program in [ContainerProgram::Docker, ContainerProgram::Podman] {
        let arguments = create_arguments(program, "s", "n", &request, false).unwrap();
        for argument in &arguments {
            for forbidden in [
                "--privileged",
                "--cap-add",
                "--device",
                "--volume",
                "--pid",
                "--ipc",
                "--uts",
                "--env-file",
                "--group-add",
                "docker.sock",
                "host",
                "unconfined",
            ] {
                assert!(
                    argument == "--pids-limit" || !argument.contains(forbidden),
                    "{argument}"
                );
            }
        }
        // One mount, read-only, and no variable without a value of its own.
        let after = |option: &str| {
            arguments
                .windows(2)
                .filter(|pair| pair[0] == option)
                .map(|pair| pair[1].clone())
                .collect::<Vec<_>>()
        };
        let mounts = after("--mount");
        assert_eq!(mounts.len(), 1);
        assert!(mounts[0].ends_with(",target=/source,readonly"));
        assert!(after("--env").iter().all(|value| value.contains('=')));
    }
}

#[test]
fn commands_never_run_as_root() {
    assert_eq!(container_user(Some((501, 20)), false), "501:20");
    assert_eq!(container_user(Some((501, 0)), false), "501:501");
    assert_eq!(container_user(Some((0, 0)), false), "10001:10001");
    assert_eq!(container_user(None, false), "10001:10001");
    assert_eq!(container_user(Some((501, 20)), true), "0:0");
    assert_eq!(container_user(None, true), "0:0");
}

#[test]
fn a_checkout_path_that_could_add_a_mount_option_is_refused() {
    let folders = Folders::new();
    for path in ["/a,readonly=false", "/a\"b", "/a\nb", "relative/checkout"] {
        let mut request = request(&folders, environment());
        request.source = path.into();
        assert_eq!(
            create_arguments(ContainerProgram::Docker, "s", "n", &request, false),
            None,
            "{path}"
        );
    }
}

#[test]
fn a_run_starts_with_its_copy_and_its_setup_results() {
    let folders = Folders::new();
    let cli = FakeCli::new(|call| {
        if is_command(call) {
            match call.last().unwrap().as_str() {
                "npm ci" => exited(0, "added 3 packages\n"),
                "slow" => timed_out("still"),
                _ => exited(2, "\u{1b}[31mbroken\n"),
            }
        } else {
            exited(0, "")
        }
    });
    let prepared = runtime(&folders, cli.clone())
        .start(&request(
            &folders,
            ProjectRunEnvironment {
                setup_commands: vec!["npm ci".into(), "slow".into(), "-x; false".into()],
                ..environment()
            },
        ))
        .unwrap();
    use PlaybookEvaluatorSetupOutcome as Outcome;
    assert_eq!(
        prepared
            .setup
            .iter()
            .map(|command| (
                command.command.as_str(),
                command.outcome,
                command.output.as_str()
            ))
            .collect::<Vec<_>>(),
        [
            ("npm ci", Outcome::Exited(0), "added 3 packages\n"),
            ("slow", Outcome::TimedOut, "still"),
            ("-x; false", Outcome::Exited(2), "broken\n"),
        ]
    );
    let name = prepared.container.name.clone();
    assert!(name.starts_with("termloop-run-"));
    let calls = cli.calls.lock().unwrap().clone();
    let server = server_id(&folders);
    assert_eq!(
        calls[0],
        [
            "ps",
            "--all",
            "--quiet",
            "--no-trunc",
            "--filter",
            &format!("label=dev.termloop.server={server}"),
            "--filter",
            "label=dev.termloop.run"
        ]
    );
    assert_eq!(calls[1][..2], ["network", "ls"]);
    assert_eq!(calls[2][..3], ["volume", "ls", "--quiet"]);
    let calls = &calls[2..];
    assert_eq!(
        calls[1],
        ["image", "inspect", "--format", "{{.Id}}", "--", "node:22"]
    );
    assert_eq!(calls[2][0], "info");
    let calls = &calls[1..];
    assert_eq!(calls[2][0], "run");
    assert_eq!(calls[3], ["exec", "--", &name, "sh", "-c", COPY]);
    assert_eq!(
        calls[4],
        [
            "exec",
            "--workdir",
            "/workspace",
            "--",
            &name,
            "sh",
            "-c",
            EXECUTE,
            "termloop",
            "/tmp/.termloop-own",
            "npm ci"
        ]
    );
    // The command that ran out of time is killed inside the container.
    assert_eq!(calls[6], ["exec", "--", &name, "sh", "-c", KILL_ALL]);
    // Setup counts against no command of the agent.
    let output = prepared
        .container
        .run_command("true", None, CommandUser::Own)
        .unwrap();
    assert_eq!(output.commands_left, RUN_COMMANDS_MAX - 1);
}

#[test]
fn every_failed_start_is_typed_and_leaves_no_container() {
    let folders = Folders::new();
    let start = |answer: fn(&[String]) -> Option<ContainerAnswer>| {
        let cli = FakeCli::new(answer);
        let failure = runtime(&folders, cli.clone())
            .start(&request(&folders, environment()))
            .unwrap_err();
        (failure, cli)
    };
    let (failure, cli) = start(|_| None);
    assert_eq!(failure, RunContainerFailure::RuntimeUnavailable);
    assert!(cli.calls_of("run").is_empty());
    let (failure, _) = start(|_| failed("Cannot connect to the Docker daemon"));
    assert_eq!(failure, RunContainerFailure::RuntimeUnavailable);
    let (failure, cli) = start(|call| {
        if call[0] == "image" {
            failed("No such image")
        } else {
            exited(0, "")
        }
    });
    assert_eq!(failure, RunContainerFailure::ImageMissing);
    assert!(cli.calls_of("run").is_empty());
    for (verb, expected) in [
        ("run", RunContainerFailure::CreateFailed),
        ("exec", RunContainerFailure::CopyFailed),
    ] {
        let cli = FakeCli::new(move |call| {
            if call[0] == verb {
                timed_out("")
            } else {
                exited(0, "")
            }
        });
        let failure = runtime(&folders, cli.clone())
            .start(&request(&folders, environment()))
            .unwrap_err();
        assert_eq!(failure, expected);
        let created = cli.calls_of("run")[0].clone();
        let name = &created[created.iter().position(|a| a == "--name").unwrap() + 1];
        assert_eq!(
            cli.calls_of("rm"),
            [["rm", "--force", "--volumes", "--", name]]
        );
    }
    assert_eq!(
        [
            RunContainerFailure::RuntimeUnavailable,
            RunContainerFailure::ImageMissing,
            RunContainerFailure::CreateFailed,
            RunContainerFailure::CopyFailed,
            RunContainerFailure::DiskLimit,
            RunContainerFailure::CacheMissing,
            RunContainerFailure::NetworkUnavailable,
            RunContainerFailure::ProxyImageMissing,
            RunContainerFailure::ProxyFailed
        ]
        .map(RunContainerFailure::reason),
        [
            "containerRuntimeUnavailable",
            "runImageMissing",
            "runContainerFailed",
            "runContainerFailed",
            "runDiskLimit",
            "runCacheMissing",
            "runNetworkUnavailable",
            "runProxyImageMissing",
            "runProxyFailed"
        ]
    );
}

#[test]
fn the_sweep_removes_only_this_servers_containers_and_only_once() {
    let folders = Folders::new();
    let own = "a".repeat(64);
    let listed = own.clone();
    let cli = FakeCli::new(move |call| exited(0, if call[0] == "ps" { &listed } else { "" }));
    // A server that never started a container asks its engine nothing.
    assert!(runtime(&folders, cli.clone()).sweep_orphans());
    assert!(cli.calls.lock().unwrap().is_empty());

    started(&folders, environment(), cli.clone());
    let server = server_id(&folders);
    cli.calls.lock().unwrap().clear();
    let restarted = runtime(&folders, cli.clone());
    assert!(restarted.sweep_orphans());
    assert!(cli.calls_of("ps")[0].contains(&format!("label=dev.termloop.server={server}")));
    assert_eq!(
        cli.calls_of("rm"),
        [["rm", "--force", "--volumes", "--", &own]]
    );
    // From now on containers of this daemon may be alive: never again.
    assert!(restarted.sweep_orphans());
    restarted.start(&request(&folders, environment())).unwrap();
    assert_eq!(cli.calls_of("ps").len(), 1);
    assert_eq!(cli.calls_of("rm").len(), 1);

    // Another server on the same engine has another identity.
    let other = Folders::new();
    started(&other, environment(), FakeCli::new(|_| exited(0, "")));
    assert_ne!(server_id(&other), server);
}

#[test]
fn no_container_starts_before_the_sweep_worked() {
    let folders = Folders::new();
    let cli = FakeCli::new(|call| match call[0].as_str() {
        "ps" => exited(0, &"b".repeat(64)),
        "rm" => failed("engine is busy"),
        _ => exited(0, ""),
    });
    assert_eq!(
        runtime(&folders, cli.clone()).start(&request(&folders, environment())),
        Err(RunContainerFailure::RuntimeUnavailable)
    );
    assert_eq!(cli.calls_of("rm").len(), REMOVE_ATTEMPTS);
    assert!(cli.calls_of("run").is_empty());
}

#[test]
fn a_command_returns_its_exit_code_and_bounded_output() {
    let folders = Folders::new();
    let cli = FakeCli::new(|call| {
        if is_command(call) {
            Some(ContainerAnswer {
                code: Some(1),
                stdout: b"\x1b[1mstart\n".to_vec(),
                stdout_tail: CommandOutputTail {
                    bytes: vec![b'x'; RUN_OUTPUT_MAX_BYTES],
                    dropped: 5_000,
                },
                stderr: vec![],
            })
        } else {
            exited(0, "")
        }
    });
    let container = started(&folders, environment(), cli.clone());
    let output = container
        .run_command("npm test\nexit 1", None, CommandUser::Own)
        .unwrap();
    assert_eq!(output.exit_code, Some(1));
    assert!(!output.timed_out);
    assert!(output.output.starts_with("start\n"));
    assert!(output.output.contains("bytes left out"));
    assert!(output.output_bytes_left_out > 5_000);
    assert!(output.output.len() < RUN_OUTPUT_MAX_BYTES + 100);
    // Whatever the command says, it is one argument.
    assert_eq!(
        cli.calls_of("exec").last().unwrap().last().unwrap(),
        "npm test\nexit 1"
    );
}

#[test]
fn a_command_gets_no_more_time_than_the_project_and_the_run_allow() {
    let folders = Folders::new();
    let cli = FakeCli::new(|_| exited(0, ""));
    let last_timeout = |cli: &FakeCli| *cli.timeouts.lock().unwrap().last().unwrap();
    let container = started(
        &folders,
        ProjectRunEnvironment {
            command_timeout_seconds: 100,
            total_seconds: 300,
            ..environment()
        },
        cli.clone(),
    );
    for (asked, given) in [(None, 100), (Some(5), 5), (Some(3_600), 100), (Some(0), 1)] {
        let output = container
            .run_command("true", asked, CommandUser::Own)
            .unwrap();
        assert_eq!(last_timeout(&cli), Duration::from_secs(given), "{asked:?}");
        // What is left excludes the time kept for the report.
        assert!((230..=240).contains(&output.seconds_left));
    }

    // A minute and a bit before the end only that bit is left; after it the
    // agent is told to report.
    let ending = |left: Duration| RunContainer {
        asked_docker: OwnDocker::Off,
        docker: None,
        commands_max: RUN_COMMANDS_MAX,
        installs_programs: false,
        run_id: "check-1".into(),
        runtime: container.runtime.clone(),
        name: container.name.clone(),
        parts: container.parts.clone(),
        disk: None,
        environment: container.environment.clone(),
        reads_cache: false,
        ends_at_epoch_ms: 0,
        ends_at: Instant::now() + left,
        state: Mutex::default(),
    };
    ending(RUN_REPORT_RESERVE + Duration::from_secs(10))
        .run_command("true", None, CommandUser::Own)
        .unwrap();
    assert!(last_timeout(&cli) <= Duration::from_secs(10));
    let commands = cli.calls_of("exec").len();
    assert_eq!(
        ending(RUN_REPORT_RESERVE).run_command("true", None, CommandUser::Own),
        Err(RunCommandRefusal::TimeLimit)
    );
    assert_eq!(cli.calls_of("exec").len(), commands);
}

#[test]
fn the_number_of_commands_is_bounded() {
    let folders = Folders::new();
    let container = started(&folders, environment(), FakeCli::new(|_| exited(0, "")));
    for left in (0..RUN_COMMANDS_MAX).rev() {
        assert_eq!(
            container
                .run_command("true", None, CommandUser::Own)
                .unwrap()
                .commands_left,
            left
        );
    }
    assert_eq!(
        container.run_command("true", None, CommandUser::Own),
        Err(RunCommandRefusal::CommandLimit)
    );
}

#[test]
fn only_one_command_runs_at_a_time() {
    let folders = Folders::new();
    let (entered, wait_entered) = std::sync::mpsc::channel();
    let (go_on, wait_go_on) = std::sync::mpsc::channel::<()>();
    let wait_go_on = Mutex::new(wait_go_on);
    let cli = FakeCli::new(move |call| {
        if is_command(call) && call.last().unwrap() == "first" {
            entered.send(()).unwrap();
            wait_go_on
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
        }
        exited(0, "")
    });
    let container = started(&folders, environment(), cli);
    let running = std::thread::spawn({
        let container = container.clone();
        move || container.run_command("first", None, CommandUser::Own)
    });
    wait_entered.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(
        container.run_command("second", None, CommandUser::Own),
        Err(RunCommandRefusal::Busy)
    );
    go_on.send(()).unwrap();
    running.join().unwrap().unwrap();
    container
        .run_command("second", None, CommandUser::Own)
        .unwrap();
}

#[test]
fn a_command_out_of_time_is_killed_or_its_container_goes() {
    for kill_works in [true, false] {
        let folders = Folders::new();
        let cli = FakeCli::new(move |call| {
            if is_command(call) {
                timed_out("half")
            } else if is_kill(call) && !kill_works {
                timed_out("")
            } else {
                exited(0, "")
            }
        });
        let container = started(&folders, environment(), cli.clone());
        let output = container
            .run_command("sleep 999", Some(1), CommandUser::Own)
            .unwrap();
        assert!(output.timed_out);
        assert_eq!(output.exit_code, None);
        assert_eq!(output.output, "half");
        assert!(is_kill(cli.calls_of("exec").last().unwrap()));
        if kill_works {
            assert!(cli.calls_of("rm").is_empty());
            container
                .run_command("true", None, CommandUser::Own)
                .unwrap();
        } else {
            assert_eq!(cli.calls_of("rm").len(), 1);
            assert_eq!(
                container.run_command("true", None, CommandUser::Own),
                Err(RunCommandRefusal::ContainerGone)
            );
        }
    }
}

#[test]
fn a_lost_container_is_not_a_failed_command() {
    for running in [true, false] {
        let folders = Folders::new();
        let cli = FakeCli::new(move |call| {
            if is_command(call) {
                failed("Error response from daemon")
            } else if call[0] == "inspect" {
                exited(0, if running { "true\n" } else { "false\n" })
            } else {
                exited(0, "")
            }
        });
        let container = started(&folders, environment(), cli.clone());
        let answer = container.run_command("true", None, CommandUser::Own);
        if running {
            assert_eq!(answer.unwrap().exit_code, Some(1));
        } else {
            assert_eq!(answer, Err(RunCommandRefusal::ContainerGone));
            assert_eq!(cli.calls_of("rm").len(), 1);
        }
    }
}

#[test]
fn a_removed_container_takes_no_command() {
    let folders = Folders::new();
    let cli = FakeCli::new(|call| match call[0].as_str() {
        "rm" => failed("Error: No such container: x"),
        _ => exited(0, ""),
    });
    let container = started(&folders, environment(), cli.clone());
    assert!(container.remove());
    let commands = cli.calls_of("exec").len();
    assert_eq!(
        container.run_command("true", None, CommandUser::Own),
        Err(RunCommandRefusal::ContainerGone)
    );
    assert_eq!(cli.calls_of("exec").len(), commands);
}

#[test]
fn availability_is_typed_and_briefly_reused() {
    let folders = Folders::new();
    for (answer, expected) in [
        (None, ContainerRuntimeState::ProgramMissing),
        (
            failed("no engine"),
            ContainerRuntimeState::EngineNotAnswering,
        ),
        (timed_out(""), ContainerRuntimeState::EngineNotAnswering),
        (exited(0, ""), ContainerRuntimeState::Available),
    ] {
        let cli = FakeCli::new(move |_| answer.clone());
        let runtime = runtime(&folders, cli.clone());
        assert_eq!(runtime.availability(), expected);
        assert_eq!(runtime.availability(), expected);
        assert_eq!(
            *cli.calls.lock().unwrap(),
            [["ps", "--quiet", "--filter", "label=dev.termloop.run=none"]]
        );
    }
    assert_eq!(
        ContainerProgram::parse("podman"),
        Some(ContainerProgram::Podman)
    );
    assert_eq!(ContainerProgram::parse("/tmp/docker"), None);
}

/// Needs a Docker engine that already holds `alpine`:
/// `cargo test -p termloop-core --lib a_real_engine -- --ignored`
#[test]
#[ignore = "needs a Docker engine with the alpine image"]
fn a_real_engine_isolates_a_run() {
    let folders = Folders::new();
    std::fs::write(folders.source().join("file.txt"), "from the commit").unwrap();
    std::fs::write(folders.source().join(".git"), "gitdir: /elsewhere").unwrap();
    let runtime = real_runtime(&folders);
    assert_eq!(runtime.availability(), ContainerRuntimeState::Available);
    let prepared = runtime
        .start(&RunContainerRequest {
            makes_image: false,
            docker: OwnDocker::Off,
            run_id: "termloop-test-run".into(),
            environment: ProjectRunEnvironment {
                enabled: true,
                image: "alpine".into(),
                memory_mb: 256,
                cpus: 1,
                command_timeout_seconds: 20,
                total_seconds: 300,
                setup_commands: vec!["echo prepared > setup.txt; exit 3".into()],
                ..ProjectRunEnvironment::unconfigured("termloop-test-project")
            },
            source: folders.source(),
            git: None,
            cache: RunCacheMount::None,
        })
        .expect("the container starts");
    struct Removed(Arc<RunContainer>);
    impl Drop for Removed {
        fn drop(&mut self) {
            self.0.remove();
        }
    }
    let removed = Removed(prepared.container.clone());
    let container = &prepared.container;
    assert_eq!(
        prepared.setup[0].outcome,
        PlaybookEvaluatorSetupOutcome::Exited(3)
    );
    let run = |command: &str| {
        container
            .run_command(command, None, CommandUser::Own)
            .unwrap()
    };

    let output = run("pwd; cat file.txt setup.txt; ls -a; id -u; echo $CI $HOME; echo $PATH >&2");
    assert_eq!(output.exit_code, Some(0), "{}", output.output);
    assert!(
        output
            .output
            .contains("/workspace\nfrom the commitprepared")
    );
    assert!(!output.output.contains(".git"));
    assert!(output.output.contains("\n1 /home/termloop\n"));
    assert!(output.output.contains("/usr/local/sbin"));
    assert_ne!(run("test $(id -u) = 0").exit_code, Some(0));

    // The checkout cannot be written, not even through a new mount.
    let output = run("echo changed > /source/file.txt || echo refused");
    assert!(output.output.contains("Read-only file system"));
    assert!(output.output.contains("refused"));
    assert_ne!(run("mount -o remount,rw /source").exit_code, Some(0));
    assert_eq!(
        std::fs::read_to_string(folders.source().join("file.txt")).unwrap(),
        "from the commit"
    );
    assert_ne!(run("touch /etc/x").exit_code, Some(0));
    assert_eq!(
        run("echo changed > file.txt && echo x > /tmp/x && echo x > ~/x").exit_code,
        Some(0)
    );

    // No route anywhere, no capability, and nothing of the daemon's environment.
    assert_eq!(run("ip route").output, "");
    assert!(!run("ls /sys/class/net").output.contains("eth"));
    assert_ne!(run("wget -T 3 -q -O- http://1.1.1.1").exit_code, Some(0));
    assert!(
        run("grep CapEff /proc/self/status")
            .output
            .contains("0000000000000000")
    );
    assert!(
        run("grep NoNewPrivs /proc/self/status")
            .output
            .trim()
            .ends_with('1')
    );
    assert!(!run("env").output.contains("CARGO"));

    // At its limit a command is killed inside, its children included, and
    // the container still works.
    let output = container
        .run_command(
            "sleep 321 & echo begun; sleep 321",
            Some(2),
            CommandUser::Own,
        )
        .unwrap();
    assert!(output.timed_out);
    assert_eq!(output.output, "begun\n");
    assert!(!run("ps -o args").output.contains("sleep 321"));

    let output = run("seq 1 200000");
    assert!(output.output.starts_with("1\n2\n"));
    assert!(output.output.ends_with("199999\n200000\n"));
    assert!(output.output_bytes_left_out > 1_000_000);

    assert!(container.is_running());
    assert!(container.remove());
    assert!(!container.is_running());
    drop(removed);

    // A container left by an earlier daemon goes with the next one's sweep.
    let left_behind = runtime
        .start(&RunContainerRequest {
            makes_image: false,
            docker: OwnDocker::Off,
            run_id: "termloop-test-orphan".into(),
            environment: ProjectRunEnvironment {
                enabled: true,
                image: real_image(),
                memory_mb: 256,
                ..ProjectRunEnvironment::unconfigured("termloop-test-project")
            },
            source: folders.source(),
            git: None,
            cache: RunCacheMount::None,
        })
        .unwrap();
    let _cleanup = Removed(left_behind.container.clone());
    assert!(real_runtime(&folders).sweep_orphans());
    assert!(!left_behind.container.is_running());
}

#[test]
#[ignore = "needs a Docker engine with the alpine image"]
fn a_real_container_lists_and_reads_exactly_what_changed_in_it() {
    use changed_files::ChangeSource as _;

    let folders = Folders::new();
    let source = folders.source();
    std::fs::create_dir_all(source.join("src")).unwrap();
    for (path, content) in [
        ("src/kept.txt", "kept"),
        ("src/edited.txt", "before"),
        ("src/gone.txt", "gone"),
        ("became-a-link", "file"),
    ] {
        std::fs::write(source.join(path), content).unwrap();
    }
    let runtime = real_runtime(&folders);
    let prepared = runtime
        .start(&RunContainerRequest {
            makes_image: false,
            docker: OwnDocker::Off,
            run_id: "termloop-test-changes".into(),
            environment: ProjectRunEnvironment {
                enabled: true,
                image: real_image(),
                memory_mb: 256,
                cpus: 1,
                command_timeout_seconds: 20,
                total_seconds: 300,
                ..ProjectRunEnvironment::unconfigured("termloop-test-project")
            },
            source,
            git: None,
            cache: RunCacheMount::None,
        })
        .expect("the container starts");
    struct Removed(Arc<RunContainer>);
    impl Drop for Removed {
        fn drop(&mut self) {
            self.0.remove();
        }
    }
    let removed = Removed(prepared.container.clone());
    let container = &prepared.container;
    let made = container
        .run_command(
            "printf after > src/edited.txt; rm src/gone.txt became-a-link; ln -s /etc/passwd became-a-link; \
             mkfifo pipe; mkdir -p 'new one/deep' built; echo x > 'new one/deep/a b.sh'; chmod +x 'new one/deep/a b.sh'; echo x > built/out; \
             sleep 321 &",
            None,
                CommandUser::Own,
        )
        .unwrap();
    assert_eq!(made.exit_code, Some(0), "{}", made.output);
    let changes = container.changed_files().unwrap();
    assert!(matches!(
        container.run_command("true", None, CommandUser::Own),
        Err(RunCommandRefusal::Busy)
    ));
    let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
    let mut folders_made = text(changes.new_folders().unwrap())
        .lines()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    folders_made.sort();
    assert_eq!(folders_made, ["./built", "./new one"]);
    let listed = text(changes.differences(&["./built".into()]).unwrap());
    let mut shown = listed
        .lines()
        .map(|line| {
            let side = if line.starts_with('\t') {
                "after"
            } else {
                "before"
            };
            let line = line.trim_start_matches('\t');
            let (kind, path) = (&line[..1], line.split_once("  ").unwrap().1);
            format!("{side} {kind} {path}")
        })
        .collect::<Vec<_>>();
    shown.sort();
    assert_eq!(
        shown,
        [
            "after f ./src/edited.txt",
            "after l ./became-a-link",
            "after o ./pipe",
            "after x ./new one/deep/a b.sh",
            "before f ./became-a-link",
            "before f ./src/edited.txt",
            "before f ./src/gone.txt",
        ],
        "{listed}"
    );
    let edited = "./src/edited.txt".to_owned();
    assert_eq!(
        text(changes.sizes(std::slice::from_ref(&edited)).unwrap()).trim(),
        "5"
    );
    assert_eq!(changes.read(&edited, 5).unwrap(), b"after");
    assert_eq!(
        changes.read(&edited, 4),
        Err(changed_files::ChangeReadFailure::TooLong)
    );
    // A link is never followed, whatever the listing said.
    assert!(changes.read("./became-a-link", 100).is_err());
    assert!(changes.sizes(&["./became-a-link".into()]).is_err());
    drop(changes);
    assert_eq!(
        container
            .run_command("true", None, CommandUser::Own)
            .unwrap()
            .exit_code,
        Some(0)
    );
    let left = container
        .run_command("ps -o args", None, CommandUser::Own)
        .unwrap();
    assert!(!left.output.contains("sleep 321"), "{}", left.output);
    drop(removed);
}
