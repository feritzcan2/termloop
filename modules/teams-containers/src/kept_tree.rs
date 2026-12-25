//! What a build of the tracked branch left behind: a volume with its sources
//! and everything the build made. A run lays a writable layer over it, brings
//! only the files that differ, and so its tools build only what they must.
//!
//! Only a container without a pull request's code ever writes such a volume.
//! A run that cannot use it, for whatever reason, gets a plain copy of its
//! commit and builds anew; it never fails because of the tree.

use std::sync::Arc;
use std::time::Duration;

use termloop_domain::RunWorkspaceStorage;
use termloop_invocation::{PlaybookEvaluatorSetupCommand, PlaybookEvaluatorSetupOutcome};

use super::arguments::run_user;
use super::cache::{lasting_volume_arguments, measured_mb};
use super::cache_layer::{LayerSupport, NotCreated, overlay_arguments};
use super::proxy::engine_error;
use super::{
    ANSWER_MAX_BYTES, COPY_TIMEOUT, CREATE_TIMEOUT, ContainerAnswer, ContainerProgram,
    ContainerRuntime, KILL_ALL, KILL_TIMEOUT, RUN_SETUP_OUTPUT_MAX_BYTES, RunContainer,
    RunContainerFailure, RunContainerRequest, lock,
};

/// More than this is not kept, once equal files are one.
const KEPT_TREE_MAX_MB: u32 = 5 * 1_024;
/// Making the equal files of 15 GB one took 44 s.
const KEEP_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Of the build over a tree, which worked and so has little to say.
const BUILD_OUTPUT_MAX_BYTES: usize = 1_024;

/// Marks a kept tree, with its Project.
pub(super) const LABEL_TREE: &str = "dev.termloop.tree";
/// Where the run sees what it changed, read-only, so that alone is measured.
const CHANGES_FOLDER: &str = "/workspace-layer";
pub(super) const CHANGED_FILES: &str = "/workspace-layer/upper";
/// The tree itself: while a container mounts it the engine does not remove it.
const TREE_FOLDER: &str = "/kept-tree";
pub(super) const LAYER_SUFFIX: &str = "-tree-layer";
/// Readies the layer once its volume is writable.
pub(super) const PREPARE_TREE_LAYER: &str =
    " && mkdir -m 1777 /workspace/upper && mkdir /workspace/work";

/// The .NET SDK writes the commit into the version text of every assembly, so
/// each would be compiled again for each commit. Only that text goes without
/// it, and only in a kept build and on one: MSBuild takes this for a property.
const NO_COMMIT_IN_VERSIONS: &str = "IncludeSourceRevisionInInformationalVersion=false";

/// Leaves out what makes the same sources of two commits differ.
pub(super) fn builds_alike(arguments: &mut Vec<String>) {
    let options = arguments
        .iter()
        .position(|argument| argument == "--")
        .unwrap_or(arguments.len());
    arguments.splice(
        options..options,
        ["--env".to_owned(), NO_COMMIT_IN_VERSIONS.to_owned()],
    );
}

/// What a container finds at `/workspace` before its commit comes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum KeptTree {
    #[default]
    None,
    /// This volume, below a layer of the run's own.
    ReadOnly {
        volume: String,
        /// The command that built what is there.
        build: String,
    },
    /// This new volume, to be built in.
    Fill(String),
}

impl KeptTree {
    pub(super) fn filled(&self) -> Option<&str> {
        match self {
            Self::Fill(volume) => Some(volume),
            Self::None | Self::ReadOnly { .. } => None,
        }
    }
}

/// Lists sources with their hashes, one `kind hash  path` line each. Names
/// that do not fit on a line are refused. A file's own mode tells whether it
/// can be executed: of a folder of the computer Docker Desktop answers `-x`
/// with yes for every file.
macro_rules! listing {
    () => {
        r#"export LC_ALL=C
newline=$(printf '\n.') newline=${newline%.}
paths() {
  ( cd "$1" && find . -path ./.git -prune -o \( -type f -o -type l \) -print ) | sort > "$2" &&
    [ -s "$2" ] && ! grep -q '[[:cntrl:]\\]' "$2" &&
    [ -z "$(cd "$1" && find . -path ./.git -prune -o -name "*$newline*" -print)" ]
}
sources() { find . -path ./.git -prune -o -type "$@" -print | sort | comm -12 - "$paths"; }
hashes() {
  ( cd "$1" || exit 1
    paths=$2
    { sources l | while IFS= read -r path; do
        printf 'l %s  %s\n' "$(readlink "$path" | sha256sum | cut -b1-64)" "$path"
      done
      sources f -perm -100 | tr '\n' '\0' | xargs -0 -r sha256sum | sed 's/^/x /'
      sources f ! -perm -100 | tr '\n' '\0' | xargs -0 -r sha256sum | sed 's/^/f /'
    } | sort > "$3"
    [ "$(wc -l < "$3")" -eq "$(wc -l < "$2")" ] )
}
nothing_else() {
  [ -d /workspace/.git ] && command -v git > /dev/null || return 0
  others=$(git -C /workspace ls-files --others --exclude-standard) && [ -z "$others" ]
}
"#
    };
}

