//! The Project's dependency cache: a volume runs mount read-only at `/cache`.
//! Only a warm-up writes one, in a container of its own that never holds a
//! pull request's code, and always into a new volume.

use std::sync::Arc;
use std::time::Duration;

use termloop_domain::RunPackage;
use termloop_invocation::PlaybookEvaluatorSetupOutcome;

use crate::run_output::condensed;

use super::arguments::{LABEL_CACHE, LABEL_CACHE_USER, LABEL_SERVER, run_user};
use super::{
    COPY_TIMEOUT, ContainerAnswer, ContainerRuntime, INSPECT_TIMEOUT, RUN_OUTPUT_MAX_BYTES,
    RunContainer, RunContainerFailure, RunContainerRequest,
};

pub(super) const CACHE_FOLDER: &str = "/cache";
/// Gives the run its own copy, writable whatever the cache's modes are.
pub(super) const COPY_CACHE: &str =
    r#"mkdir "$HOME/cache" && cp -RP /cache/. "$HOME/cache/" && chmod -R u+rwX "$HOME/cache""#;
/// Makes a filled cache writable for its user once and for all, as some tools
/// close what they store, and says how much it holds. Whatever a command left
/// running is stopped first.
pub(super) const OPEN_CACHE: &str = r#"{ kill -9 -1 || true; } 2>/dev/null; find /cache -mindepth 1 -maxdepth 1 ! -type l -exec chmod -R u+rwX {} + && du -sk /cache"#;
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
    /// The same, beginning with what another one holds.
    Refill { volume: String, from: String },
}

impl RunCacheMount {
    pub fn volume(&self) -> Option<&str> {
        match self {
            Self::None | Self::Empty => None,
            Self::ReadOnly(volume) | Self::Fill(volume) | Self::Refill { volume, .. } => {
                Some(volume)
            }
        }
    }

    /// The new volume that a container writes.
    pub(super) fn filled(&self) -> Option<&str> {
        match self {
            Self::Fill(volume) | Self::Refill { volume, .. } => Some(volume),
            Self::None | Self::Empty | Self::ReadOnly(_) => None,
        }
    }

    /// Whether commands of a run find a cache to read.
    pub(super) fn is_for_reading(&self) -> bool {
        matches!(self, Self::Empty | Self::ReadOnly(_))
    }
}

/// How a warm-up's container ended.
pub struct WarmedCache {
    pub failure: Option<RunContainerFailure>,
    pub commands: Vec<termloop_invocation::PlaybookEvaluatorSetupCommand>,
    /// Those that were asked for beside the commands and came.
    pub packages: Vec<RunPackage>,
    /// As far as the engine says.
    pub size_mb: Option<u32>,
    /// The container, when it could not be removed. It may still write the
    /// volume, so that is no cache then.
    pub leftover: Option<Arc<RunContainer>>,
}

impl ContainerRuntime {
    /// A name for a new cache volume, which no run holds yet.
    pub fn cache_volume_name(&self) -> String {
        format!(
            "{}{}-cache",
            self.name_prefix,
            termloop_platform::generate_uuid_v4()
        )
    }

    /// Runs the request's commands in a container that may write its cache
    /// volume, and removes it. Blocking. The first command that fails is the
    /// last one that runs. `packages` are fetched after them; one that does
    /// not come is no failure.
    pub fn warm_up(
        self: &Arc<Self>,
        request: &RunContainerRequest,
        packages: &[RunPackage],
    ) -> WarmedCache {
        let container = match self.create(request) {
            Ok(container) => container,
            Err(failure) => {
                return WarmedCache {
                    failure: Some(failure),
                    commands: vec![],
                    packages: vec![],
                    size_mb: None,
                    leftover: None,
                };
            }
        };
        let total = Duration::from_secs(request.environment.total_seconds.into());
        let mut commands = container.run_configured(total, RUN_OUTPUT_MAX_BYTES, true);
        let shown_max = WARM_UP_OUTPUT_MAX_BYTES / commands.len().max(1);
        for command in &mut commands {
            command.output = condensed(&command.output, shown_max);
        }
        let succeeded = commands
            .iter()
            .all(|command| command.outcome == PlaybookEvaluatorSetupOutcome::Exited(0));
        let packages = if succeeded {
            container.fetch_packages(packages)
        } else {
            vec![]
        };
        // A run without a copy of its own relies on it, so a cache for which
        // this failed is none.
        let (opened, size_mb) = if !succeeded || container.is_closed() {
            (true, None)
        } else {
            self.open_cache(&container.name)
        };
        let over_budget = container.is_over_disk_budget();
        let removed = container.remove();
        WarmedCache {
            failure: match (over_budget, removed) {
                (true, _) => Some(RunContainerFailure::DiskLimit),
                (false, true) if opened => None,
                (false, _) => Some(RunContainerFailure::CreateFailed),
            },
            commands,
            packages,
            size_mb,
            leftover: (!removed).then_some(container),
        }
    }

