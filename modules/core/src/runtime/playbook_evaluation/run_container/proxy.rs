//! The only way out of a run whose network is an allow-list or the internet. The run's
//! container is attached to an internal network of its own, on which nothing
//! but the run's proxy exists and which has no route anywhere. The proxy, a
//! Squid in a container of its own, is also attached to the engine's bridge
//! and forwards HTTP and HTTPS to the hosts an admin named, or to every
//! public address, see [`super::public_only`].
//!
//! The proxy never sees the workspace, the cache, or a credential; its one
//! file is the configuration written here, mounted read-only.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use termloop_domain::RunNetwork;

use super::arguments::{container_user, labels};
use super::public_only::{
    CLOSED, CLOUD_ADDRESSES, NOT_PUBLIC_IPV4, NOT_PUBLIC_IPV6, guard_arguments, refused_ranges,
};
use super::{
    ANSWER_MAX_BYTES, CREATE_TIMEOUT, ContainerAnswer, ContainerProgram, ContainerRuntime,
    ENGINE_VARIABLES, INSPECT_TIMEOUT, RunContainerFailure, RunContainerRequest,
};
use crate::runtime::playbook_fixer::submission::one_line;

/// A widely used open source proxy as its distributor packages it. Only a
/// setup an admin started downloads it.
pub const RUN_PROXY_IMAGE_DEFAULT: &str = "ubuntu/squid:7.2-26.04_stable";
/// The same proxy from Debian's own packages. A setup makes it when the image
/// above cannot be had: a rootless engine cannot unpack its high user IDs.
pub(super) const BUILT_PROXY_IMAGE: &str = "termloop-run-proxy:debian-13";
pub(super) const BUILT_PROXY_DOCKERFILE: &str = "FROM debian:trixie-slim\n\
    RUN apt-get update && apt-get install --yes --no-install-recommends squid && rm -rf /var/lib/apt/lists/*\n";
/// What the proxy is called on the run's network, so tools with settings of
/// their own can be given a fixed address.
pub(super) const PROXY_HOST: &str = "termloop-proxy";
const PROXY_PORT: u16 = 3128;
pub(super) const PROXY_URL: &str = "http://termloop-proxy:3128";
pub(super) const NO_PROXY: &str = "localhost,127.0.0.1,::1";
/// Since this version an engine can make a network whose bridge has no
/// address on the server, so a run cannot reach the server's own ports.
const DOCKER_MAJOR_MIN: u32 = 28;
const PROXY_PIDS_MAX: u32 = 64;
pub(crate) const PROXY_MEMORY_MB: u32 = 256;
const READY_TIMEOUT: Duration = Duration::from_secs(15);
const READY_PAUSE: Duration = Duration::from_millis(200);
/// The pauses before a proxy that did not start is tried again. Docker Desktop
/// can answer for a while that a file just written does not exist.
#[cfg(not(test))]
const START_PAUSES: [Duration; 4] = [
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(3),
];
/// The engine of a test needs no time to recover.
#[cfg(test)]
const START_PAUSES: [Duration; 4] = [Duration::from_millis(5); 4];
/// No attempt outlasts this, counted from the first failure.
const START_RETRIED_FOR: Duration = Duration::from_secs(10);
/// How much of the engine's own words a warning repeats.
const ENGINE_ERROR_MAX_BYTES: usize = 400;
/// Where the configurations are kept, below the server's state directory.
pub(super) const CONFIGURATION_DIRECTORY: &str = "run-proxy";
const CONFIGURATION_TARGET: &str = "/etc/termloop/squid.conf";

/// Distributions name the program differently.
const RUN_PROXY: &str = r#"exec "$(command -v squid || command -v squid-gnutls || command -v squid-openssl)" -N -f /etc/termloop/squid.conf"#;
/// Whether anything listens on the proxy's port, 3128 or 0C38.
pub(super) const PROXY_LISTENS: &str = r#"grep -hq ":0C38 [0:]* 0A" /proc/net/tcp /proc/net/tcp6"#;

pub(super) fn network_name(name: &str) -> String {
    format!("{name}-network")
}

pub(super) fn proxy_name(name: &str) -> String {
    format!("{name}-proxy")
}

/// Whether this server can hold runs to an allow-list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllowListState {
    Available,
    ProxyImageMissing,
    /// The engine cannot isolate a network as far as it takes.
    Unsupported,
}

