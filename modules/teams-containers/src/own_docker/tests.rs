use super::super::image_build::ImagePlan;
use super::super::tests::{
    FakeCli, Folders, environment, exited, real_image, real_runtime, request, runtime,
};
use super::super::{CommandUser, PreparedRun};
use super::*;
use termloop_domain::ProjectRunEnvironment;

fn asking(folders: &Folders, docker: OwnDocker) -> RunContainerRequest {
    RunContainerRequest {
        docker,
        ..request(
            folders,
            ProjectRunEnvironment {
                network: RunNetwork::Internet,
                memory_mb: 2_048,
                ..environment()
            },
        )
    }
}

/// An engine that does it all. `memory` is what a look at either container's
/// memory says, `ended` what the engine says of one that is gone.
fn engine(memory: &'static str, ended: &'static str) -> Arc<FakeCli> {
    FakeCli::new(move |call| {
        let all = call.join(" ");
        match call[0].as_str() {
            "version" => exited(0, "28.1.0"),
            "run" if all.contains("--cap-add=NET_ADMIN") => exited(0, "closed\n"),
            "container" => exited(0, "1024"),
            "exec" if all.contains("du -sk") => {
                let folders = call.iter().skip_while(|part| *part != "termloop").skip(1);
                exited(0, &"1 x\n".repeat(folders.count()))
            }
            "exec" if all.contains("memory.current") => {
                if memory.is_empty() && all.contains(NAME_SUFFIX) {
                    exited(1, "")
                } else {
                    exited(0, if memory.is_empty() { "0 0 0" } else { memory })
                }
            }
            "exec" if all.contains("docker-compose*") => exited(0, "db\n\"web-1\"\n$(evil)\ndb\n"),
            "inspect" if all.contains("State.Running}} {{") => exited(0, ended),
            "inspect" => exited(0, "true"),
            _ => exited(0, ""),
        }
    })
}

fn start(folders: &Folders, cli: &Arc<FakeCli>, docker: OwnDocker) -> PreparedRun {
    runtime(folders, cli.clone())
        .start(&asking(folders, docker))
        .unwrap()
}

