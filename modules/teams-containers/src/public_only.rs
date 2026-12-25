//! What a run that may use the internet is refused: everything that is not a
//! public address. The kernel refuses these in the run's own network, before
//! the run exists. So it is the address really connected to that counts,
//! whatever a name resolved to, however a number was written, and wherever a
//! redirect points.
//!
//! That network belongs to a small container that only holds it, and the run
//! joins it with no right to change it. An engine that cannot have the rules
//! there gives its runs a proxy instead, for whose network they are the same.

use std::sync::atomic::Ordering;

use super::arguments::{FALLBACK_USER, labels, lifetime};
use super::proxy::{network_name, proxy_name};
use super::{
    ANSWER_MAX_BYTES, CREATE_TIMEOUT, ContainerAnswer, ContainerRuntime, INSPECT_TIMEOUT,
    RunContainerFailure, RunContainerRequest,
};

/// IPv4 ranges that are not public, from IANA's special-purpose registry:
/// private and carrier networks, loopback, link-local with the metadata
/// services of clouds, multicast, and what is reserved.
pub(super) const NOT_PUBLIC_IPV4: [&str; 15] = [
    "0.0.0.0/8",
    "10.0.0.0/8",
    "100.64.0.0/10",
    "127.0.0.0/8",
    "169.254.0.0/16",
    "172.16.0.0/12",
    "192.0.0.0/24",
    "192.0.2.0/24",
    "192.88.99.0/24",
    "192.168.0.0/16",
    "198.18.0.0/15",
    "198.51.100.0/24",
    "203.0.113.0/24",
    "224.0.0.0/4",
    "240.0.0.0/4",
];

/// Public addresses that belong to a cloud's own metadata or platform.
pub(super) const CLOUD_ADDRESSES: [&str; 1] = ["168.63.129.16/32"];

/// The same for IPv6, for the proxy to refuse by itself. The kernel refuses
/// all of IPv6 there. An IPv4 address written as one of IPv6 counts as IPv4.
pub(super) const NOT_PUBLIC_IPV6: [&str; 14] = [
    "::/128",
    "::1/128",
    "64:ff9b::/96",
    "64:ff9b:1::/48",
    "100::/64",
    "2001::/23",
    "2001:db8::/32",
    "2002::/16",
    "3fff::/20",
    "5f00::/16",
    "fc00::/7",
    "fe80::/10",
    "fec0::/10",
    "ff00::/8",
];

/// The guard's program, for the Perl every proxy image has.
pub(super) const CLOSE: &str = include_str!("close.pl");
const CLOSED: &[u8] = b"closed";
/// Whether it did, asked from inside with no more rights than a run has.
pub(super) const CHECK: &str = include_str!("check.pl");
/// Holds the network for `$ARGV[0]` seconds, once: started again it would hold
/// a new one without the rules.
const HOLD: &str = r#"my $held = "/tmp/termloop-held"; -e $held and exit 1; open my $mark, ">", $held or exit 1; close $mark; sleep $ARGV[0]"#;
/// What the container program ends with when it could not run a container.
const ENGINE_CODES: std::ops::RangeInclusive<i32> = 125..=127;

