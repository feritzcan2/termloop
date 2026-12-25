//! Runs that reach nothing but the hosts of their allow-list.

use termloop_domain::RunWorkspaceStorage;

use super::super::arguments::{LABEL_RUN, LABEL_SERVER};
use super::super::images::ImageFailure;
use super::super::proxy::{
    AllowListState, BUILT_PROXY_DOCKERFILE, BUILT_PROXY_IMAGE, PROXY_LISTENS,
    RUN_PROXY_IMAGE_DEFAULT, network_arguments, proxy_arguments, squid_configuration,
};
use super::*;

fn listed() -> ProjectRunEnvironment {
    ProjectRunEnvironment {
        network: RunNetwork::AllowList,
        allowed_hosts: Some(vec!["registry.npmjs.org".into(), "*.nuget.org".into()]),
        ..environment()
    }
}

/// An engine that can isolate a network, and answers the rest with `other`.
fn engine(
    other: impl Fn(&[String]) -> Option<ContainerAnswer> + Send + Sync + 'static,
) -> Arc<FakeCli> {
    FakeCli::new(move |call| {
        if call[0] == "version" {
            exited(0, "29.4.1\n")
        } else {
            other(call)
        }
    })
}

#[test]
fn the_network_the_proxy_and_the_run_have_exactly_these_arguments() {
    let folders = Folders::new();
    let configuration = folders.0.join("proxy.conf");
    std::fs::write(&configuration, "").unwrap();
    let request = RunContainerRequest {
        source: "/state/slot".into(),
        git: None,
        ..request(&folders, listed())
    };
    let labels = [
        "--label",
        "dev.termloop.server=server-1",
        "--label",
        "dev.termloop.run=check-1",
        "--label",
        "dev.termloop.project=project-1",
    ];
    assert_eq!(
        network_arguments("server-1", "name-1", &request),
        [
            &[
                "network",
                "create",
                "--internal",
                "--opt",
                "com.docker.network.bridge.gateway_mode_ipv4=isolated",
                "--opt",
                "com.docker.network.bridge.gateway_mode_ipv6=isolated",
            ][..],
            &labels,
            &["--", "name-1-network"],
        ]
        .concat()
    );
    let user = container_user(termloop_platform::path_owner(&configuration), false);
    let mount = format!(
        "type=bind,source={},target=/etc/termloop/squid.conf,readonly",
        configuration.display()
    );
    assert_eq!(
        proxy_arguments("server-1", "name-1", &request, &configuration, "squid:1").unwrap(),
        [
            &["run", "--detach", "--rm", "--pull=never", "--name", "name-1-proxy"][..],
            &labels,
            &[
                "--network",
                "name-1-network",
                "--network-alias",
                "termloop-proxy",
                "--user",
                &user,
                "--cap-drop=ALL",
                "--security-opt=no-new-privileges",
                "--pids-limit",
                "64",
                "--memory",
                "256m",
                "--memory-swap",
                "256m",
                "--cpus",
                "1",
                "--read-only",
                "--tmpfs",
                "/tmp:rw,noexec,nosuid,nodev,size=16m,mode=1777",
                "--mount",
                &mount,
                "--no-healthcheck",
                "--entrypoint",
                "sh",
                "--",
                "squid:1",
                "-c",
                r#"exec "$(command -v squid || command -v squid-gnutls || command -v squid-openssl)" -N -f /etc/termloop/squid.conf"#,
            ],
        ]
        .concat()
    );
    // The run differs from one without a network in these alone.
    let arguments = |environment, way| {
        create_arguments(
            ContainerProgram::Docker,
            "server-1",
            "name-1",
            &RunContainerRequest {
                environment,
                ..request.clone()
            },
            way,
            false,
        )
        .unwrap()
    };
    let without = arguments(environment(), WayOut::Engine);
    let with = arguments(listed(), WayOut::Proxy("squid:1"));
    let added = with
        .iter()
        .filter(|part| !without.contains(part))
        .map(String::as_str)
        .collect::<Vec<_>>();
    assert_eq!(
        added,
        [
            "name-1-network",
            "HTTP_PROXY=http://termloop-proxy:3128",
            "http_proxy=http://termloop-proxy:3128",
            "HTTPS_PROXY=http://termloop-proxy:3128",
            "https_proxy=http://termloop-proxy:3128",
            "NO_PROXY=localhost,127.0.0.1,::1",
            "no_proxy=localhost,127.0.0.1,::1",
            "--dns",
            "127.0.0.1",
        ]
    );
    assert_eq!(with.iter().filter(|part| *part == "--network").count(), 1);
}