/// Brings the commit into a workspace that holds the tree. Only files that
/// differ are written, as many tools go by the time of a file; a folder
/// without any source left goes with what was built in it. Another toolchain
/// or lock file makes what was built worthless. Whatever is odd ends it.
pub(super) const SYNC: &str = concat!(
    listing!(),
    r#"kept=/workspace/.termloop-kept
folders() {
  cut -b69- "$1" | awk -F/ '{ at = $1; for (i = 2; i < NF; i++) { at = at "/" $i; if (!seen[at]++) print at } }' | sort > "$2"
}
each() { tr '\n' '\0' < "$1" | xargs -0 -r "$2" "$3" --; }
t=$(mktemp -d) && paths /source "$t/paths" && hashes /source "$t/paths" "$t/now" &&
  cp "$kept/listed" "$t/then" || exit 1
comm -23 "$t/then" "$t/now" | cut -b69- > "$t/old"
comm -13 "$t/then" "$t/now" | cut -b69- > "$t/new"
if cat "$t/old" "$t/new" | grep -Eq '/(global\.json|rust-toolchain(\.toml)?|\.(nvmrc|node-version|python-version|tool-versions)|go(\.work)?\.sum|npm-shrinkwrap\.json|requirements[^/]*\.txt|[^/]*[.-]lock(file|b)?(\.[a-z]+)?)$'; then
  echo 'a toolchain or lock file differs' >&2
  exit 1
fi
folders "$t/then" "$t/before" && folders "$t/now" "$t/after" && comm -23 "$t/before" "$t/after" > "$t/gone" || exit 1
if [ -d "$kept/go-build" ]; then
  mkdir -p "$HOME/.cache" && cp -RP "$kept/go-build" "$HOME/.cache/go-build" || exit 1
fi
cd /workspace && each "$t/gone" rm -rf && each "$t/old" rm -f && rm -rf "$kept" || exit 1
if [ -s "$t/new" ]; then
  tar -C /source -cf - -T "$t/new" | tar -C /workspace -xmf - || exit 1
fi
hashes /workspace "$t/paths" "$t/brought" && cmp -s "$t/now" "$t/brought" && rm -rf "$t" || exit 1
"#,
    copy_git!(),
    "\n[ $? -eq 0 ] && nothing_else"
);

/// Turns the workspace in which a build is over into a tree to keep, and says how
/// much it holds. A file that Git would show, such as a tool's own note, goes:
/// a run would take it for the change's. A build that needs it makes it again,
/// or the run begins without the tree. One that changed a source leaves none.
/// Equal files become one, as a solution can
/// hold each library many times; so nothing may write there afterwards, and
/// whatever the build left running has to be gone.
pub(super) const KEEP: &str = concat!(
    listing!(),
    r#"kept=/workspace/.termloop-kept
no() { echo "$1" >&2; exit 1; }
nothing_else || git -C /workspace clean -fdq && nothing_else || no 'files that Git does not ignore could not be removed'
t=$(mktemp -d) && mkdir "$kept" && paths /source "$t/paths" && hashes /source "$t/paths" "$t/now" ||
  no 'the sources cannot be listed'
hashes /workspace "$t/paths" "$t/built" && cmp -s "$t/now" "$t/built" || no 'the build changed a source'
cp "$t/now" "$kept/listed" || exit 1
if command -v go > /dev/null && [ -f /workspace/go.mod ]; then
  go clean -testcache
  made=$(go env GOCACHE)
  if [ -d "$made" ]; then cp -RP "$made" "$kept/go-build" || exit 1; fi
fi
rm -rf /workspace/.git "$t"
if command -v hardlink > /dev/null; then hardlink /workspace > /dev/null 2>&1; fi
du -sk /workspace"#
);