impl ContainerRuntime {
    /// Uses this image for proxies instead of the default.
    #[must_use]
    pub fn with_proxy_image(mut self, image: String) -> Self {
        self.proxy_image = image;
        self
    }

    pub fn proxy_image(&self) -> &str {
        &self.proxy_image
    }

    /// Blocking. Ask only while the engine answers.
    pub fn allow_list_state(&self) -> AllowListState {
        match self.check_allow_list() {
            Ok(_) => AllowListState::Available,
            Err(RunContainerFailure::ProxyImageMissing) => AllowListState::ProxyImageMissing,
            Err(_) => AllowListState::Unsupported,
        }
    }

    /// The image a run's proxy would be made from.
    pub(super) fn check_allow_list(&self) -> Result<&str, RunContainerFailure> {
        if self.program != ContainerProgram::Docker {
            return Err(RunContainerFailure::NetworkUnavailable);
        }
        let answer = self
            .call(
                &["version", "--format", "{{.Server.Version}}"],
                INSPECT_TIMEOUT,
            )
            .filter(|answer| answer.success())
            .ok_or(RunContainerFailure::RuntimeUnavailable)?;
        let major = String::from_utf8_lossy(&answer.stdout)
            .trim()
            .split('.')
            .next()
            .and_then(|major| major.parse::<u32>().ok());
        if major.is_none_or(|major| major < DOCKER_MAJOR_MIN) {
            return Err(RunContainerFailure::NetworkUnavailable);
        }
        self.present_proxy_image()?
            .ok_or(RunContainerFailure::ProxyImageMissing)
    }

    pub(super) fn present_proxy_image(&self) -> Result<Option<&str>, RunContainerFailure> {
        if self.has_image(&self.proxy_image)? {
            return Ok(Some(&self.proxy_image));
        }
        // An image the admin chose is never exchanged for another.
        let built =
            self.proxy_image == RUN_PROXY_IMAGE_DEFAULT && self.has_image(BUILT_PROXY_IMAGE)?;
        Ok(built.then_some(BUILT_PROXY_IMAGE))
    }

    pub(super) fn configuration_path(&self, name: &str) -> PathBuf {
        self.proxy_directory.join(format!("{name}.conf"))
    }

    /// The run's network and, on it, a proxy that already listens.
    pub(super) fn start_proxy(
        &self,
        server_id: &str,
        name: &str,
        request: &RunContainerRequest,
        image: &str,
    ) -> Result<(), RunContainerFailure> {
        let failed = RunContainerFailure::ProxyFailed;
        let public_only = request.environment.network == RunNetwork::Internet;
        let written = if public_only {
            public_squid_configuration()
        } else {
            squid_configuration(
                request
                    .environment
                    .allowed_hosts
                    .as_deref()
                    .unwrap_or_default(),
            )
        };
        let written = self.registry_routes(request) + &written;
        let configuration = self.configuration_path(name);
        termloop_platform::write_mounted_file(&configuration, written.as_bytes()).map_err(
            |error| {
                let reason = one_line(&error.to_string(), ENGINE_ERROR_MAX_BYTES);
                (self.warn)(&format!(
                    "a run's proxy configuration could not be written: {reason}"
                ));
                failed
            },
        )?;
        self.answered_or_warned(
            "a run's network could not be created",
            &network_arguments(server_id, name, request),
        )
        .ok_or(RunContainerFailure::NetworkUnavailable)?;
        self.start_relay(server_id, name, request, image)
            .ok_or(failed)?;
        let proxy = proxy_name(name);
        self.run_proxy(
            &proxy,
            &proxy_arguments(server_id, name, request, &configuration, image).ok_or(failed)?,
        )
        .ok_or(failed)?;
        self.answered_or_warned(
            "a run's proxy could not be connected",
            &["network", "connect", "--", "bridge", &proxy].map(str::to_owned),
        )
        .ok_or(failed)?;
        if public_only {
            self.close_what_is_not_public(server_id, name, request, image)
                .ok_or(failed)?;
        }
        let began = Instant::now();
        loop {
            let answer = self.call(
                &["exec", "--", &proxy, "sh", "-c", PROXY_LISTENS],
                INSPECT_TIMEOUT,
            );
            if answer.as_ref().is_some_and(ContainerAnswer::success) {
                return Ok(());
            }
            if began.elapsed() > READY_TIMEOUT {
                self.warn_of("a run's proxy does not listen", answer.as_ref());
                return Err(failed);
            }
            std::thread::sleep(READY_PAUSE);
        }
    }