#[test]
fn the_proxy_is_configured_from_the_list_and_nothing_else() {
    let hosts = ["registry.npmjs.org".to_owned(), "*.nuget.org".into()];
    let configuration = squid_configuration(&hosts);
    assert_eq!(
        configuration.lines().take(9).collect::<Vec<_>>(),
        [
            "http_port 3128",
            r"acl allowed dstdom_regex -n -i ^registry\.npmjs\.org$",
            r"acl allowed dstdom_regex -n -i ^.+\.nuget\.org$",
            "acl allowed_ports port 80 443",
            "acl own_addresses dst 0.0.0.0/8 127.0.0.0/8 169.254.0.0/16 ::1/128 fe80::/10",
            "http_access deny !allowed_ports",
            "http_access deny !allowed",
            "http_access deny own_addresses",
            "http_access allow all",
        ]
    );
    assert!(configuration.contains("\ncache deny all\ncache_mem 0 MB\n"));
    assert!(!configuration.contains("  "));
    // What was never validated defines nothing, and nothing allows nothing.
    let refused = squid_configuration(&["x\nhttp_access allow all".into()]);
    assert!(refused.contains("\nhttp_access deny all\n"));
    assert!(!refused.contains("allow all"));
}

#[test]
fn a_run_starts_after_its_proxy_and_takes_all_of_it_along() {
    let folders = Folders::new();
    let checks = std::sync::atomic::AtomicU32::new(0);
    let cli = engine(move |call| {
        let listens = call.last().unwrap() == PROXY_LISTENS;
        // Not ready the first time it is asked.
        let early = listens && checks.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0;
        exited(i32::from(early), "")
    });
    let container = started(&folders, listed(), cli.clone());
    let name = container.name.clone();
    let calls = cli.calls.lock().unwrap().clone();
    let made = calls
        .iter()
        .filter(|call| !matches!(call[1].as_str(), "ls" | "--all" | "inspect" | "--format"))
        .map(|call| call[..2].join(" "))
        .collect::<Vec<_>>();
    assert_eq!(
        made,
        [
            "network create",
            "run --detach",
            "network connect",
            "exec --",
            "exec --",
            "run --detach",
            "exec --",
            "exec --"
        ]
    );
    let connect = calls.iter().find(|call| call[1] == "connect").unwrap();
    let proxy = format!("{name}-proxy");
    assert_eq!(connect, &["network", "connect", "--", "bridge", &proxy]);
    // Only the proxy is given the configuration, and both images are asked
    // for before anything is made.
    let configuration = folders.0.join("run-proxy").join(format!("{name}.conf"));
    assert_eq!(
        std::fs::read_to_string(&configuration).unwrap(),
        squid_configuration(&listed().allowed_hosts.unwrap())
    );
    let mounting = calls
        .iter()
        .filter(|call| call.iter().any(|part| part.contains("run-proxy")))
        .count();
    assert_eq!(mounting, 1);
    assert!(
        calls
            .iter()
            .any(|call| call[0] == "image" && call.last().unwrap() == RUN_PROXY_IMAGE_DEFAULT)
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
            vec!["rm", "--force", "--volumes", "--", &proxy],
            vec!["network", "rm", "--", &format!("{name}-network")],
        ]
    );
    assert!(!configuration.exists());
}