/// `docker run`'s whole argument vector: a new right must be decided here.
#[test]
fn the_engine_beside_a_job_has_exactly_these_rights() {
    let folders = Folders::new();
    let request = asking(&folders, OwnDocker::Started);
    let arguments = docker_arguments("server", "run-1", &request, "501:20", 1_024);
    let options = arguments
        .iter()
        .take_while(|argument| *argument != "--")
        .collect::<Vec<_>>();
    let rights = options
        .iter()
        .filter(|argument| {
            ["--cap", "--security", "--device", "--privileged"]
                .iter()
                .any(|sign| argument.starts_with(sign))
        })
        .collect::<Vec<_>>();
    assert_eq!(
        rights,
        [
            &"--cap-drop=ALL",
            &"--cap-add=SETUID",
            &"--cap-add=SETGID",
            &"--security-opt=seccomp=unconfined",
            &"--security-opt=apparmor=unconfined",
            &"--security-opt=systempaths=unconfined",
            &"--device=/dev/net/tun",
        ]
    );
    let all = arguments.join(" ");
    assert!(all.contains("--network container:run-1 "));
    // Only volumes of the run, and nothing of the server.
    assert!(!all.contains("bind") && !all.contains(folders.0.to_str().unwrap()));
    let volumes = arguments
        .iter()
        .zip(&arguments[1..])
        .filter(|(option, _)| *option == "--volume")
        .map(|(_, volume)| volume.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        volumes,
        [
            "run-1-workspace:/workspace:rw,nocopy",
            "run-1-home:/home/termloop:rw,nocopy",
            "run-1-docker-data:/termloop-docker/data:rw,nocopy",
            "run-1-docker-run:/termloop-docker/run:rw,nocopy",
        ]
    );
    let variables = arguments
        .iter()
        .zip(&arguments[1..])
        .filter(|(option, _)| *option == "--env")
        .map(|(_, variable)| variable.split('=').next().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(variables, PROXY_VARIABLES);
}

#[test]
fn the_job_gets_nothing_but_folders_it_can_read() {
    let folders = Folders::new();
    let job = |docker| {
        let cli = engine("0 0 0", "");
        let started = start(&folders, &cli, docker);
        let calls = cli.calls_of("run");
        let job = calls
            .iter()
            .find(|call| call.contains(&"--workdir".into()))
            .unwrap();
        started.container.remove();
        // Its names are random.
        job.iter()
            .map(|part| part.replace(&started.container.name, "job"))
            .collect::<Vec<_>>()
    };
    let without = job(OwnDocker::Off);
    let with = job(OwnDocker::Started);
    let more = with
        .iter()
        .filter(|part| !without.contains(part) && *part != "--volume")
        .map(String::as_str)
        .collect::<Vec<_>>();
    assert_eq!(
        more,
        [
            // Both share these.
            "job-workspace:/workspace:rw,nocopy",
            "job-home:/home/termloop:rw,nocopy",
            "job-docker-data:/termloop-docker/data:ro,nocopy",
            "job-docker-run:/termloop-docker/run:ro,nocopy",
            "type=image,source=docker:29-dind-rootless,image-subpath=usr/local,target=/termloop-docker/tools",
            "DOCKER_HOST=unix:///termloop-docker/run/docker.sock",
            "TESTCONTAINERS_HOST_OVERRIDE=localhost",
            "TESTCONTAINERS_RYUK_DISABLED=true",
        ]
    );
    assert!(!with.iter().any(|part| part.contains("unconfined")));
}

#[test]
fn all_of_it_goes_with_the_run() {
    let folders = Folders::new();
    let cli = engine("0 0 0", "");
    let container = start(&folders, &cli, OwnDocker::Started).container;
    assert!(container.has_docker());
    let name = container.name.clone();
    assert!(container.remove());
    let removed = [cli.calls_of("rm"), cli.calls_of("volume")].concat();
    let is_removed = |part: &str| {
        let part = format!("{name}{part}");
        removed
            .iter()
            .any(|call| call.contains(&"rm".into()) && call.last() == Some(&part))
    };
    for part in ["", "-docker", "-docker-data", "-docker-run", "-workspace"] {
        assert!(is_removed(part), "{part}");
    }
    // Both are this server's by their label, for a later sweep.
    let made = cli.calls_of("run");
    let labelled = format!("{}=check-1", super::super::arguments::LABEL_RUN);
    assert!(made.iter().all(|call| call.contains(&labelled)));
}

#[test]
fn a_run_goes_on_without_one_the_server_cannot_give() {
    let folders = Folders::new();
    // Its image is not there, and a job downloads none.
    let cli = FakeCli::new(|call| match call[0].as_str() {
        "version" => exited(0, "28.1.0"),
        "image" if call.last().unwrap() == OWN_DOCKER_IMAGE => exited(1, ""),
        "run" if call.contains(&"--cap-add=NET_ADMIN".into()) => exited(0, "closed\n"),
        "container" => exited(0, "1024"),
        "exec" if call.join(" ").contains("du -sk") => {
            let folders = call.iter().skip_while(|part| *part != "termloop").skip(1);
            exited(0, &"1 x\n".repeat(folders.count()))
        }
        _ => exited(0, ""),
    });
    let container = start(&folders, &cli, OwnDocker::Started).container;
    assert!(!container.has_docker());
    assert_eq!(container.docker_context(), OwnDockerContext::Unavailable);
    assert!(cli.calls_of("pull").is_empty());
    let calls = cli.calls_of("run");
    assert!(
        !calls
            .iter()
            .any(|call| call.contains(&OWN_DOCKER_IMAGE.into()))
    );

    // Nor where the network is not the proxy's alone.
    for network in [RunNetwork::None, RunNetwork::Open, RunNetwork::AllowList] {
        let mut request = asking(&folders, OwnDocker::Started);
        request.environment.network = network;
        runtime(&folders, engine("0 0 0", ""))
            .plan_docker(&mut request, false)
            .unwrap();
        assert_eq!(request.docker, OwnDocker::Unavailable);
    }
    let mut request = asking(&folders, OwnDocker::ForMembersOnly);
    let cli = engine("0 0 0", "");
    let started = runtime(&folders, cli.clone()).start(&request).unwrap();
    assert_eq!(
        started.container.docker_context(),
        OwnDockerContext::ForMembersOnly
    );
    assert_eq!(cli.calls_of("update").len(), 0);
    request.docker = OwnDocker::Prepared;
    let later = runtime(&folders, cli.clone()).start(&request).unwrap();
    assert!(!later.container.has_docker());
    assert!(later.container.start_docker() && later.container.start_docker());
    let started = cli.calls_of("run").into_iter();
    let started = started.filter(|call| call.contains(&START.into())).count();
    assert_eq!(started, 1);
}

#[test]
fn both_are_never_allowed_more_than_one_job() {
    let folders = Folders::new();
    let cli = engine("1048576000 0 0", "");
    let container = start(&folders, &cli, OwnDocker::Started).container;
    let beside = container.docker.as_ref().unwrap();
    container.share_memory_once(beside);
    let limits = |name: &str| {
        cli.calls_of("update")
            .iter()
            .filter(|call| call.last().unwrap() == name)
            .map(|call| call[2].trim_end_matches('m').parse::<u32>().unwrap())
            .collect::<Vec<_>>()
    };
    let at_start = cli
        .calls_of("run")
        .iter()
        .find(|call| call.contains(&START.into()))
        .and_then(|call| {
            let at = call.iter().position(|part| part == "--memory")? + 1;
            call[at].trim_end_matches('m').parse::<u32>().ok()
        })
        .unwrap();
    let mut jobs = limits(&container.name).into_iter();
    let mut dockers = [at_start].into_iter().chain(limits(&beside.name));
    // Each step lowers one first, and both together stay the whole.
    while let (Some(job), Some(docker)) = (jobs.next(), dockers.next()) {
        assert_eq!(job + docker, 2_048);
    }
    let updates = cli.calls_of("update");
    assert_eq!(updates[0].last(), Some(&container.name));
}

#[test]
fn a_kill_inside_is_told_and_recorded() {
    let folders = Folders::new();
    for (memory, ended, says) in [
        ("1048576 0 2", "", KILLED_INSIDE),
        ("", "false true", GONE_FOR_MEMORY),
        ("", "false false", GONE),
    ] {
        let cli = engine(memory, ended);
        let container = start(&folders, &cli, OwnDocker::Started).container;
        let said = container
            .run_command("npm test", None, CommandUser::Own)
            .unwrap();
        assert!(said.output.starts_with(says), "{}", said.output);
        let again = container
            .run_command("npm test", None, CommandUser::Own)
            .unwrap();
        assert!(!again.output.starts_with('['), "{}", again.output);
        assert_eq!(container.has_docker(), !memory.is_empty());
        let measured = container.runtime.measured("check-1").unwrap();
        assert_eq!(measured.killed_for_memory == Some(true), says != GONE);
    }
}

#[test]
fn only_plain_names_go_around_the_proxy() {
    assert_eq!(
        names_in(b"db\n\"web-1\"\n$(evil)\ndb\n,x\n\n"),
        ["db", "web-1"]
    );
    let configuration: serde_json::Value =
        serde_json::from_str(&configuration(&["db".into()])).unwrap();
    assert_eq!(
        configuration["proxies"]["default"],
        json!({
            "httpProxy": PROXY_URL,
            "httpsProxy": PROXY_URL,
            "noProxy": "localhost,127.0.0.1,::1,host.docker.internal,.internal,db",
        })
    );
    // Nothing of a registry or a login.
    assert_eq!(configuration.as_object().unwrap().len(), 2);
}

/// What each container of a compose project says, reachable by its port.
const COMPOSE: &str = r#"services:
  web:
    image: nginx:alpine
    ports: ["8080:80"]
    volumes: ["./page:/usr/share/nginx/html:ro"]
    healthcheck:
      test: ["CMD", "wget", "-q", "-Y", "off", "-O", "-", "http://127.0.0.1/"]
      interval: 1s
"#;

/// `cargo test -p termloop-teams-containers --lib a_real_engine_gives -- --ignored
/// --nocapture`
#[test]
#[ignore = "needs a Docker engine with alpine, the proxy image, and docker:29-dind-rootless, and the internet"]
fn a_real_engine_gives_a_job_a_docker_that_reaches_nothing_private() {
    struct Removed(Arc<RunContainer>);
    impl Drop for Removed {
        fn drop(&mut self) {
            assert!(self.0.remove());
        }
    }
    let folders = Folders::new();
    std::fs::create_dir(folders.source().join("page")).unwrap();
    std::fs::write(folders.source().join("page/index.html"), "served inside").unwrap();
    std::fs::write(folders.source().join("compose.yaml"), COMPOSE).unwrap();
    let runtime = real_runtime(&folders);
    let mut request = asking(&folders, OwnDocker::Started);
    request.environment.image = real_image();
    request.environment.memory_mb = 1_024;
    request.environment.command_timeout_seconds = 240;
    let began = Instant::now();
    let started = Removed(runtime.start(&request).unwrap().container);
    println!("the job with its Docker started in {:?}", began.elapsed());
    let container = &started.0;
    assert!(container.has_docker());
    let run = |command: &str| {
        let began = Instant::now();
        let ran = container
            .run_command(command, Some(240), CommandUser::Own)
            .unwrap();
        println!("{:?} {command}\n{}", began.elapsed(), ran.output);
        (ran.exit_code, ran.output)
    };
    assert_eq!(
        run("docker ps -aq && docker images -q && docker volume ls -q"),
        (Some(0), String::new())
    );
    let (code, said) = run("docker compose up --wait");
    assert_eq!(code, Some(0), "{said}");
    let (_, said) = run("wget -q -Y off -O - http://localhost:8080/");
    assert_eq!(said.trim(), "served inside");
    let (code, said) = run(
        "docker run --rm -v /workspace:/there alpine sh -c 'apk add --no-cache tini && wget -q -O /dev/null http://example.com/ && echo made > /there/made' && cat made && rm made",
    );
    assert_eq!(
        (code, said.lines().last()),
        (Some(0), Some("made")),
        "{said}"
    );

    // From the widest container there is inside: nothing directly, and
    // through the proxy only what is public.
    let private = [
        "10.0.0.1",
        "172.17.0.1",
        "192.168.65.254",
        "192.168.65.1",
        "169.254.169.254",
        "1.1.1.1",
    ];
    let mut addresses = private.map(str::to_owned).to_vec();
    addresses.extend(
        termloop_platform::host_ipv4_addresses()
            .unwrap()
            .iter()
            .map(ToString::to_string),
    );
    let (_, said) = run(&format!(
        "docker run --rm --network host --cap-add ALL alpine sh -c 'for a in {}; do for p in 22 80 443 53; do nc -z -w 1 $a $p && echo OPEN $a $p; done; done; echo looked'",
        addresses.join(" ")
    ));
    assert_eq!(said.lines().last(), Some("looked"));
    assert!(!said.contains("OPEN"), "{said}");
    let (_, said) = run(&format!(
        "docker run --rm --network host alpine sh -c 'for a in {}; do wget -T 5 -O - http://$a/ 2>&1 | grep -q 403 && echo refused || echo REACHED $a; done'",
        addresses
            .iter()
            .filter(|address| *address != "1.1.1.1")
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" ")
    ));
    assert!(
        said.contains("refused") && !said.contains("REACHED"),
        "{said}"
    );
    // It sees nothing of the server, and none of its engine's containers.
    let (_, said) = run("docker run --rm -v /:/engine alpine ls -a /engine/source /engine/var/run");
    assert!(!said.contains("docker.sock"), "{said}");

    let used = container.used_kb(container.disk.as_ref().unwrap()).unwrap();
    assert!(used > 50 * 1_024, "its images count: {used} KB");
    runtime.sample_runs(None, 0);
    let measured = runtime.measured("check-1").unwrap();
    println!(
        "{used} KB on disk, {} MB of memory",
        measured.memory_peak_mb
    );

    let name = container.name.clone();
    drop(started);
    for list in [
        &["ps", "--all", "--format", "{{.Names}}"][..],
        &["volume", "ls", "--format", "{{.Name}}"],
        &["network", "ls", "--format", "{{.Name}}"],
    ] {
        let left = runtime.call(list, INSPECT_TIMEOUT).unwrap();
        assert!(!String::from_utf8_lossy(&left.stdout).contains(&name));
    }
}

