//! Removing what runs have on the container engine: when a run ends, and once
//! per daemon start whatever an earlier daemon of this server left behind.

use std::path::PathBuf;
use std::time::Duration;

use termloop_domain::RunNetwork;

use super::arguments::{LABEL_RUN, LABEL_SERVER, prepare_name, run_volumes, writable_volumes};
use super::cache_layer::{CacheLayer, is_layer};
use super::kept_tree::TreeLayer;
use super::own_docker::{docker_name, docker_volumes};
use super::proxy::{network_name, proxy_name};
use super::public_only::{WayOut, guard_name, holder_name};
use super::registry_relay::relay_name;
use super::{ContainerRuntime, INSPECT_TIMEOUT, RunContainerRequest, lock};

const REMOVE_TIMEOUT: Duration = Duration::from_secs(30);
pub(super) const REMOVE_ATTEMPTS: usize = 3;

/// Everything one run has on the engine, in the order it can be removed. The
/// names are fixed before anything is created, so a creation without an
/// answer is cleaned up like any other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RunParts {
    containers: Vec<String>,
    networks: Vec<String>,
    volumes: Vec<String>,
    /// The writable layer over the shared cache.
    pub(super) layer: Option<CacheLayer>,
    /// The one over a kept tree.
    pub(super) tree: Option<TreeLayer>,
    /// The proxy's configuration on the server.
    configuration: Option<PathBuf>,
}

impl RunParts {
    /// The containers that stay as long as the run, its own first.
    pub(super) fn measured<'a>(&'a self, name: &str) -> impl Iterator<Item = String> + 'a {
        let short_lived = [prepare_name(name), guard_name(name)];
        self.containers
            .iter()
            .filter(move |container| !short_lived.contains(container))
            .cloned()
    }
}

impl ContainerRuntime {
    pub(super) fn parts_of(
        &self,
        name: &str,
        request: &RunContainerRequest,
        way: WayOut<'_>,
        layer: Option<CacheLayer>,
    ) -> RunParts {
        let mut volumes = run_volumes(name, request);
        let mut containers = vec![name.to_owned()];
        if request.docker.has_place() {
            containers.push(docker_name(name));
            volumes.extend(docker_volumes(name));
        }
        if !writable_volumes(name, request).is_empty() {
            containers.push(prepare_name(name));
        }
        let is_limited = way != WayOut::Engine;
        let proxied = matches!(way, WayOut::Proxy(_));
        if is_limited {
            if self.registries_for(request).is_some() {
                containers.push(relay_name(name));
            }
            if request.environment.network == RunNetwork::Internet {
                containers.push(guard_name(name));
            }
            containers.push(if proxied {
                proxy_name(name)
            } else {
                holder_name(name)
            });
        }
        RunParts {
            containers,
            networks: is_limited.then(|| network_name(name)).into_iter().collect(),
            volumes: volumes.into_iter().map(|(volume, _)| volume).collect(),
            layer,
            tree: None,
            configuration: proxied.then(|| self.configuration_path(name)),
        }
    }

    /// Removes what an earlier daemon of this server left behind. A server
    /// that never started a container has no identity and asks nothing.
    pub fn sweep_orphans(&self) -> bool {
        match termloop_platform::read_bounded_file_if_present(&self.identity_path, 128) {
            Ok(None) => true,
            _ => self.swept_server_id().is_some(),
        }
    }

    /// This server's identity, once its orphans are gone.
    pub(super) fn swept_server_id(&self) -> Option<String> {
        let mut swept = lock(&self.swept);
        if swept.is_none() {
            let server_id = self.server_id()?;
            self.remove_labelled(&server_id)?;
            *swept = Some(server_id);
        }
        swept.clone()
    }

    /// Random and kept with the server's state, so two servers sharing an
    /// engine never touch each other's containers.
    fn server_id(&self) -> Option<String> {
        let saved = self.saved_server_id().ok()?;
        if saved.is_some() {
            return saved;
        }
        let id = termloop_platform::generate_uuid_v4();
        termloop_platform::write_private_file(&self.identity_path, id.as_bytes()).ok()?;
        Some(id)
    }

