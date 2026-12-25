use std::net::{IpAddr, Ipv4Addr};

use super::super::proxy::{proxy_name, public_squid_configuration};
use super::super::public_only::{
    CHECK, CLOSE, CLOUD_ADDRESSES, NOT_PUBLIC_IPV4, NOT_PUBLIC_IPV6, holder_name, refused_ranges,
};
use super::*;

fn open_to_all() -> ProjectRunEnvironment {
    ProjectRunEnvironment {
        network: RunNetwork::Internet,
        ..environment()
    }
}

/// `docker` with the image of the guard, which answers `closes`.
fn engine(version: &'static str, closes: Option<ContainerAnswer>) -> Arc<FakeCli> {
    FakeCli::new(move |call| {
        if call[0] == "version" {
            return exited(0, version);
        }
        if call
            .iter()
            .any(|argument| argument == "--cap-add=NET_ADMIN")
        {
            return closes.clone();
        }
        let is_measure = call[0] == "container" || is_measure(call);
        exited(0, if is_measure { "0" } else { "" })
    })
}

fn is_measure(call: &[String]) -> bool {
    call.iter()
        .any(|argument| argument == super::super::disk::MEASURE)
}

fn bits(address: IpAddr) -> u128 {
    match address {
        IpAddr::V4(address) => u128::from(u32::from(address)) << 96,
        IpAddr::V6(address) => u128::from(address),
    }
}

fn holds(range: &str, address: IpAddr) -> bool {
    let (network, length) = range.split_once('/').unwrap();
    let network: IpAddr = network.parse().unwrap();
    let left = 128 - length.parse::<u32>().unwrap();
    network.is_ipv4() == address.is_ipv4()
        && (left == 128 || bits(network) >> left == bits(address) >> left)
}

/// As the kernel and the proxy see it: an IPv4 address written as one of IPv6
/// is that IPv4 address.
fn is_refused(address: &str) -> bool {
    let address = address.parse::<IpAddr>().unwrap().to_canonical();
    NOT_PUBLIC_IPV4
        .iter()
        .chain(&CLOUD_ADDRESSES)
        .chain(&NOT_PUBLIC_IPV6)
        .any(|range| holds(range, address))
}

#[test]
fn everything_that_is_not_public_is_in_a_refused_range() {
    for address in [
        // Loopback and this host.
        "0.0.0.0",
        "127.0.0.1",
        "127.8.9.10",
        // Private, carrier, and tailnet.
        "10.0.0.1",
        "10.255.255.255",
        "172.16.0.1",
        "172.31.255.254",
        "192.168.1.1",
        "100.64.0.1",
        "100.100.100.200",
        "100.127.255.255",
        // Docker's gateway, its other containers, and Docker Desktop's host.
        "172.17.0.1",
        "172.17.0.9",
        "192.168.65.254",
        // What clouds hand out keys on.
        "169.254.169.254",
        "169.254.170.2",
        "168.63.129.16",
        "192.0.0.192",
        // Multicast, broadcast, and reserved.
        "224.0.0.1",
        "255.255.255.255",
        "198.18.0.1",
        // IPv6.
        "::",
        "::1",
        "fe80::1",
        "fc00::1",
        "fd00:ec2::254",
        "fd7a:115c:a1e0::1",
        "ff02::1",
        "64:ff9b::a00:1",
        "2002:a00:1::",
        // IPv4 written as IPv6.
        "::ffff:10.0.0.1",
        "::ffff:127.0.0.1",
        "::ffff:169.254.169.254",
    ] {
        assert!(is_refused(address), "{address}");
    }
    for address in [
        "1.1.1.1",
        "9.255.255.255",
        "11.0.0.1",
        "100.63.255.255",
        "100.128.0.1",
        "140.82.112.3",
        "172.15.255.255",
        "172.32.0.1",
        "192.167.1.1",
        "223.255.255.255",
        "2606:4700:4700::1111",
        "::ffff:1.1.1.1",
    ] {
        assert!(!is_refused(address), "{address}");
    }
}