/// One run's layer over a kept tree. Its names are fixed before anything is
/// created.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TreeLayer {
    /// The volume that is the layer.
    pub(super) volume: String,
    /// The run's own workspace volume, which holds what it changes.
    changes: String,
    tree: String,
    /// Where the engine keeps the tree.
    tree_path: String,
    rootless: bool,
}

impl TreeLayer {
    /// Puts the layer where the run's own volume would be.
    pub(super) fn mount_in(&self, arguments: &mut Vec<String>) {
        let own = format!("{}:/workspace:rw,nocopy", self.changes);
        let Some(at) = arguments.iter().position(|argument| *argument == own) else {
            return;
        };
        arguments.splice(
            at..=at,
            [
                format!("{}:/workspace:rw,nocopy", self.volume),
                "--volume".into(),
                format!("{}:{CHANGES_FOLDER}:ro,nocopy", self.changes),
                "--volume".into(),
                format!("{}:{TREE_FOLDER}:ro,nocopy", self.tree),
            ],
        );
    }
}

/// How a build of the tracked branch ended.
pub struct BuiltTree {
    pub failure: Option<RunContainerFailure>,
    pub commands: Vec<PlaybookEvaluatorSetupCommand>,
    /// What the volume holds. `None` when it is no tree to keep.
    pub kept_mb: Option<u32>,
    /// It was killed while a run beside it needed the memory, which says
    /// nothing about the sources.
    pub gave_way: bool,
    /// The container, when it could not be removed. It may still write the
    /// volume, so that is no tree then.
    pub leftover: Option<Arc<RunContainer>>,
}

impl ContainerRuntime {
    /// Whether runs could use a tree, as far as that is known.
    pub fn can_use_trees(&self) -> bool {
        self.program == ContainerProgram::Docker
            && *lock(&self.layer_support) != LayerSupport::Refused
    }

    /// A name for a new tree volume, which nothing holds yet.
    pub fn tree_volume_name(&self) -> String {
        format!(
            "{}{}-tree",
            self.name_prefix,
            termloop_platform::generate_uuid_v4()
        )
    }

    /// Runs the request's commands in its new tree volume and makes that one
    /// to keep when every one of them worked. Blocking.
    pub fn build_tree(self: &Arc<Self>, request: &RunContainerRequest) -> BuiltTree {
        let container = match self.create(request) {
            Ok(container) => container,
            Err(failure) => {
                return BuiltTree {
                    failure: Some(failure),
                    commands: vec![],
                    kept_mb: None,
                    gave_way: false,
                    leftover: None,
                };
            }
        };
        let total = Duration::from_secs(request.environment.total_seconds.into());
        let commands = container.run_configured(total, RUN_SETUP_OUTPUT_MAX_BYTES, true);
        let succeeded = commands
            .iter()
            .all(|command| command.outcome == PlaybookEvaluatorSetupOutcome::Exited(0));
        let kept_mb = (succeeded && !container.is_closed())
            .then(|| self.keep_tree(&container.name))
            .flatten()
            .filter(|mb| {
                let fits = *mb <= KEPT_TREE_MAX_MB;
                if !fits {
                    (self.warn)(&format!("a build is not kept: it takes {mb} MB"));
                }
                fits
            });
        let over_budget = container.is_over_disk_budget();
        // One that was killed as a whole is closed, and the engine says only a
        // little later why.
        let gave_way = kept_mb.is_none()
            && !over_budget
            && container.allowed_mb() < request.environment.memory_mb
            && (container.is_closed() || container.was_ever_killed() == Some(true));
        let removed = container.remove();
        BuiltTree {
            gave_way,
            failure: match (over_budget, removed) {
                (true, _) => Some(RunContainerFailure::DiskLimit),
                (false, true) => None,
                (false, false) => Some(RunContainerFailure::CreateFailed),
            },
            commands,
            kept_mb: kept_mb.filter(|_| removed && !over_budget),
            leftover: (!removed).then_some(container),
        }
    }

    fn keep_tree(&self, name: &str) -> Option<u32> {
        // It always ends with an error of its own shell, so only `KEEP` tells.
        self.call(&["exec", "--", name, "sh", "-c", KILL_ALL], KILL_TIMEOUT);
        let answer = self.call(&["exec", "--", name, "sh", "-c", KEEP], KEEP_TIMEOUT);
        let kept_mb = answer
            .as_ref()
            .filter(|answer| answer.success())
            .and_then(measured_mb);
        if kept_mb.is_none() {
            self.warn_of("a build is not kept", answer.as_ref());
        }
        kept_mb
    }

