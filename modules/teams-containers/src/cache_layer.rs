//! A run's own cache without copying the shared one: a writable layer over
//! it, which the engine mounts as a volume. Reading goes through to the shared
//! cache; whatever the run writes or deletes lands in a volume of its own.
//!
//! The run also mounts the shared cache itself, so the engine refuses to
//! remove that while the run's container exists; no layer can outlive what it
//! lies on. An engine that cannot do this makes the run copy the cache.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use termloop_domain::RunWorkspaceStorage;

use super::arguments::{HOME, LABEL_CACHE_USER, labels, run_user, volume_arguments};
use super::cache::RunCacheMount;
use super::kept_tree;
use super::proxy::engine_error;
use super::public_only::WayOut;
use super::removal::RunParts;
use super::{
    ANSWER_MAX_BYTES, CREATE_TIMEOUT, ContainerAnswer, ContainerProgram, ContainerRuntime,
    RunContainerFailure, RunContainerRequest, lock,
};

/// Where the run sees what it changed, read-only, so that alone is measured.
pub(super) const CHANGES_FOLDER: &str = "/cache-layer";
/// What of it is measured besides the run's own folders.
pub(super) const CHANGED_FILES: &str = "/cache-layer/upper";
/// Ends the name of a layer, which goes before what it is made of.
const LAYER_SUFFIX: &str = "-cache-layer";

/// Readies the folders of a layer besides the volumes. `check` lies under the
/// layer as well and holds what [`TRY_LAYER`] deletes.
pub(super) const PREPARE_LAYER: &str = r#"chmod 1777 "$@" && cd /cache-layer && mkdir -m 777 upper work check check/.termloop-check && : > check/.termloop-check/file"#;
/// Deletes a folder that lies below the layer. It fails when the run's user
/// may not write, and also on an engine whose layers cannot note a deleted
/// folder, where a tool would fail in the middle of its work.
pub(super) const TRY_LAYER: &str =
    r#"[ -d "$HOME/cache/.termloop-check" ] && rm -rf "$HOME/cache/.termloop-check""#;
/// [`super::disk::MEASURE`] for a run with a layer. The layer is a file system
/// of its own, so `-x` leaves the shared cache out. A folder closed in it can
/// only be opened through it.
pub(super) const MEASURE_LAYERED: &str = r#"find "$@" -xdev -type d ! -perm -500 -exec chmod u+rwx {} \; 2>/dev/null; (cd /cache-layer/upper && find . -type d ! -perm -500 -exec sh -c 'cd "$HOME/cache" && chmod u+rwx "$1"' sh {} \;) 2>/dev/null; du -skx -- "$@" 2>/dev/null; exit 0"#;

/// The same when the workspace is a layer as well, whose folders come before
/// the cache's.
pub(super) const MEASURE_ON_TREE: &str = r#"find "$@" -xdev -type d ! -perm -500 -exec chmod u+rwx {} \; 2>/dev/null; (cd /workspace-layer/upper && find . -type d ! -perm -500 -exec sh -c 'cd /workspace && chmod u+rwx "$1"' sh {} \;) 2>/dev/null; (cd /cache-layer/upper && find . -type d ! -perm -500 -exec sh -c 'cd "$HOME/cache" && chmod u+rwx "$1"' sh {} \;) 2>/dev/null; du -skx -- "$@" 2>/dev/null; exit 0"#;

/// Whether this engine can make layers, as far as one was tried.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum LayerSupport {
    #[default]
    Untried,
    Works,
    Refused,
}

pub(super) type SharedLayerSupport = Arc<Mutex<LayerSupport>>;

/// One run's layer. Its names are fixed before anything is created.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CacheLayer {
    /// The volume that is the layer.
    pub(super) volume: String,
    /// The volume that holds what the run changed.
    pub(super) changes: String,
    /// Where the engine keeps the shared cache.
    shared_path: String,
    rootless: bool,
}

pub(super) struct MadeVolume {
    pub(super) user: String,
    pub(super) path: String,
}

/// Why a run's parts were not created.
pub(super) enum NotCreated {
    Failed(RunContainerFailure),
    /// The layer was refused; the run can still copy the cache.
    Unlayered {
        said: String,
        /// The next run would meet the same.
        repeats: bool,
    },
}

impl From<RunContainerFailure> for NotCreated {
    fn from(failure: RunContainerFailure) -> Self {
        Self::Failed(failure)
    }
}