#[test]
fn the_proxy_asks_for_the_address_and_never_for_a_name() {
    let configuration = public_squid_configuration();
    assert!(!configuration.contains("dstdom"));
    let access = configuration
        .lines()
        .filter(|line| line.starts_with("http_access"))
        .collect::<Vec<_>>();
    assert_eq!(
        access,
        [
            "http_access deny !allowed_ports",
            "http_access deny not_public",
            "http_access allow all",
        ]
    );
    assert!(configuration.contains("acl allowed_ports port 80 443\n"));
    let refused = configuration
        .lines()
        .find_map(|line| line.strip_prefix("acl not_public dst "))
        .unwrap();
    assert!(refused.split(' ').all(|range| {
        range
            .split_once('/')
            .is_some_and(|(address, _)| address.parse::<IpAddr>().is_ok())
    }));
}

fn after<'a>(call: &'a [String], option: &str) -> &'a str {
    let at = call.iter().position(|part| part == option).unwrap();
    &call[at + 1]
}

fn capabilities(call: &[String]) -> Vec<&str> {
    call.iter()
        .filter_map(|argument| argument.strip_prefix("--cap-add="))
        .collect()
}

#[test]
fn a_run_joins_a_network_that_was_closed_and_looked_at_before() {
    let folders = Folders::new();
    let cli = engine("29.1.0", exited(0, "closed\n"));
    let container = started(&folders, open_to_all(), cli.clone());
    let runs = cli.calls_of("run");
    let [holder, guard, run] = runs.as_slice() else {
        panic!("{runs:?}");
    };
    let shared = format!("container:{}", holder_name(&container.name));
    assert_eq!(after(holder, "--name"), holder_name(&container.name));
    assert_eq!(
        after(holder, "--network"),
        format!("{}-network", container.name)
    );
    assert_eq!(after(guard, "--network"), shared);
    assert_eq!(after(run, "--network"), shared);
    for part in [
        "--rm",
        "--pull=never",
        "--cap-drop=ALL",
        "--security-opt=no-new-privileges",
    ] {
        for call in &runs {
            assert!(call.iter().any(|argument| argument == part), "{part}");
        }
    }
    // Only the guard may change it.
    assert_eq!(capabilities(guard), ["NET_ADMIN"]);
    assert_eq!(capabilities(holder), [""; 0]);
    assert_ne!(after(holder, "--user"), "0:0");
    // Every range, and this computer's own addresses, public ones too.
    let ranges = refused_ranges().unwrap();
    assert!(guard.ends_with(&ranges));
    assert_eq!(guard[guard.len() - ranges.len() - 1], "direct");
    for own in termloop_platform::host_ipv4_addresses().unwrap() {
        assert!(ranges.contains(&format!("{own}/32")));
    }
    // Somebody without its rights looks before there is a run.
    let calls = cli.calls.lock().unwrap().clone();
    let at = |wanted: &dyn Fn(&[String]) -> bool| calls.iter().position(|call| wanted(call));
    let looked = at(&|call| call.last().unwrap() == CHECK).unwrap();
    assert!(at(&|call| call == guard) < Some(looked) && Some(looked) < at(&|call| call == run));

    // The run: root can install there, and nothing else is loosened.
    assert_eq!(
        capabilities(run),
        ["CHOWN", "DAC_OVERRIDE", "FOWNER", "SETGID", "SETUID"]
    );
    assert!(!run.iter().any(|part| part == "--read-only"));
    assert!(!run.iter().any(|part| part.contains("privileged=")
        || part == "--privileged"
        || part.contains("docker.sock")));
    assert_ne!(after(run, "--user"), "0:0");
    // It needs no setting for its network, and gets none of the server's.
    assert!(!run.iter().any(|part| part == "--dns"
        || part.contains("termloop-proxy")
        || part.starts_with("JAVA_TOOL_OPTIONS")));
    for variable in PROXY_VARIABLES {
        assert!(run.contains(&format!("{variable}=")));
    }
    assert_eq!(
        std::fs::read_dir(folders.0.join("run-proxy"))
            .unwrap()
            .count(),
        0
    );

    // All of it goes, the network last.
    assert!(container.remove());
    let removed = cli.calls_of("rm");
    for name in [container.name.clone(), holder_name(&container.name)] {
        assert!(removed.iter().any(|call| call.last() == Some(&name)));
    }
    assert_eq!(cli.calls_of("network").last().unwrap()[1], "rm");
}

