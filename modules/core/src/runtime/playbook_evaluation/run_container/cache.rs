//! The Project's dependency cache: a volume runs mount read-only at `/cache`.
//! Only a warm-up writes one, in a container of its own that never holds a
//! pull request's code, and always into a new volume.

use std::sync::Arc;
use std::time::Duration;

use super::arguments::{LABEL_CACHE, LABEL_SERVER};
use super::{
    ContainerRuntime, INSPECT_TIMEOUT, RUN_OUTPUT_MAX_BYTES, RunContainer, RunContainerFailure,
    RunContainerRequest,
};

pub(super) const CACHE_FOLDER: &str = "/cache";
/// Gives the run its own copy, writable whatever the cache's modes are.
pub(super) const COPY_CACHE: &str =
    r#"mkdir "$HOME/cache" && cp -RP /cache/. "$HOME/cache/" && chmod -R u+rwX "$HOME/cache""#;
/// The output of all warm-up commands together, which the dashboard shows.
const WARM_UP_OUTPUT_MAX_BYTES: usize = 8 * 1_024;
const _: () = assert!(WARM_UP_OUTPUT_MAX_BYTES <= RUN_OUTPUT_MAX_BYTES);

/// What a container finds at `/cache`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum RunCacheMount {
    /// The Project has no cache: nothing is there.
    #[default]
    None,
    /// None was warmed yet: an empty read-only folder.
    Empty,
    /// This volume, read-only.
    ReadOnly(String),
    /// This new volume, to be filled.
    Fill(String),
}

impl RunCacheMount {
    pub(crate) fn volume(&self) -> Option<&str> {
        match self {
            Self::None | Self::Empty => None,
            Self::ReadOnly(volume) | Self::Fill(volume) => Some(volume),
        }
    }

    /// Whether commands of a run find a cache to read.
    pub(super) fn is_for_reading(&self) -> bool {
        matches!(self, Self::Empty | Self::ReadOnly(_))
    }
}

/// How a warm-up's container ended.
pub(crate) struct WarmedCache {
    pub(crate) failure: Option<RunContainerFailure>,
    pub(crate) commands: Vec<termloop_invocation::PlaybookEvaluatorSetupCommand>,
    /// The container, when it could not be removed. It may still write the
    /// volume, so that is no cache then.
    pub(crate) leftover: Option<Arc<RunContainer>>,
}

impl ContainerRuntime {
    /// A name for a new cache volume, which no run holds yet.
    pub(crate) fn cache_volume_name(&self) -> String {
        format!(
            "{}{}-cache",
            self.name_prefix,
            termloop_platform::generate_uuid_v4()
        )
    }

    /// Runs the request's commands in a container that may write its cache
    /// volume, and removes it. Blocking. The first command that fails is the
    /// last one that runs.
    pub(crate) fn warm_up(self: &Arc<Self>, request: &RunContainerRequest) -> WarmedCache {
        let container = match self.create(request) {
            Ok(container) => container,
            Err(failure) => {
                return WarmedCache {
                    failure: Some(failure),
                    commands: vec![],
                    leftover: None,
                };
            }
        };
        let total = Duration::from_secs(request.environment.total_seconds.into());
        let commands = container.run_configured(total, WARM_UP_OUTPUT_MAX_BYTES, true);
        let over_budget = container.is_over_disk_budget();
        let removed = container.remove();
        WarmedCache {
            failure: match (over_budget, removed) {
                (true, _) => Some(RunContainerFailure::DiskLimit),
                (false, false) => Some(RunContainerFailure::CreateFailed),
                (false, true) => None,
            },
            commands,
            leftover: (!removed).then_some(container),
        }
    }

    /// Whether the engine still has this volume. Naming one it does not have
    /// in a mount would silently make an empty one.
    pub(super) fn has_volume(&self, volume: &str) -> Result<bool, RunContainerFailure> {
        match self.call(
            &["volume", "inspect", "--format", "{{.Name}}", "--", volume],
            INSPECT_TIMEOUT,
        ) {
            Some(answer) if answer.success() => Ok(true),
            Some(answer) if answer.code.is_some() => Ok(false),
            _ => Err(RunContainerFailure::RuntimeUnavailable),
        }
    }

    /// The cache volumes of this server, of whatever Project. `None` when the
    /// engine does not say. Blocking.
    pub fn cache_volumes(&self) -> Option<Vec<String>> {
        // Before the first container there is no identity, and so no volume.
        if let Ok(None) = termloop_platform::read_bounded_file_if_present(&self.identity_path, 128)
        {
            return Some(vec![]);
        }
        let server_id = self.swept_server_id()?;
        self.listed(&["volume", "ls", "--quiet"], &server_id, LABEL_CACHE)
    }

    /// Removes one of [`Self::cache_volumes`]. Blocking. False when it may
    /// still exist, as while a container uses it.
    pub fn remove_cache_volume(&self, volume: &str) -> bool {
        self.is_own_name(volume) && self.remove_volume(volume)
    }
}

/// Creates an empty volume for a warm-up. It carries no run's label, so what
/// removes a run's leftovers never takes a cache.
pub(super) fn cache_volume_arguments(
    server_id: &str,
    volume: &str,
    project_id: &str,
) -> Vec<String> {
    vec![
        "volume".into(),
        "create".into(),
        "--label".into(),
        format!("{LABEL_SERVER}={server_id}"),
        "--label".into(),
        format!("{LABEL_CACHE}={project_id}"),
        "--".into(),
        volume.into(),
    ]
}