#[test]
fn a_rootless_engine_runs_the_commands_but_not_the_proxy_as_its_root() {
    let users = |security: &'static str| {
        let folders = Folders::new();
        let cli = engine(move |call| exited(0, if call[0] == "info" { security } else { "" }));
        runtime(&folders, cli.clone())
            .start(&request(&folders, listed()))
            .unwrap();
        cli.calls_of("run")
            .iter()
            .filter(|call| call[1] == "--detach")
            .map(|call| {
                let at = call.iter().position(|part| part == "--user").unwrap();
                call[at + 1].clone()
            })
            .collect::<Vec<_>>()
    };
    let own = users(r#"["name=seccomp,profile=builtin"]"#);
    assert_eq!(own.len(), 2);
    assert!(own.iter().all(|user| user != "0:0"));
    let rootless = users(r#"["name=seccomp,profile=builtin","name=rootless"]"#);
    assert_eq!(rootless, [own[0].as_str(), "0:0"]);
}

#[test]
fn a_proxy_image_the_engine_cannot_take_is_made_here() {
    let folders = Folders::new();
    let built = Arc::new(Mutex::new(false));
    let made = built.clone();
    let cli = engine(move |call| match call[0].as_str() {
        "pull" => failed("failed to Lchown"),
        "build" => {
            *made.lock().unwrap() = true;
            exited(0, "")
        }
        "image" if call.last().unwrap() == RUN_PROXY_IMAGE_DEFAULT => failed("No such image"),
        "image" if call.last().unwrap() == BUILT_PROXY_IMAGE && !*made.lock().unwrap() => {
            failed("No such image")
        }
        _ => exited(0, ""),
    });
    let runtime = runtime(&folders, cli.clone());
    assert_eq!(
        runtime.allow_list_state(),
        AllowListState::ProxyImageMissing
    );
    assert!(runtime.ensure_proxy_image().is_ok());
    assert!(*built.lock().unwrap());
    assert_eq!(*cli.inputs.lock().unwrap(), [BUILT_PROXY_DOCKERFILE]);
    assert_eq!(runtime.allow_list_state(), AllowListState::Available);
    runtime.start(&request(&folders, listed())).unwrap();
    assert!(cli.calls_of("run")[0].contains(&BUILT_PROXY_IMAGE.to_owned()));

    // An admin's own choice is not exchanged, and the first reason is told.
    let cli = engine(|call| match call[0].as_str() {
        "pull" => failed("no such tag"),
        "image" => failed("No such image"),
        _ => exited(0, ""),
    });
    let chosen = ContainerRuntime::with_cli(ContainerProgram::Docker, &folders.0, cli.clone())
        .with_proxy_image("acme/squid:1".into());
    assert_eq!(
        chosen.ensure_proxy_image(),
        Err(ImageFailure::Download("no such tag".into()))
    );
    assert!(cli.calls_of("build").is_empty());
}

#[test]
fn without_a_working_proxy_no_run_starts() {
    let start = |folders: &Folders, runtime: ContainerRuntime| {
        Arc::new(runtime).start(&request(folders, listed()))
    };
    for (version, expected) in [
        ("27.5.1", RunContainerFailure::NetworkUnavailable),
        ("", RunContainerFailure::NetworkUnavailable),
        ("dev", RunContainerFailure::NetworkUnavailable),
    ] {
        let folders = Folders::new();
        let cli =
            FakeCli::new(move |call| exited(0, if call[0] == "version" { version } else { "" }));
        let runtime = ContainerRuntime::with_cli(ContainerProgram::Docker, &folders.0, cli.clone());
        assert_eq!(runtime.allow_list_state(), AllowListState::Unsupported);
        assert_eq!(start(&folders, runtime), Err(expected), "{version}");
        assert!(cli.calls_of("run").is_empty());
    }
    let folders = Folders::new();
    let cli = engine(|_| exited(0, ""));
    let podman = ContainerRuntime::with_cli(ContainerProgram::Podman, &folders.0, cli.clone());
    assert_eq!(
        start(&folders, podman),
        Err(RunContainerFailure::NetworkUnavailable)
    );
    assert!(cli.calls_of("run").is_empty());

    let cli = engine(|call| {
        exited(
            i32::from(call[0] == "image" && call.last().unwrap() == "acme/squid:1"),
            "",
        )
    });
    let runtime = ContainerRuntime::with_cli(ContainerProgram::Docker, &folders.0, cli.clone())
        .with_proxy_image("acme/squid:1".into());
    assert_eq!(
        runtime.allow_list_state(),
        AllowListState::ProxyImageMissing
    );
    assert_eq!(
        start(&folders, runtime),
        Err(RunContainerFailure::ProxyImageMissing)
    );
    assert!(cli.calls_of("run").is_empty());

    // Whatever fails on the way, all of it is removed and nothing else runs.
    for (failing, expected) in [
        ("create", RunContainerFailure::NetworkUnavailable),
        ("--detach", RunContainerFailure::ProxyFailed),
        ("connect", RunContainerFailure::ProxyFailed),
    ] {
        let folders = Folders::new();
        let cli = engine(move |call| {
            if call[1] == failing {
                failed("no")
            } else {
                exited(0, "")
            }
        });
        let runtime = ContainerRuntime::with_cli(ContainerProgram::Docker, &folders.0, cli.clone());
        assert_eq!(start(&folders, runtime), Err(expected), "{failing}");
        // Only a proxy that was refused is tried again, its name freed first.
        let retries = if failing == "--detach" { 4 } else { 0 };
        assert!(cli.calls_of("run").len() <= 1 + retries);
        assert_eq!(cli.calls_of("rm").len(), 2 + retries);
        assert_eq!(cli.calls_of("network").last().unwrap()[1], "rm");
        assert_eq!(
            std::fs::read_dir(folders.0.join("run-proxy"))
                .unwrap()
                .count(),
            0
        );
    }
}

/// A runtime that keeps its warnings.
fn warning_runtime(
    folders: &Folders,
    cli: Arc<FakeCli>,
) -> (Arc<ContainerRuntime>, Arc<Mutex<Vec<String>>>) {
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let kept = warnings.clone();
    let runtime = ContainerRuntime::with_cli(ContainerProgram::Docker, &folders.0, cli)
        .with_warnings(move |line| kept.lock().unwrap().push(line.to_owned()));
    (Arc::new(runtime), warnings)
}

const NOT_SHARED_YET: &str = "docker: Error response from daemon: invalid mount config for type \"bind\": bind source path does not exist\n\nRun 'docker run --help' for more information\n";

#[test]
fn the_configuration_directory_is_there_before_any_run() {
    let folders = Folders::new();
    let cli = engine(|_| exited(0, ""));
    let _runtime = runtime(&folders, cli.clone());
    let directory = folders.0.join("run-proxy");
    assert!(directory.is_dir());
    assert!(cli.calls.lock().unwrap().is_empty());
}

#[test]
fn a_proxy_refused_at_first_is_started_again() {
    let folders = Folders::new();
    let refusals = std::sync::atomic::AtomicU32::new(0);
    let cli = engine(move |call| {
        let first =
            call[0] == "run" && refusals.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0;
        if first {
            failed(NOT_SHARED_YET)
        } else {
            exited(0, "")
        }
    });
    let (runtime, warnings) = warning_runtime(&folders, cli.clone());
    let run = runtime.start(&request(&folders, listed())).unwrap();
    let proxy = format!("{}-proxy", run.container.name);
    // The same container again, after whatever was left of the first is gone.
    let runs = cli.calls_of("run");
    assert_eq!(runs.len(), 3);
    assert_eq!(runs[0], runs[1]);
    assert!(runs[0].contains(&proxy) && !runs[2].contains(&proxy));
    assert_eq!(
        cli.calls_of("rm"),
        [["rm", "--force", "--volumes", "--", &proxy]]
    );
    assert_eq!(
        *warnings.lock().unwrap(),
        [
            "a run's proxy only started when tried again: docker: Error response from daemon: invalid mount config for type \"bind\": bind source path does not exist Run 'docker run --help' for more information"
        ]
    );
}

#[test]
fn a_proxy_that_never_starts_is_given_up_with_the_engines_reason() {
    let folders = Folders::new();
    let cli = engine(|call| {
        if call[0] == "run" {
            failed(&format!("no\r\n\u{1b}[31m{}", "x".repeat(5_000)))
        } else {
            exited(0, "")
        }
    });
    let (runtime, warnings) = warning_runtime(&folders, cli.clone());
    let began = Instant::now();
    assert_eq!(
        runtime.start(&request(&folders, listed())),
        Err(RunContainerFailure::ProxyFailed)
    );
    assert!(began.elapsed() < Duration::from_secs(15));
    assert_eq!(cli.calls_of("run").len(), 5);
    // The last calls remove the run's containers and its network.
    let calls = cli.calls.lock().unwrap().clone();
    let last = calls[calls.len() - 3..]
        .iter()
        .map(|call| call[..2].join(" "))
        .collect::<Vec<_>>();
    assert_eq!(last, ["rm --force", "rm --force", "network rm"]);
    let left = std::fs::read_dir(folders.0.join("run-proxy")).unwrap();
    assert_eq!(left.count(), 0);
    let warnings = warnings.lock().unwrap();
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].starts_with("a run's proxy could not be started: no [31mxxx"));
    assert!(warnings[0].len() < 500 && !warnings[0].contains(char::is_control));
}