/// `cargo test -p termloop-teams-containers --lib a_real_engine_says -- --ignored
/// --nocapture`
#[test]
#[ignore = "needs a Docker engine with alpine, the proxy image, and docker:29-dind-rootless, and the internet"]
fn a_real_engine_says_when_memory_ended_something_inside() {
    let folders = Folders::new();
    let runtime = real_runtime(&folders);
    let mut request = asking(&folders, OwnDocker::Started);
    request.environment.image = real_image();
    request.environment.memory_mb = 768;
    let container = runtime.start(&request).unwrap().container;
    let run = |command: &str| {
        let ran = container.run_command(command, Some(120), CommandUser::Own);
        println!("{command}\n{ran:?}");
        ran.map(|ran| ran.output).unwrap_or_default()
    };
    // It takes all the memory there is.
    let said = run("docker run --rm alpine tail /dev/zero") + &run("docker ps");
    let measured = runtime.measured("check-1").unwrap();
    assert!(container.remove());
    assert!(said.contains(KILLED_INSIDE) || said.contains(GONE_FOR_MEMORY));
    assert_eq!(measured.killed_for_memory, Some(true));
}

/// `cargo test -p termloop-teams-containers --lib a_real_setup -- --ignored
/// --nocapture`
#[test]
#[ignore = "needs a Docker engine with alpine, the proxy image, and docker:29-dind-rootless, and the internet"]
fn a_real_setup_gets_its_docker_when_it_asks() {
    let folders = Folders::new();
    std::fs::create_dir(folders.source().join("page")).unwrap();
    std::fs::write(folders.source().join("page/index.html"), "served inside").unwrap();
    let runtime = real_runtime(&folders);
    let mut request = asking(&folders, OwnDocker::Prepared);
    request.environment.memory_mb = 1_024;
    let plan = ImagePlan {
        base: real_image(),
        copies: Vec::new(),
        optional: Vec::new(),
        commands: Vec::new(),
        script: None,
        environment: Vec::new(),
        paths: Vec::new(),
    };
    let builder = runtime.open_builder(&plan, &request).unwrap();
    let had_one = builder.has_docker();
    let got_one = builder.start_docker();
    let ran = [CommandUser::Own, CommandUser::Root].map(|user| {
        let command =
            "id -u && docker run --rm -v /workspace/page:/page alpine cat /page/index.html";
        let ran = builder.run_command(command, Some(120), user);
        println!("{ran:?}");
        ran.is_ok_and(|ran| ran.output.contains("served inside"))
    });
    assert!(builder.remove());
    assert!(!had_one && got_one);
    assert_eq!(ran, [true, true]);
}