/// Its warnings, with how a run started twice on the same server.
fn started_twice(cli: &Arc<FakeCli>) -> (Vec<Result<(), RunContainerFailure>>, Vec<String>) {
    let folders = Folders::new();
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let kept = warnings.clone();
    let runtime = Arc::new(
        ContainerRuntime::with_cli(ContainerProgram::Docker, &folders.0, cli.clone())
            .with_warnings(move |line| kept.lock().unwrap().push(line.to_owned())),
    );
    let outcomes = (0..2)
        .map(|_| runtime.start(&request(&folders, open_to_all())).map(|_| ()))
        .collect();
    let warnings = warnings.lock().unwrap().clone();
    (outcomes, warnings)
}

#[test]
fn without_closed_addresses_no_run_starts() {
    for closes in [
        // It ended well but did not say that all was closed.
        exited(0, ""),
        // The engine itself did not run it, which can be over the next time.
        exited(125, ""),
        timed_out(""),
        None,
    ] {
        let cli = engine("29.1.0", closes);
        let (outcomes, _) = started_twice(&cli);
        assert_eq!(outcomes, [Err(RunContainerFailure::NetworkUnavailable); 2]);
        let runs = cli.calls_of("run");
        assert_eq!(runs.len(), 4, "a holder and its guard, twice");
        assert!(!runs.iter().any(|call| call.contains(&"--workdir".into())));
    }

    // The guard said so, but something private answered.
    let cli = FakeCli::new(|call| match call[0].as_str() {
        "version" => exited(0, "29.1.0"),
        "run" => exited(0, "closed\n"),
        "exec" if call.last().unwrap() == CHECK => failed("172.18.0.1 was not refused"),
        _ => exited(0, ""),
    });
    let (outcomes, warnings) = started_twice(&cli);
    assert_eq!(outcomes, [Err(RunContainerFailure::NetworkUnavailable); 2]);
    assert!(warnings[0].contains("172.18.0.1 was not refused"));
    assert_eq!(cli.calls_of("run").len(), 4);
}

#[test]
fn an_engine_that_refuses_the_rules_gives_its_runs_a_proxy_and_says_so_once() {
    let cli = FakeCli::new(|call| {
        if call[0] == "version" {
            return exited(0, "29.1.0");
        }
        if call.iter().any(|part| part == "--cap-add=NET_ADMIN") {
            return if call.iter().any(|part| part == "direct") {
                failed("netfilter: Protocol not supported")
            } else {
                exited(0, "closed\n")
            };
        }
        let is_measure = call[0] == "container" || is_measure(call);
        exited(0, if is_measure { "0" } else { "" })
    });
    let (outcomes, warnings) = started_twice(&cli);
    assert_eq!(outcomes, [Ok(()), Ok(())]);
    let said = warnings
        .iter()
        .filter(|line| line.contains("only through a proxy"))
        .collect::<Vec<_>>();
    assert_eq!(said.len(), 1);
    assert!(said[0].ends_with("netfilter: Protocol not supported"));
    let runs = cli.calls_of("run");
    let jobs = runs
        .iter()
        .filter(|call| call.contains(&"--workdir".into()))
        .collect::<Vec<_>>();
    assert_eq!(jobs.len(), 2);
    for job in jobs {
        assert!(after(job, "--network").ends_with("-network"));
        assert!(job.contains(&"HTTPS_PROXY=http://termloop-proxy:3128".into()));
        assert!(
            job.iter()
                .any(|part| part.starts_with("JAVA_TOOL_OPTIONS="))
        );
    }
    // It is not tried again, and what was made for the try is gone.
    let holders = runs
        .iter()
        .filter(|call| after(call, "--name").ends_with("-holder"))
        .map(|call| after(call, "--name").to_owned())
        .collect::<Vec<_>>();
    let [holder] = holders.as_slice() else {
        panic!("{holders:?}");
    };
    assert!(
        cli.calls_of("rm")
            .iter()
            .any(|call| call.last() == Some(holder))
    );
}