/// How a run gets out, with the image of what limits it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WayOut<'a> {
    /// As the engine has it: not at all, or its plain bridge.
    Engine,
    /// Only by its proxy.
    Proxy(&'a str),
    /// By itself, to every public address.
    Direct(&'a str),
}

pub(super) fn holder_name(name: &str) -> String {
    format!("{name}-holder")
}

pub(super) fn guard_name(name: &str) -> String {
    format!("{name}-guard")
}

/// Every range the kernel is told to refuse, the server's own addresses
/// included: one of them may be public. `None` when those are not known.
pub(super) fn refused_ranges() -> Option<Vec<String>> {
    let own = termloop_platform::host_ipv4_addresses()?;
    Some(
        NOT_PUBLIC_IPV4
            .iter()
            .chain(&CLOUD_ADDRESSES)
            .map(|range| (*range).to_owned())
            .chain(own.iter().map(|address| format!("{address}/32")))
            .collect(),
    )
}

/// The network of a run that gets out by itself. No other container is on it.
fn network_arguments(server_id: &str, name: &str, request: &RunContainerRequest) -> Vec<String> {
    let mut arguments = vec!["network".to_owned(), "create".into()];
    arguments.extend(labels(server_id, request));
    arguments.extend(["--".into(), network_name(name)]);
    arguments
}

/// The container that holds it. It has no right to change it either. `hosts`
/// are names that everything in the network finds at the address given.
fn holder_arguments(
    server_id: &str,
    name: &str,
    request: &RunContainerRequest,
    hosts: &[(String, String)],
    image: &str,
) -> Vec<String> {
    let mut arguments = [
        "run",
        "--detach",
        "--rm",
        "--pull=never",
        "--name",
        &holder_name(name),
    ]
    .map(str::to_owned)
    .to_vec();
    arguments.extend(labels(server_id, request));
    arguments.extend(["--network".into(), network_name(name)]);
    for (host, address) in hosts {
        arguments.extend(["--add-host".into(), format!("{host}:{address}")]);
    }
    arguments.extend(
        [
            "--user",
            &format!("{FALLBACK_USER}:{FALLBACK_USER}"),
            "--cap-drop=ALL",
            "--security-opt=no-new-privileges",
            "--pids-limit",
            "16",
            "--memory",
            "32m",
            "--memory-swap",
            "32m",
            "--no-healthcheck",
            "--entrypoint",
            "perl",
            "--",
            image,
            "-e",
            HOLD,
            "--",
            &lifetime(request).as_secs().to_string(),
        ]
        .map(str::to_owned),
    );
    arguments
}

/// The short container that closes them, in the run's network or its proxy's
/// and with nothing else. Only it has the right to change that network; the
/// proxy, the holder, and the run do not.
fn guard_arguments(
    server_id: &str,
    name: &str,
    request: &RunContainerRequest,
    is_direct: bool,
    image: &str,
    ranges: &[String],
) -> Vec<String> {
    let (whose, container) = if is_direct {
        ("direct", holder_name(name))
    } else {
        ("proxy", proxy_name(name))
    };
    let mut arguments = ["run", "--rm", "--pull=never", "--name", &guard_name(name)]
        .map(str::to_owned)
        .to_vec();
    arguments.extend(labels(server_id, request));
    arguments.extend(
        [
            "--network",
            &format!("container:{container}"),
            "--user",
            "0:0",
            "--cap-drop=ALL",
            "--cap-add=NET_ADMIN",
            "--security-opt=no-new-privileges",
            "--pids-limit",
            "16",
            "--memory",
            "64m",
            "--memory-swap",
            "64m",
            "--read-only",
            "--no-healthcheck",
            "--entrypoint",
            "perl",
            "--",
            image,
            "-e",
            CLOSE,
            "--",
            whose,
        ]
        .map(str::to_owned),
    );
    arguments.extend(ranges.iter().cloned());
    arguments
}

impl ContainerRuntime {
    /// The run's network, held and closed to what is not public, before
    /// anything of the run exists.
    pub(super) fn open_directly(
        &self,
        server_id: &str,
        name: &str,
        request: &RunContainerRequest,
        image: &str,
    ) -> Result<(), RunContainerFailure> {
        let failed = RunContainerFailure::NetworkUnavailable;
        self.answered_or_warned(
            "a run's network could not be created",
            &network_arguments(server_id, name, request),
        )
        .ok_or(failed)?;
        let hosts = self.registry_hosts(request);
        self.answered_or_warned(
            "a run's network could not be held",
            &holder_arguments(server_id, name, request, &hosts, image),
        )
        .ok_or(failed)?;
        self.close_what_is_not_public(server_id, name, request, WayOut::Direct(image))
            .ok_or(failed)?;
        // A mistake in the rules would leave all of it open.
        let holder = holder_name(name);
        let answer = self.call(
            &["exec", "--", &holder, "perl", "-e", CHECK],
            INSPECT_TIMEOUT,
        );
        if !answer.as_ref().is_some_and(ContainerAnswer::success) {
            self.warn_of(
                "a run's network was not closed to private addresses, so it did not start",
                answer.as_ref(),
            );
            return Err(failed);
        }
        self.start_relay(server_id, name, request, WayOut::Direct(image))
            .ok_or(RunContainerFailure::ProxyFailed)
    }

    /// Before the run exists. Without it there is no run.
    pub(super) fn close_what_is_not_public(
        &self,
        server_id: &str,
        name: &str,
        request: &RunContainerRequest,
        way: WayOut<'_>,
    ) -> Option<()> {
        let (image, is_direct) = match way {
            WayOut::Engine => return None,
            WayOut::Proxy(image) => (image, false),
            WayOut::Direct(image) => (image, true),
        };
        let Some(ranges) = refused_ranges() else {
            (self.warn)("this server's own addresses are not known, so no run may use a network");
            return None;
        };
        let arguments = guard_arguments(server_id, name, request, is_direct, image, &ranges);
        let answer = self.cli.call(&arguments, CREATE_TIMEOUT, ANSWER_MAX_BYTES);
        if answer
            .as_ref()
            .is_some_and(|answer| answer.success() && answer.stdout.starts_with(CLOSED))
        {
            return Some(());
        }
        // The guard ran and the kernel refused it: it will do so again.
        let is_refused = answer
            .as_ref()
            .and_then(|answer| answer.code)
            .is_some_and(|code| code != 0 && !ENGINE_CODES.contains(&code));
        if !(is_direct && is_refused) {
            self.warn_of(
                "private addresses could not be closed to a run",
                answer.as_ref(),
            );
        } else if !self.needs_proxy.swap(true, Ordering::Relaxed) {
            self.warn_of(
                "this engine cannot limit a run's own network, so runs reach the internet only through a proxy until the server starts again",
                answer.as_ref(),
            );
        }
        None
    }
}
