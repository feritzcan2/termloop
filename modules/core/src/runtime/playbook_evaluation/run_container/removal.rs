//! Removing what runs have on the container engine: when a run ends, and once
//! per daemon start whatever an earlier daemon of this server left behind.

use std::time::Duration;

use super::arguments::{LABEL_RUN, LABEL_SERVER, prepare_name, run_volumes, writable_volumes};
use super::{ContainerRuntime, INSPECT_TIMEOUT, RunContainerRequest, lock};

const REMOVE_TIMEOUT: Duration = Duration::from_secs(30);
pub(super) const REMOVE_ATTEMPTS: usize = 3;

/// Everything one run has on the engine, in the order it can be removed. The
/// names are fixed before anything is created, so a creation without an
/// answer is cleaned up like any other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RunParts {
    containers: Vec<String>,
    volumes: Vec<String>,
}

impl RunParts {
    pub(super) fn of(name: &str, request: &RunContainerRequest) -> Self {
        let volumes = run_volumes(name, request);
        let mut containers = vec![name.to_owned()];
        if !writable_volumes(name, request).is_empty() {
            containers.push(prepare_name(name));
        }
        Self {
            containers,
            volumes: volumes.into_iter().map(|(volume, _)| volume).collect(),
        }
    }
}

impl ContainerRuntime {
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
        let saved = termloop_platform::read_bounded_file_if_present(&self.identity_path, 128)
            .ok()?
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .filter(|id| {
                (16..=64).contains(&id.len())
                    && id
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            });
        if saved.is_some() {
            return saved;
        }
        let id = termloop_platform::generate_uuid_v4();
        termloop_platform::write_private_file(&self.identity_path, id.as_bytes()).ok()?;
        Some(id)
    }

    /// Containers first: a volume cannot go while one uses it.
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
        for volume in self.listed(&["volume", "ls", "--quiet"], server_id, LABEL_RUN)? {
            if !self.is_own_name(&volume) || !self.remove_volume(&volume) {
                return None;
            }
        }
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
        // Every one is tried, whatever happened to the others.
        let containers = parts
            .containers
            .iter()
            .fold(true, |gone, name| self.remove(name) && gone);
        parts
            .volumes
            .iter()
            .fold(containers, |gone, name| self.remove_volume(name) && gone)
    }

    fn remove(&self, container: &str) -> bool {
        self.removed(
            &["rm", "--force", "--volumes", "--", container],
            "no such container",
        )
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