/// Whether a volume must be removed before the others of its run.
pub(super) fn is_layer(volume: &str) -> bool {
    volume.ends_with(LAYER_SUFFIX) || volume.ends_with(kept_tree::LAYER_SUFFIX)
}

impl CacheLayer {
    /// Adds the layer to the arguments that create the run's container.
    pub(super) fn mount_in(&self, arguments: &mut Vec<String>) {
        let options = arguments
            .iter()
            .position(|argument| argument == "--")
            .unwrap_or(arguments.len());
        arguments.splice(
            options..options,
            [
                "--volume".to_owned(),
                format!("{}:{HOME}/cache:rw,nocopy", self.volume),
                "--volume".to_owned(),
                format!("{}:{CHANGES_FOLDER}:ro,nocopy", self.changes),
            ],
        );
    }
}

/// Creates a layer's volume over `lower`, the first of which hides the others.
/// Nothing is mounted before a container uses it. `None` when a path means
/// something else in the mount's options.
pub(super) fn overlay_arguments(
    server_id: &str,
    request: &RunContainerRequest,
    volume: &str,
    lower: &[&str],
    changes: &str,
    rootless: bool,
) -> Option<Vec<String>> {
    let changes = layerable(changes)?;
    let lower = lower
        .iter()
        .map(|path| layerable(path))
        .collect::<Option<Vec<_>>>()?
        .join(":");
    // Without it an engine without root cannot note deleted folders.
    let attributes = if rootless { ",userxattr" } else { "" };
    let mut arguments = ["volume", "create", "--driver", "local"]
        .map(str::to_owned)
        .to_vec();
    arguments.extend(labels(server_id, request));
    arguments.extend(
        [
            "--opt",
            "type=overlay",
            "--opt",
            "device=overlay",
            "--opt",
            &format!(
                "o=lowerdir={lower},upperdir={changes}/upper,workdir={changes}/work{attributes}"
            ),
            "--",
            volume,
        ]
        .map(str::to_owned),
    );
    Some(arguments)
}

