use std::net::{IpAddr, Ipv4Addr};

use super::super::proxy::{proxy_name, public_squid_configuration};
use super::super::public_only::{
    CLOUD_ADDRESSES, NOT_PUBLIC_IPV4, NOT_PUBLIC_IPV6, refused_ranges,
};
use super::*;

fn open_to_all() -> ProjectRunEnvironment {
    ProjectRunEnvironment {
        network: RunNetwork::Internet,
        ..environment()
    }
}

/// `docker` with a proxy image, where the guard answers `closes`.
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

#[test]
fn the_kernel_is_told_before_the_run_exists_and_only_by_its_guard() {
    let folders = Folders::new();
    let cli = engine("29.1.0", exited(0, "closed\n"));
    let container = started(&folders, open_to_all(), cli.clone());
    let runs = cli.calls_of("run");
    let [proxy, guard, run] = runs.as_slice() else {
        panic!("{runs:?}");
    };
    // What the guard may, and where.
    let network = guard.iter().position(|part| part == "--network").unwrap();
    assert_eq!(
        guard[network + 1],
        format!("container:{}", proxy_name(&container.name))
    );
    for part in [
        "--rm",
        "--pull=never",
        "--cap-drop=ALL",
        "--security-opt=no-new-privileges",
        "--read-only",
    ] {
        assert!(guard.iter().any(|argument| argument == part), "{part}");
    }
    let capabilities = |call: &[String]| {
        call.iter()
            .filter_map(|argument| argument.strip_prefix("--cap-add="))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(capabilities(guard), ["NET_ADMIN"]);
    assert_eq!(capabilities(proxy), [""; 0]);
    // Every range, and this computer's own addresses, public ones too.
    let ranges = refused_ranges().unwrap();
    assert!(guard.ends_with(&ranges));
    for own in termloop_platform::host_ipv4_addresses().unwrap() {
        assert!(ranges.contains(&format!("{own}/32")));
    }

    // The run: root can install there, and nothing else is loosened.
    assert_eq!(
        capabilities(run),
        ["CHOWN", "DAC_OVERRIDE", "FOWNER", "SETGID", "SETUID"]
    );
    assert!(run.iter().any(|part| part == "--cap-drop=ALL"));
    assert!(
        run.iter()
            .any(|part| part == "--security-opt=no-new-privileges")
    );
    assert!(!run.iter().any(|part| part == "--read-only"));
    assert!(!run.iter().any(|part| part.contains("privileged=")
        || part == "--privileged"
        || part.contains("docker.sock")));
    let user = run.iter().position(|part| part == "--user").unwrap();
    assert_ne!(run[user + 1], "0:0");
    let network = run.iter().position(|part| part == "--network").unwrap();
    assert_eq!(run[network + 1], format!("{}-network", container.name));
    assert!(
        run.iter()
            .any(|part| part.starts_with("JAVA_TOOL_OPTIONS="))
    );
}

#[test]
fn without_its_guard_no_run_starts() {
    for closes in [
        failed("netlink: Operation not permitted"),
        // It ended well but did not say that all was closed.
        exited(0, ""),
        timed_out(""),
        None,
    ] {
        let folders = Folders::new();
        let cli = engine("29.1.0", closes);
        let outcome = runtime(&folders, cli.clone()).start(&request(&folders, open_to_all()));
        assert_eq!(outcome.unwrap_err(), RunContainerFailure::ProxyFailed);
        assert_eq!(cli.calls_of("run").len(), 2, "the proxy and its guard");
    }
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

/// Connects from the proxy's own network, past its configuration: what a name
/// that changed its address in between, or a redirect, would come down to.
const CONNECT: &str = r#"use IO::Socket::INET; my $s = IO::Socket::INET->new(PeerAddr => $ARGV[0], PeerPort => $ARGV[1], Timeout => 5); print $s ? "connected" : "refused""#;

#[test]
#[ignore = "needs a Docker engine with a Debian and the proxy image, and the internet"]
fn a_real_engine_reaches_public_addresses_only_and_installs_programs() {
    let folders = Folders::new();
    let runtime = real_runtime(&folders);
    let mut environment = open_to_all();
    environment.image =
        std::env::var("TERMLOOP_TEST_DEBIAN_IMAGE").unwrap_or_else(|_| "debian:13".into());
    environment.workspace_storage = Some(termloop_domain::RunWorkspaceStorage::Disk);
    struct Removed(Arc<RunContainer>);
    impl Drop for Removed {
        fn drop(&mut self) {
            assert!(self.0.remove());
        }
    }
    let started = Removed(
        runtime
            .start(&request(&folders, environment))
            .unwrap()
            .container,
    );
    let container = &started.0;
    let run = |command: &str, user| {
        let output = container.run_command(command, Some(240), user).unwrap();
        (output.exit_code, output.output)
    };
    let own = |command: &str| run(command, CommandUser::Own);
    assert_eq!(own("apt-get install -y curl").0, Some(100));
    let (code, output) = run(
        "apt-get update && apt-get install -y --no-install-recommends curl ca-certificates cron",
        CommandUser::Root,
    );
    assert_eq!(code, Some(0), "{output}");

    let status = |address: &str| {
        own(&format!(
            "curl --noproxy '' -sS -L -g -m 20 -o /dev/null -w '%{{http_code}}' '{address}'"
        ))
    };
    assert_eq!(status("https://deb.debian.org/").1, "200");
    for address in [
        "http://127.0.0.1/",
        "http://10.0.0.1/",
        "http://172.17.0.1/",
        "http://192.168.65.254/",
        "http://169.254.169.254/latest/meta-data/",
        "http://100.100.100.200/",
        // The same numbers, written oddly.
        "http://0x7f.1/",
        "http://2852039166/",
        "http://[::1]/",
        "http://[fd00:ec2::254]/",
        "http://[::ffff:169.254.169.254]/",
    ] {
        let (_, answer) = status(address);
        assert!(answer.contains("403"), "{address}: {answer}");
    }
    // Around the proxy there is nothing at all.
    assert_ne!(
        own("curl --noproxy '*' -sS -m 5 https://1.1.1.1/").0,
        Some(0)
    );

    let connect = |address: &str, port: &str| {
        let proxy = proxy_name(&container.name);
        let arguments = ["exec", "--", &proxy, "perl", "-e", CONNECT, address, port];
        let answer = runtime.call(&arguments, Duration::from_secs(20)).unwrap();
        String::from_utf8(answer.stdout).unwrap()
    };
    assert_eq!(connect("1.1.1.1", "443"), "connected");
    let mut refused = [
        "10.0.0.1",
        "172.17.0.1",
        "192.168.65.254",
        "169.254.169.254",
        "100.100.100.200",
        "host.docker.internal",
    ]
    .map(str::to_owned)
    .to_vec();
    refused.extend(
        termloop_platform::host_ipv4_addresses()
            .unwrap()
            .iter()
            .map(Ipv4Addr::to_string),
    );
    for address in refused {
        for port in ["80", "443", "22"] {
            assert_eq!(connect(&address, port), "refused", "{address}:{port}");
        }
    }
    // Root there is root of the container only.
    for command in [
        "mount -t tmpfs none /mnt",
        "mknod /tmp/disk b 8 0",
        "chroot / true",
    ] {
        assert_ne!(run(command, CommandUser::Root).0, Some(0), "{command}");
    }
}
