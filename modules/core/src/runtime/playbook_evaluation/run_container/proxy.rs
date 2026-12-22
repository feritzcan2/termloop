//! The only way out of a run whose network is an allow-list. The run's
//! container is attached to an internal network of its own, on which nothing
//! but the run's proxy exists and which has no route anywhere. The proxy, a
//! Squid in a container of its own, is also attached to the engine's bridge
//! and forwards HTTP and HTTPS to the hosts an admin named.
//!
//! The proxy never sees the workspace, the cache, or a credential; its one
//! file is the configuration written here, mounted read-only.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::arguments::{container_user, labels};
use super::{
    ContainerProgram, ContainerRuntime, INSPECT_TIMEOUT, RunContainerFailure, RunContainerRequest,
};

/// A widely used open source proxy as its distributor packages it. An admin
/// pulls it; the daemon never does.
pub const RUN_PROXY_IMAGE_DEFAULT: &str = "ubuntu/squid:7.2-26.04_stable";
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
const PROXY_MEMORY_MB: u32 = 256;
const READY_TIMEOUT: Duration = Duration::from_secs(15);
const READY_PAUSE: Duration = Duration::from_millis(200);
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
            Ok(()) => AllowListState::Available,
            Err(RunContainerFailure::ProxyImageMissing) => AllowListState::ProxyImageMissing,
            Err(_) => AllowListState::Unsupported,
        }
    }

    pub(super) fn check_allow_list(&self) -> Result<(), RunContainerFailure> {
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
        if !self.has_image(&self.proxy_image)? {
            return Err(RunContainerFailure::ProxyImageMissing);
        }
        Ok(())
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
    ) -> Result<(), RunContainerFailure> {
        let failed = RunContainerFailure::ProxyFailed;
        let hosts = request
            .environment
            .allowed_hosts
            .as_deref()
            .unwrap_or_default();
        let configuration = self.configuration_path(name);
        termloop_platform::write_mounted_file(
            &configuration,
            squid_configuration(hosts).as_bytes(),
        )
        .map_err(|_| failed)?;
        self.answered(&network_arguments(server_id, name, request))
            .ok_or(RunContainerFailure::NetworkUnavailable)?;
        let proxy = proxy_name(name);
        self.answered(
            &proxy_arguments(server_id, name, request, &configuration, &self.proxy_image)
                .ok_or(failed)?,
        )
        .ok_or(failed)?;
        self.answered(&["network", "connect", "--", "bridge", &proxy].map(str::to_owned))
            .ok_or(failed)?;
        let began = Instant::now();
        while !self
            .call(
                &["exec", "--", &proxy, "sh", "-c", PROXY_LISTENS],
                INSPECT_TIMEOUT,
            )
            .is_some_and(|answer| answer.success())
        {
            if began.elapsed() > READY_TIMEOUT {
                return Err(failed);
            }
            std::thread::sleep(READY_PAUSE);
        }
        Ok(())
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
            &container_user(termloop_platform::path_owner(configuration)),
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

/// Squid's whole configuration. `hosts` were validated as plain names, so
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
    format!(
        "http_port {PROXY_PORT}\n\
         {allowed}\
         acl allowed_ports port 80 443\n\
         acl own_addresses dst 0.0.0.0/8 127.0.0.0/8 169.254.0.0/16 ::1/128 fe80::/10\n\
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