    pub(super) fn create_filled_tree(
        &self,
        server_id: &str,
        request: &RunContainerRequest,
        rootless: bool,
    ) -> Result<(), RunContainerFailure> {
        let Some(volume) = request.tree.filled() else {
            return Ok(());
        };
        self.created(&lasting_volume_arguments(
            server_id,
            LABEL_TREE,
            volume,
            &request.environment.project_id,
            &run_user(request, rootless),
        ))
    }

    /// The cache and tree volumes of this server, of whatever Project. `None`
    /// when the engine does not say. Blocking.
    pub fn kept_volumes(&self) -> Option<Vec<String>> {
        let mut volumes = self.cache_volumes()?;
        volumes.extend(self.lasting_volumes(LABEL_TREE)?);
        Some(volumes)
    }

    /// Whether the run can begin from the tree. One that is gone, or that was
    /// made for another user, is as good as none.
    pub(super) fn plan_tree_layer(
        &self,
        name: &str,
        request: &RunContainerRequest,
        rootless: bool,
    ) -> Option<TreeLayer> {
        let KeptTree::ReadOnly { volume: tree, .. } = &request.tree else {
            return None;
        };
        let can = self.can_use_trees()
            && !request.makes_image
            && request.environment.effective_workspace_storage() == RunWorkspaceStorage::Disk;
        if !can {
            return None;
        }
        let made = self.made_volume(tree).ok()??;
        (made.user == run_user(request, rootless)).then(|| TreeLayer {
            volume: format!("{name}{LAYER_SUFFIX}"),
            changes: format!("{name}-workspace"),
            tree: tree.clone(),
            tree_path: made.path,
            rootless,
        })
    }

    /// Creates the layer's volume over the run's own one, which exists.
    pub(super) fn create_tree_layer(
        &self,
        server_id: &str,
        request: &RunContainerRequest,
        layer: &TreeLayer,
    ) -> Result<(), NotCreated> {
        let changes = self
            .inspected_volume(&layer.changes, "{{.Mountpoint}}")?
            .ok_or(RunContainerFailure::CreateFailed)?;
        let arguments = overlay_arguments(
            server_id,
            request,
            &layer.volume,
            &[&layer.tree_path],
            changes.trim(),
            layer.rootless,
        )
        .ok_or_else(|| NotCreated::Unlayered {
            said: "its volumes are not in a folder that can be named in a mount".into(),
            repeats: true,
        })?;
        self.layered(&arguments, CREATE_TIMEOUT, |_| true)
    }

    /// Brings the commit into the layer.
    pub(super) fn sync_tree(&self, name: &str) -> Result<(), NotCreated> {
        let arguments = ["exec", "--", name, "sh", "-c", SYNC].map(str::to_owned);
        let answer = self.cli.call(&arguments, COPY_TIMEOUT, ANSWER_MAX_BYTES);
        if answer.as_ref().is_some_and(ContainerAnswer::success) {
            return Ok(());
        }
        Err(NotCreated::Unlayered {
            said: engine_error(answer.as_ref()),
            repeats: false,
        })
    }
}

impl RunContainer {
    /// Builds the run's own sources over what was kept, so that nothing the
    /// agent then tests is still the branch's. `None` when that, or anything
    /// before it, did not work: only a build from nothing says whether the
    /// sources or what was kept are to blame.
    pub(super) fn build_on_tree(
        &self,
        setup: &[PlaybookEvaluatorSetupCommand],
        build: &str,
    ) -> Option<PlaybookEvaluatorSetupCommand> {
        let worked = |command: &PlaybookEvaluatorSetupCommand| {
            command.outcome == PlaybookEvaluatorSetupOutcome::Exited(0)
        };
        if !setup.iter().all(worked) || self.is_closed() {
            return None;
        }
        // With the setup it takes half of the run at most.
        let half = Duration::from_secs(self.environment.total_seconds.into()) / 2;
        let left = self.time_left(&lock(&self.state)).saturating_sub(half);
        let timeout = left.min(self.command_timeout());
        let (code, output, _) = self.execute(build, timeout, BUILD_OUTPUT_MAX_BYTES).ok()?;
        (code == Some(0)).then(|| PlaybookEvaluatorSetupCommand {
            command: build.to_owned(),
            outcome: PlaybookEvaluatorSetupOutcome::Exited(0),
            output,
        })
    }
}

#[cfg(test)]
mod real_engine;
#[cfg(test)]
mod tests;