    /// Whether the engine still has this volume. Naming one it does not have
    /// in a mount would silently make an empty one.
    pub(super) fn has_volume(&self, volume: &str) -> Result<bool, RunContainerFailure> {
        Ok(self.inspected_volume(volume, "{{.Name}}")?.is_some())
    }

    /// What the engine says of a volume, `None` when it does not have it.
    pub(super) fn inspected_volume(
        &self,
        volume: &str,
        format: &str,
    ) -> Result<Option<String>, RunContainerFailure> {
        match self.call(
            &["volume", "inspect", "--format", format, "--", volume],
            INSPECT_TIMEOUT,
        ) {
            Some(answer) if answer.success() => {
                Ok(Some(String::from_utf8_lossy(&answer.stdout).into_owned()))
            }
            Some(answer) if answer.code.is_some() => Ok(None),
            _ => Err(RunContainerFailure::RuntimeUnavailable),
        }
    }

    /// Creates the volume a warm-up fills, for the user its commands run as.
    pub(super) fn create_filled_cache(
        &self,
        server_id: &str,
        request: &RunContainerRequest,
        rootless: bool,
    ) -> Result<(), RunContainerFailure> {
        let Some(volume) = request.cache.filled() else {
            return Ok(());
        };
        self.created(&lasting_volume_arguments(
            server_id,
            LABEL_CACHE,
            volume,
            &request.environment.project_id,
            &run_user(request, rootless),
        ))
    }

    /// Whether it worked, and how many megabytes the cache has.
    pub(super) fn open_cache(&self, name: &str) -> (bool, Option<u32>) {
        self.call(&["exec", "--", name, "sh", "-c", OPEN_CACHE], COPY_TIMEOUT)
            .filter(ContainerAnswer::success)
            .map_or((false, None), |answer| (true, measured_mb(&answer)))
    }

    /// The cache volumes of this server, of whatever Project. `None` when the
    /// engine does not say. Blocking.
    pub fn cache_volumes(&self) -> Option<Vec<String>> {
        self.lasting_volumes(LABEL_CACHE)
    }

    pub(super) fn lasting_volumes(&self, label: &str) -> Option<Vec<String>> {
        // Before the first container there is no identity, and so no volume.
        if let Ok(None) = termloop_platform::read_bounded_file_if_present(&self.identity_path, 128)
        {
            return Some(vec![]);
        }
        let server_id = self.swept_server_id()?;
        self.listed(&["volume", "ls", "--quiet"], &server_id, label)
    }

    /// Removes one of [`Self::kept_volumes`]. Blocking. False when it may
    /// still exist, as while a container uses it.
    pub fn remove_cache_volume(&self, volume: &str) -> bool {
        self.is_own_name(volume) && self.remove_volume(volume)
    }
}

/// What `du -sk` said last.
pub(super) fn measured_mb(answer: &ContainerAnswer) -> Option<u32> {
    let said = String::from_utf8_lossy(&answer.stdout);
    let kb = said.lines().last()?.split_whitespace().next()?;
    u32::try_from(kb.parse::<u64>().ok()?.div_ceil(1_024)).ok()
}

/// Creates an empty volume that outlives its container, `label` saying what
/// it is. It carries no run's label, so what removes a run's leftovers never
/// takes it.
pub(super) fn lasting_volume_arguments(
    server_id: &str,
    label: &str,
    volume: &str,
    project_id: &str,
    user: &str,
) -> Vec<String> {
    vec![
        "volume".into(),
        "create".into(),
        "--label".into(),
        format!("{LABEL_SERVER}={server_id}"),
        "--label".into(),
        format!("{label}={project_id}"),
        "--label".into(),
        format!("{LABEL_CACHE_USER}={user}"),
        "--".into(),
        volume.into(),
    ]
}