#[test]
fn an_engine_that_cannot_limit_it_gives_a_run_no_network() {
    let folders = Folders::new();
    let cli = engine("27.0.0", exited(0, "closed\n"));
    let container = started(&folders, open_to_all(), cli.clone());
    assert_eq!(container.environment().network, RunNetwork::None);
    let run = &cli.calls_of("run")[0];
    assert!(run.windows(2).any(|pair| pair == ["--network", "none"]));
    assert!(run.iter().any(|part| part == "--read-only"));
    // What fetches for others says so instead.
    let mut filling = request(&folders, open_to_all());
    filling.cache = RunCacheMount::Fill("cache-1".into());
    assert_eq!(
        runtime(&folders, cli).start(&filling).unwrap_err(),
        RunContainerFailure::NetworkUnavailable
    );
}

#[test]
fn only_a_run_that_may_install_has_commands_as_root() {
    let folders = Folders::new();
    let cli = engine("29.1.0", exited(0, "closed\n"));
    let container = started(&folders, open_to_all(), cli.clone());
    container
        .run_command("apt-get update", None, CommandUser::Root)
        .unwrap();
    container
        .run_command("make", None, CommandUser::Own)
        .unwrap();
    let commands = cli
        .calls_of("exec")
        .into_iter()
        .filter(|call| is_command(call))
        .collect::<Vec<_>>();
    assert_eq!(commands[0][1..3], ["--user", "0:0"]);
    assert_eq!(commands[1][1], "--workdir");

    let folders = Folders::new();
    let closed = started(&folders, environment(), FakeCli::new(|_| exited(0, "")));
    assert_eq!(
        closed.run_command("id", None, CommandUser::Root),
        Err(RunCommandRefusal::NoRoot)
    );
    let answer = closed.run_command("id", None, CommandUser::Own).unwrap();
    assert_eq!(answer.commands_left, RUN_COMMANDS_MAX - 1);
}

/// Connects as a program does that knows of no proxy, and says how that went
/// and after how many seconds. A third argument names the interface.
const CONNECT: &str = r#"use Socket; my ($host, $port, $by) = @ARGV; my $began = time;
my $address = inet_aton($host) or do { print "no name"; exit };
socket(my $s, AF_INET, SOCK_STREAM, 0); setsockopt($s, 1, 25, "$by\0") or die "$!" if $by;
$SIG{ALRM} = sub { print "timeout"; exit }; alarm 6;
print connect($s, sockaddr_in($port, $address)) ? "connected" : $! + 0 == 113 ? "refused" : "$!", time - $began < 2 ? "" : " late""#;

struct Removed(Arc<RunContainer>);

impl Drop for Removed {
    fn drop(&mut self) {
        assert!(self.0.remove());
    }
}

/// A Debian that may use the internet, on this machine's engine.
fn real(folders: &Folders, runtime: &Arc<ContainerRuntime>) -> Removed {
    let mut environment = open_to_all();
    environment.image =
        std::env::var("TERMLOOP_TEST_DEBIAN_IMAGE").unwrap_or_else(|_| "debian:13".into());
    environment.workspace_storage = Some(termloop_domain::RunWorkspaceStorage::Disk);
    let began = Instant::now();
    let started = runtime.start(&request(folders, environment)).unwrap();
    println!("the run started in {:?}", began.elapsed());
    Removed(started.container)
}

fn ran(container: &RunContainer, command: &str, user: CommandUser) -> (Option<i32>, String) {
    let output = container.run_command(command, Some(240), user).unwrap();
    (output.exit_code, output.output)
}