    /// The identity this server has already, if any.
    pub(super) fn saved_server_id(
        &self,
    ) -> Result<Option<String>, termloop_platform::PlatformError> {
        let saved = termloop_platform::read_bounded_file_if_present(&self.identity_path, 128)?;
        Ok(saved
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .filter(|id| {
                (16..=64).contains(&id.len())
                    && id
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            }))
    }

    /// Containers first: nothing else can go while one uses it.
    fn remove_labelled(&self, server_id: &str) -> Option<()> {
        let containers = self.listed(
            &["ps", "--all", "--quiet", "--no-trunc"],
            server_id,
            LABEL_RUN,
        )?;
        for id in containers {
            if !id.bytes().all(|byte| byte.is_ascii_hexdigit()) || !self.remove(&id) {
                return None;
            }
        }
        let networks = ["network", "ls", "--format", "{{.Name}}"];
        for network in self.listed(&networks, server_id, LABEL_RUN)? {
            if !self.is_own_name(&network) || !self.remove_network(&network) {
                return None;
            }
        }
        let mut volumes = self.listed(&["volume", "ls", "--quiet"], server_id, LABEL_RUN)?;
        // A layer goes before what it is made of.
        volumes.sort_by_key(|volume| !is_layer(volume));
        for volume in volumes {
            if !self.is_own_name(&volume) || !self.remove_volume(&volume) {
                return None;
            }
        }
        // A configuration nobody mounts any more is only litter. The directory
        // stays: an engine in a virtual machine can miss a new one for a while.
        let _ = termloop_platform::clear_directory_files(&self.proxy_directory);
        Some(())
    }

    /// What `command` lists of this server's that carries `label`.
    pub(super) fn listed(
        &self,
        command: &[&str],
        server_id: &str,
        label: &str,
    ) -> Option<Vec<String>> {
        let server = format!("label={LABEL_SERVER}={server_id}");
        let label = format!("label={label}");
        let filters = ["--filter", &server, "--filter", &label];
        let listed = self.call(&[command, &filters].concat(), INSPECT_TIMEOUT)?;
        if !listed.success() {
            return None;
        }
        Some(
            String::from_utf8(listed.stdout)
                .ok()?
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect(),
        )
    }

    /// Whether this is a name only the daemon gives: a second look at what
    /// the engine listed before it is removed.
    pub(super) fn is_own_name(&self, name: &str) -> bool {
        name.starts_with(self.name_prefix)
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    }

    /// Removes everything of one run. False when something may still exist.
    pub(super) fn remove_run(&self, parts: &RunParts) -> bool {
        if let Some(name) = parts.containers.first() {
            self.end_relay(name);
        }
        // Every one is tried, whatever happened to the others.
        let containers = parts
            .containers
            .iter()
            .fold(true, |gone, name| self.remove(name) && gone);
        let networks = parts
            .networks
            .iter()
            .fold(containers, |gone, name| self.remove_network(name) && gone);
        if let Some(configuration) = &parts.configuration {
            let _ = termloop_platform::remove_file_if_present(configuration);
        }
        // What a layer is made of stays for as long as the layer does.
        let layers = parts.layer.as_ref().is_none_or(|layer| {
            self.remove_volume(&layer.volume) && self.remove_volume(&layer.changes)
        });
        let tree = parts.tree.as_ref();
        let layers = tree.is_none_or(|layer| self.remove_volume(&layer.volume)) && layers;
        parts.volumes.iter().fold(networks && layers, |gone, name| {
            self.remove_volume(name) && gone
        })
    }

    pub(super) fn remove(&self, container: &str) -> bool {
        self.removed(
            &["rm", "--force", "--volumes", "--", container],
            "no such container",
        )
    }

    fn remove_network(&self, network: &str) -> bool {
        self.removed(&["network", "rm", "--", network], "not found")
    }

    pub(super) fn remove_volume(&self, volume: &str) -> bool {
        self.removed(&["volume", "rm", "--", volume], "no such volume")
    }

    /// Whether it is gone, `absent` being what the program says of one that
    /// already was.
    fn removed(&self, arguments: &[&str], absent: &str) -> bool {
        (0..REMOVE_ATTEMPTS).any(|_| {
            self.call(arguments, REMOVE_TIMEOUT).is_some_and(|answer| {
                answer.success()
                    || String::from_utf8_lossy(&answer.stderr)
                        .to_ascii_lowercase()
                        .contains(absent)
            })
        })
    }
}