#[test]
fn an_engine_that_does_not_answer_is_not_asked_for_the_proxy_again() {
    let folders = Folders::new();
    let cli = engine(|call| {
        if call[0] == "run" {
            timed_out("")
        } else {
            exited(0, "")
        }
    });
    let (runtime, warnings) = warning_runtime(&folders, cli.clone());
    assert_eq!(
        runtime.start(&request(&folders, listed())),
        Err(RunContainerFailure::ProxyFailed)
    );
    assert_eq!(cli.calls_of("run").len(), 1);
    assert_eq!(
        *warnings.lock().unwrap(),
        ["a run's proxy could not be started: no answer in time"]
    );
}

#[test]
fn the_sweep_takes_proxies_networks_and_configurations_of_this_server() {
    let folders = Folders::new();
    started(&folders, environment(), FakeCli::new(|_| exited(0, "")));
    let server = server_id(&folders);
    let left = folders.0.join("run-proxy");
    std::fs::write(left.join("termloop-run-1.conf"), "").unwrap();
    let cli = engine(|call| {
        exited(
            0,
            if call[..2] == ["network", "ls"] {
                "termloop-run-1-network\n"
            } else {
                ""
            },
        )
    });
    assert!(runtime(&folders, cli.clone()).sweep_orphans());
    assert_eq!(
        cli.calls_of("network"),
        [
            vec![
                "network",
                "ls",
                "--format",
                "{{.Name}}",
                "--filter",
                &format!("label={LABEL_SERVER}={server}"),
                "--filter",
                &format!("label={LABEL_RUN}"),
            ],
            vec!["network", "rm", "--", "termloop-run-1-network"],
        ]
    );
    // The directory stays for the runs to come.
    assert_eq!(std::fs::read_dir(&left).unwrap().count(), 0);
    let cli = engine(|call| exited(0, if call[0] == "network" { "bridge" } else { "" }));
    assert!(!runtime(&folders, cli.clone()).sweep_orphans());
    assert_eq!(cli.calls_of("network").len(), 1);
}