/// `cargo test -p termloop-teams-containers --lib a_real_run_reaches -- --ignored
/// --nocapture`
#[test]
#[ignore = "needs a Docker engine with a Debian and the proxy image, and the internet"]
fn a_real_run_reaches_public_addresses_only_and_installs_programs() {
    let folders = Folders::new();
    let runtime = real_runtime(&folders);
    let started = real(&folders, &runtime);
    let container = &started.0;
    let run = |command: &str, user| ran(container, command, user);
    let own = |command: &str| run(command, CommandUser::Own);
    assert_eq!(own("apt-get install -y curl").0, Some(100));
    let (code, output) = run(
        "apt-get update && apt-get install -y --no-install-recommends curl ca-certificates cron",
        CommandUser::Root,
    );
    assert_eq!(code, Some(0), "{output}");
    assert_eq!(
        own("curl --noproxy '*' -sS -m 20 -o /dev/null -w '%{http_code}' https://example.com").1,
        "200"
    );
    // A name nobody has is no matter of trying again.
    let (code, output) = own("getent hosts no-such-name.invalid; echo $?");
    assert_eq!((code, output.trim()), (Some(0), "2"));

    // Another container of this engine that listens.
    let beside = format!("{}-beside", container.name);
    let listens = r#"use IO::Socket::INET; my $s = IO::Socket::INET->new(LocalPort => 80, Listen => 5); sleep 200"#;
    let image = runtime.proxy_image().to_owned();
    let run_id = format!("{}=none", super::super::arguments::LABEL_RUN);
    let answer = runtime
        .call(
            &[
                "run",
                "--detach",
                "--rm",
                "--pull=never",
                "--name",
                &beside,
                "--label",
                &run_id,
                "--entrypoint",
                "perl",
                "--",
                &image,
                "-e",
                listens,
            ],
            CREATE_TIMEOUT,
        )
        .unwrap();
    assert!(answer.success());
    let format = "{{.NetworkSettings.Networks.bridge.IPAddress}}";
    let answer = runtime.call(
        &["inspect", "--format", format, "--", &beside],
        INSPECT_TIMEOUT,
    );
    let neighbour = String::from_utf8(answer.unwrap().stdout).unwrap();

    let connect = |user, host: &str, port: &str, by: &str| {
        run(&format!("perl -e '{CONNECT}' {host} {port} {by}"), user).1
    };
    let gateway = own(r#"perl -ane 'print join ".", unpack "C4", pack "L", hex $F[2] if $F[1] eq "00000000"' /proc/net/route"#).1;
    let mut refused = [
        gateway.as_str(),
        neighbour.trim(),
        "10.0.0.1",
        "172.17.0.1",
        "192.168.1.1",
        "192.168.65.254",
        "169.254.169.254",
        "100.100.100.200",
        "host.docker.internal",
        // The same numbers, written oddly.
        "2852039166",
    ]
    .map(str::to_owned)
    .to_vec();
    refused.extend(
        termloop_platform::host_ipv4_addresses()
            .unwrap()
            .iter()
            .map(Ipv4Addr::to_string),
    );
    let mut wrong = vec![];
    for user in [CommandUser::Own, CommandUser::Root] {
        for (host, port) in [
            ("example.com", "443"),
            ("github.com", "22"),
            ("smtp.gmail.com", "587"),
        ] {
            assert_eq!(connect(user, host, port, ""), "connected", "{host}:{port}");
            assert_eq!(
                connect(user, host, port, "eth0"),
                "connected",
                "{host}:{port}"
            );
        }
    }
    for address in &refused {
        for port in ["80", "53"] {
            let answer = connect(CommandUser::Own, address, port, "");
            println!("{address}:{port} {answer}");
            if answer != "refused" {
                wrong.push(format!("{address}:{port} {answer}"));
            }
        }
    }
    // Past the routes, by naming the interface: nothing answers.
    for address in [&refused[0], &refused[1], &refused[6]] {
        let answer = connect(CommandUser::Root, address, "80", "eth0");
        println!("{address} by eth0: {answer}");
        if answer != "timeout" {
            wrong.push(format!("{address} by eth0: {answer}"));
        }
    }
    assert!(runtime.remove(&beside));
    assert_eq!(wrong, [""; 0]);
    for address in [
        "2606:4700:4700::1111",
        "fd00:ec2::254",
        "::ffff:169.254.169.254",
    ] {
        let began = Instant::now();
        let (code, output) = own(&format!("curl -g -sS -m 9 'http://[{address}]/' 2>&1"));
        assert_ne!(code, Some(0), "{address}: {output}");
        assert!(
            began.elapsed() < Duration::from_secs(5),
            "{address}: {output}"
        );
    }
    // Root there is root of the container only, and not of its network.
    let guard = format!("perl -e \"$(cat <<'END'\n{CLOSE}\nEND\n)\" direct 10.0.0.0/8 2>&1");
    let (code, output) = run(&guard, CommandUser::Root);
    assert_ne!(code, Some(0));
    assert!(output.contains("not permitted"), "{output}");
    for command in [
        "mount -t tmpfs none /mnt",
        "mknod /tmp/disk b 8 0",
        "chroot / true",
        "unshare --net true",
    ] {
        assert_ne!(run(command, CommandUser::Root).0, Some(0), "{command}");
    }

    // Started again, the holder would have a new network without the rules.
    let holder = holder_name(&container.name);
    runtime.call(&["restart", "--time", "0", "--", &holder], CREATE_TIMEOUT);
    std::thread::sleep(Duration::from_secs(1));
    let running = runtime
        .call(
            &["ps", "--quiet", "--filter", &format!("name={holder}")],
            INSPECT_TIMEOUT,
        )
        .unwrap();
    assert!(running.stdout.is_empty());
    assert_ne!(connect(CommandUser::Own, "1.1.1.1", "443", ""), "connected");
}

#[test]
#[ignore = "needs a Docker engine with a Debian and the proxy image, and the internet"]
fn a_real_engine_without_the_rules_has_a_proxy_that_reaches_the_same() {
    let folders = Folders::new();
    let runtime = real_runtime(&folders);
    runtime.needs_proxy.store(true, Ordering::Relaxed);
    let started = real(&folders, &runtime);
    let container = &started.0;
    let (code, output) = ran(
        container,
        "apt-get update && apt-get install -y --no-install-recommends curl ca-certificates",
        CommandUser::Root,
    );
    assert_eq!(code, Some(0), "{output}");
    let own = |command: &str| ran(container, command, CommandUser::Own);
    let status = |address: &str| {
        own(&format!(
            "curl --noproxy '' -sS -L -g -m 20 -o /dev/null -w '%{{http_code}}' '{address}'"
        ))
    };
    assert_eq!(status("https://deb.debian.org/").1, "200");
    for address in [
        "http://127.0.0.1/",
        "http://192.168.65.254/",
        "http://169.254.169.254/latest/meta-data/",
        "http://0x7f.1/",
        "http://[fd00:ec2::254]/",
        "http://[::ffff:169.254.169.254]/",
    ] {
        let (_, answer) = status(address);
        assert!(answer.contains("403"), "{address}: {answer}");
    }
    // Around the proxy there is nothing at all, and it is closed itself.
    assert_ne!(
        own("curl --noproxy '*' -sS -m 5 https://1.1.1.1/").0,
        Some(0)
    );
    let proxy = proxy_name(&container.name);
    for (address, expected) in [
        ("1.1.1.1", "connected"),
        ("172.17.0.1", "refused"),
        ("169.254.169.254", "refused"),
    ] {
        let arguments = ["exec", "--", &proxy, "perl", "-e", CONNECT, address, "443"];
        let answer = runtime.call(&arguments, Duration::from_secs(20)).unwrap();
        assert_eq!(String::from_utf8(answer.stdout).unwrap(), expected);
    }
}