/// `path` when it can stand in an overlay's options as it is.
fn layerable(path: &str) -> Option<&str> {
    (path.starts_with('/')
        && path
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.')))
    .then_some(path)
}

impl ContainerRuntime {
    /// Checks that the engine still has the shared cache and decides whether
    /// the run gets a layer over it. Only a cache that was made for the run's
    /// own user qualifies: every file of it is that user's and writable.
    pub(super) fn plan_cache_layer(
        &self,
        name: &str,
        request: &RunContainerRequest,
        rootless: bool,
    ) -> Result<Option<CacheLayer>, RunContainerFailure> {
        let volume = match &request.cache {
            RunCacheMount::ReadOnly(volume) => volume,
            RunCacheMount::Refill { from, .. } if !self.has_volume(from)? => {
                return Err(RunContainerFailure::CacheMissing);
            }
            _ => return Ok(None),
        };
        let environment = &request.environment;
        let wanted = self.program == ContainerProgram::Docker
            && environment.copies_cache()
            && environment.effective_workspace_storage() == RunWorkspaceStorage::Disk
            && *lock(&self.layer_support) != LayerSupport::Refused;
        if !wanted {
            return self
                .has_volume(volume)?
                .then_some(None)
                .ok_or(RunContainerFailure::CacheMissing);
        }
        let made = self
            .made_volume(volume)?
            .ok_or(RunContainerFailure::CacheMissing)?;
        let user = run_user(request, rootless);
        Ok(Some(made)
            .filter(|made| made.user == user)
            .map(|made| CacheLayer {
                volume: format!("{name}{LAYER_SUFFIX}"),
                changes: format!("{name}-cache-changes"),
                shared_path: made.path,
                rootless,
            }))
    }

    /// Whose files a volume holds that outlives its container, and where the
    /// engine keeps them. `None` when it does not have it.
    pub(super) fn made_volume(
        &self,
        volume: &str,
    ) -> Result<Option<MadeVolume>, RunContainerFailure> {
        let format = format!("{{{{index .Labels \"{LABEL_CACHE_USER}\"}}}}|{{{{.Mountpoint}}}}");
        Ok(self.inspected_volume(volume, &format)?.map(|said| {
            let (user, path) = said.trim().split_once('|').unwrap_or_default();
            MadeVolume {
                user: user.to_owned(),
                path: path.to_owned(),
            }
        }))
    }

    /// Creates everything a run has. When the engine refuses a layer, all of
    /// it is removed and made once more: first without the kept tree, which
    /// is only worth time, and then with a copy of the cache.
    pub(super) fn create_all(
        &self,
        server_id: &str,
        name: &str,
        request: &RunContainerRequest,
        way: WayOut<'_>,
        rootless: bool,
        parts: &mut RunParts,
    ) -> Result<(), RunContainerFailure> {
        let mut uncached: Option<(String, bool)> = None;
        loop {
            let created = self.create_parts(server_id, name, request, way, rootless, parts);
            let (said, repeats) = match created {
                Ok(()) => {
                    if parts.layer.is_some() || parts.tree.is_some() {
                        *lock(&self.layer_support) = LayerSupport::Works;
                    }
                    if let Some((said, repeats)) = uncached {
                        self.note_unlayered(&said, repeats);
                    }
                    return Ok(());
                }
                Err(NotCreated::Failed(failure)) => return Err(failure),
                Err(NotCreated::Unlayered { said, repeats }) => (said, repeats),
            };
            if !self.remove_run(parts) {
                return Err(RunContainerFailure::CreateFailed);
            }
            if parts.tree.take().is_some() {
                (self.warn)(&format!(
                    "a run builds anew, as it could not begin from the kept build: {said}"
                ));
            } else if parts.layer.take().is_some() {
                uncached = Some((said, repeats));
            } else {
                return Err(RunContainerFailure::CreateFailed);
            }
        }
    }

    /// The run got its copy instead. An engine that made a layer before is
    /// asked again; one that never did is not.
    fn note_unlayered(&self, said: &str, repeats: bool) {
        let mut support = lock(&self.layer_support);
        if *support == LayerSupport::Refused {
            return;
        }
        if repeats && *support == LayerSupport::Untried {
            *support = LayerSupport::Refused;
        }
        drop(support);
        (self.warn)(&format!(
            "a run copied its cache, as the engine made no layer over it: {said}"
        ));
    }

    /// Creates the volumes of a layer. What it is made of is readied later,
    /// before the first container mounts it.
    pub(super) fn create_layer(
        &self,
        server_id: &str,
        request: &RunContainerRequest,
        layer: &CacheLayer,
    ) -> Result<(), NotCreated> {
        self.created(&volume_arguments(server_id, &layer.changes, request))?;
        let path = self
            .inspected_volume(&layer.changes, "{{.Mountpoint}}")?
            .ok_or(RunContainerFailure::CreateFailed)?;
        let changes = path.trim();
        let arguments = overlay_arguments(
            server_id,
            request,
            &layer.volume,
            &[&format!("{changes}/check"), &layer.shared_path],
            changes,
            layer.rootless,
        )
        .ok_or_else(|| NotCreated::Unlayered {
            said: "its volumes are not in a folder that can be named in a mount".into(),
            repeats: true,
        })?;
        self.layered(&arguments, CREATE_TIMEOUT, |_| true)
    }

    /// Starts the run's container on its layers, which mounts them.
    pub(super) fn create_on_layer(&self, arguments: &[String]) -> Result<(), NotCreated> {
        // Anything else that is wrong is found again without the layer.
        self.layered(arguments, CREATE_TIMEOUT, |said| said.contains("mount"))
    }

    pub(super) fn try_layer(&self, name: &str) -> Result<(), NotCreated> {
        let arguments = ["exec", "--", name, "sh", "-c", TRY_LAYER].map(str::to_owned);
        // The engine itself names the container when that is what is wrong.
        self.layered(&arguments, CREATE_TIMEOUT, |said| {
            !said.contains("container")
        })
    }

    /// Makes a call that may be refused because of the layer. No answer in
    /// time says nothing about layers and fails the run as it always did.
    pub(super) fn layered(
        &self,
        arguments: &[String],
        timeout: Duration,
        repeats: impl Fn(&str) -> bool,
    ) -> Result<(), NotCreated> {
        let answer = self.cli.call(arguments, timeout, ANSWER_MAX_BYTES);
        match &answer {
            Some(answer) if answer.success() => Ok(()),
            Some(ContainerAnswer {
                code: Some(_),
                stderr,
                ..
            }) => Err(NotCreated::Unlayered {
                said: engine_error(answer.as_ref()),
                repeats: repeats(&String::from_utf8_lossy(stderr)),
            }),
            _ => Err(RunContainerFailure::CreateFailed.into()),
        }
    }
}