/// `cargo test -p termloop-teams-containers --lib a_real_engine -- --ignored`
#[test]
#[ignore = "needs a Docker engine with the alpine and proxy images, and the internet"]
fn a_real_engine_lets_a_run_reach_only_its_allowed_hosts() {
    let folders = Folders::new();
    let runtime = real_runtime(&folders);
    assert_eq!(runtime.allow_list_state(), AllowListState::Available);
    struct Removed(Arc<RunContainer>);
    impl Drop for Removed {
        fn drop(&mut self) {
            assert!(self.0.remove());
        }
    }
    let start = || {
        Removed(
            runtime
                .start(&RunContainerRequest {
                    makes_image: false,
                    tree: KeptTree::None,
                    docker: OwnDocker::Off,
                    run_id: "termloop-test-proxy".into(),
                    environment: ProjectRunEnvironment {
                        image: "alpine".into(),
                        memory_mb: 1_024,
                        cpus: 1,
                        command_timeout_seconds: 60,
                        total_seconds: 300,
                        workspace_storage: Some(RunWorkspaceStorage::Memory),
                        allowed_hosts: Some(vec![
                            "dl-cdn.alpinelinux.org".into(),
                            "*.example.org".into(),
                        ]),
                        ..listed()
                    },
                    source: folders.source(),
                    git: None,
                    cache: RunCacheMount::None,
                })
                .unwrap()
                .container,
        )
    };
    let run = start();
    let output = |command: &str| {
        let output = run.0.run_command(command, None, CommandUser::Own).unwrap();
        (output.exit_code, output.output)
    };
    let connect = |host: &str| {
        output(&format!(
            "printf 'CONNECT {host} HTTP/1.1\\r\\nHost: {host}\\r\\n\\r\\n' | nc -w 5 termloop-proxy 3128 | head -1"
        ))
        .1
    };
    let (code, text) = output("wget -T 20 -qO- http://dl-cdn.alpinelinux.org/alpine/ | head -5");
    assert_eq!(code, Some(0));
    assert!(text.contains("alpine"), "{text}");
    assert!(connect("dl-cdn.alpinelinux.org:443").contains(" 200 "));
    assert!(connect("www.example.org:443").contains(" 200 "));
    // Not on the list, the apex of a wildcard, look-alikes, another port,
    // and addresses instead of names.
    for refused in [
        "example.com:443",
        "example.org:443",
        "dl-cdn.alpinelinux.org.example.com:443",
        "xdl-cdn.alpinelinux.org:443",
        "dl-cdn.alpinelinux.org:22",
        "1.1.1.1:443",
        "127.0.0.1:443",
        "169.254.169.254:80",
        "host.docker.internal:80",
    ] {
        let answer = connect(refused);
        assert!(answer.contains(" 403 "), "{refused}: {answer}");
    }
    assert!(
        output("wget -T 10 -qO- http://example.com/ 2>&1")
            .1
            .contains("403")
    );
    // Without the proxy there is no way out, not even for a name.
    for direct in [
        "nc -w 5 -z 1.1.1.1 443",
        "nc -w 5 -z host.docker.internal 80",
        "nslookup -timeout=5 dl-cdn.alpinelinux.org",
        "env -u http_proxy -u HTTP_PROXY wget -T 5 -qO- http://dl-cdn.alpinelinux.org/",
    ] {
        assert_ne!(output(direct).0, Some(0), "{direct}");
    }
    assert_eq!(output("ip route | grep -c default").1.trim(), "0");

    let parts = |kind: &[&str]| {
        runtime
            .listed(kind, &server_id(&folders), LABEL_RUN)
            .unwrap()
            .len()
    };
    let networks = ["network", "ls", "--format", "{{.Name}}"];
    let containers = ["ps", "--all", "--quiet", "--no-trunc"];
    assert_eq!((parts(&containers), parts(&networks)), (2, 1));
    drop(run);
    assert_eq!((parts(&containers), parts(&networks)), (0, 0));
    // What a stopped daemon leaves, the next one removes.
    let orphan = start();
    assert_eq!((parts(&containers), parts(&networks)), (2, 1));
    assert!(real_runtime(&folders).sweep_orphans());
    assert_eq!((parts(&containers), parts(&networks)), (0, 0));
    drop(orphan);
}