    /// Before the run exists. Without it there is no run.
    fn close_what_is_not_public(
        &self,
        server_id: &str,
        name: &str,
        request: &RunContainerRequest,
        image: &str,
    ) -> Option<()> {
        let Some(ranges) = refused_ranges() else {
            (self.warn)("this server's own addresses are not known, so no run may use a network");
            return None;
        };
        let arguments = guard_arguments(server_id, name, request, image, &ranges);
        let answer = self.cli.call(&arguments, CREATE_TIMEOUT, ANSWER_MAX_BYTES);
        if answer
            .as_ref()
            .is_some_and(|answer| answer.success() && answer.stdout.starts_with(CLOSED))
        {
            return Some(());
        }
        self.warn_of(
            "private addresses could not be closed to a run",
            answer.as_ref(),
        );
        None
    }

    /// Starts the proxy's container, again after a short pause when the
    /// engine refused. One that did not answer in time is not asked again.
    fn run_proxy(&self, proxy: &str, arguments: &[String]) -> Option<()> {
        let mut answer = self.cli.call(arguments, CREATE_TIMEOUT, ANSWER_MAX_BYTES);
        let began = Instant::now();
        for pause in START_PAUSES {
            let refused = answer
                .as_ref()
                .is_some_and(|answer| answer.code.is_some_and(|code| code != 0));
            if !refused {
                break;
            }
            std::thread::sleep(pause);
            // A refused start can leave a container that holds the name.
            if !self.remove(proxy) {
                break;
            }
            let left = START_RETRIED_FOR.saturating_sub(began.elapsed());
            if left.is_zero() {
                break;
            }
            let again = self.cli.call(arguments, left, ANSWER_MAX_BYTES);
            if again.as_ref().is_some_and(ContainerAnswer::success) {
                self.warn_of(
                    "a run's proxy only started when tried again",
                    answer.as_ref(),
                );
            }
            answer = again;
        }
        if answer.as_ref().is_some_and(ContainerAnswer::success) {
            return Some(());
        }
        self.warn_of("a run's proxy could not be started", answer.as_ref());
        None
    }

    pub(super) fn answered_or_warned(&self, what: &str, arguments: &[String]) -> Option<()> {
        let answer = self.cli.call(arguments, CREATE_TIMEOUT, ANSWER_MAX_BYTES);
        if answer.as_ref().is_some_and(ContainerAnswer::success) {
            return Some(());
        }
        self.warn_of(what, answer.as_ref());
        None
    }

    fn warn_of(&self, what: &str, answer: Option<&ContainerAnswer>) {
        (self.warn)(&format!("{what}: {}", engine_error(answer)));
    }
}

/// Why the engine did not do it, in its own words: one bounded line. An
/// address or path from the daemon's environment is only named.
pub(super) fn engine_error(answer: Option<&ContainerAnswer>) -> String {
    let Some(answer) = answer else {
        return "the container program could not run".into();
    };
    let mut text = String::from_utf8_lossy(&answer.stderr).into_owned();
    for variable in ENGINE_VARIABLES {
        if let Ok(value) = std::env::var(variable)
            && !value.is_empty()
        {
            text = text.replace(&value, variable);
        }
    }
    let line = one_line(&text, ENGINE_ERROR_MAX_BYTES);
    match (answer.code, line.is_empty()) {
        (None, _) => "no answer in time".into(),
        (Some(code), true) => format!("exit code {code}"),
        (Some(_), false) => line,
    }
}

/// A network without a gateway: nothing on it reaches the server or beyond.
pub(super) fn network_arguments(
    server_id: &str,
    name: &str,
    request: &RunContainerRequest,
) -> Vec<String> {
    let mut arguments = [
        "network",
        "create",
        "--internal",
        "--opt",
        "com.docker.network.bridge.gateway_mode_ipv4=isolated",
        "--opt",
        "com.docker.network.bridge.gateway_mode_ipv6=isolated",
    ]
    .map(str::to_owned)
    .to_vec();
    arguments.extend(labels(server_id, request));
    arguments.extend(["--".into(), network_name(name)]);
    arguments
}

/// `None` when the configuration's path cannot be written as a mount.
pub(super) fn proxy_arguments(
    server_id: &str,
    name: &str,
    request: &RunContainerRequest,
    configuration: &std::path::Path,
    image: &str,
) -> Option<Vec<String>> {
    let source = super::arguments::mountable(configuration)?;
    let memory = format!("{PROXY_MEMORY_MB}m");
    let mut arguments = [
        "run",
        "--detach",
        "--rm",
        "--pull=never",
        "--name",
        &proxy_name(name),
    ]
    .map(str::to_owned)
    .to_vec();
    arguments.extend(labels(server_id, request));
    arguments.extend(
        [
            "--network",
            &network_name(name),
            "--network-alias",
            PROXY_HOST,
            "--user",
            // Anyone may read its file, and it refuses to be root anywhere.
            &container_user(termloop_platform::path_owner(configuration), false),
            "--cap-drop=ALL",
            "--security-opt=no-new-privileges",
            "--pids-limit",
            &PROXY_PIDS_MAX.to_string(),
            "--memory",
            &memory,
            "--memory-swap",
            &memory,
            "--cpus",
            "1",
            "--read-only",
            "--tmpfs",
            "/tmp:rw,noexec,nosuid,nodev,size=16m,mode=1777",
            "--mount",
            &format!("type=bind,source={source},target={CONFIGURATION_TARGET},readonly"),
            "--no-healthcheck",
            "--entrypoint",
            "sh",
            "--",
            image,
            "-c",
            RUN_PROXY,
        ]
        .map(str::to_owned),
    );
    Some(arguments)
}

/// Squid's configuration for an allow-list. `hosts` were validated as plain names, so
/// only the dots of one mean anything in a pattern. It forwards to nothing
/// but those, on the two ports, and never to an address that is the proxy's
/// own or a cloud's metadata service, whatever a name resolves to.
pub(super) fn squid_configuration(hosts: &[String]) -> String {
    let allowed = hosts
        .iter()
        .filter(|host| termloop_domain::valid_allowed_host(host))
        .map(|host| {
            let (prefix, name) = match host.strip_prefix("*.") {
                Some(name) => (r".+\.", name),
                None => ("", host.as_str()),
            };
            format!(
                "acl allowed dstdom_regex -n -i ^{prefix}{}$\n",
                name.replace('.', r"\.")
            )
        })
        .collect::<String>();
    // Without a host nothing is defined to allow.
    let access = if allowed.is_empty() {
        "http_access deny all\n"
    } else {
        "http_access deny !allowed_ports\nhttp_access deny !allowed\nhttp_access deny own_addresses\nhttp_access allow all\n"
    };
    configuration(&format!(
        "{allowed}\
         acl allowed_ports port 80 443\n\
         acl own_addresses dst 0.0.0.0/8 127.0.0.0/8 169.254.0.0/16 ::1/128 fe80::/10\n\
         {access}"
    ))
}

/// The same for the internet. What a name resolves to is looked at here for a
/// clear answer; the kernel refuses it once more when it is connected to.
pub(super) fn public_squid_configuration() -> String {
    let not_public = NOT_PUBLIC_IPV4
        .iter()
        .chain(&CLOUD_ADDRESSES)
        .chain(&NOT_PUBLIC_IPV6)
        .copied()
        .collect::<Vec<_>>()
        .join(" ");
    configuration(&format!(
        "acl allowed_ports port 80 443\n\
         acl not_public dst {not_public}\n\
         http_access deny !allowed_ports\n\
         http_access deny not_public\n\
         http_access allow all\n"
    ))
}

fn configuration(access: &str) -> String {
    format!(
        "http_port {PROXY_PORT}\n\
         {access}\
         cache deny all\n\
         cache_mem 0 MB\n\
         access_log none\n\
         cache_store_log none\n\
         cache_log /dev/stderr\n\
         pid_filename none\n\
         coredump_dir /tmp\n\
         netdb_filename none\n\
         pinger_enable off\n\
         max_filedescriptors 4096\n\
         shutdown_lifetime 0 seconds\n\
         via off\n\
         forwarded_for delete\n\
         visible_hostname {PROXY_HOST}\n"
    )
}
