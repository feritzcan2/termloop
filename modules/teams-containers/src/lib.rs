//! The containers that run an evaluator's commands. The pull request's code
//! is untrusted, so it runs only here: in a container of its own for each
//! run, without any credential, with the commit mounted read-only and copied
//! to a private folder that goes away with it. The agent itself stays outside.
//!
//! Core drives an OCI command line program and never its socket API. Every
//! value reaches it as one argument of an argument vector; nothing passes a
//! shell on the server. All calls block, so none is made under the core lock.

#![forbid(unsafe_code)]

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, ChildStdout};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use termloop_domain::{ProjectRunEnvironment, RunNetwork, bounded_excerpt};
use termloop_platform::{
    Cancellation, CommandOutputTail, CommandRequest, CommandTermination, PipedProcess,
};

/// The part of [`COPY`] that is about Git and the shell.
macro_rules! copy_git {
    () => {
        r#"if [ -d /termloop-git ]; then
  if cp -R /termloop-git /workspace/.git; then
    printf '[safe]\n\tdirectory = /workspace\n' >> "$HOME/.gitconfig"
    if command -v git > /dev/null && command -v timeout > /dev/null; then
      timeout 30 git -C /workspace update-index -q --refresh > /dev/null 2>&1 || rm -f /workspace/.git/index.lock
    fi
  else
    rm -rf /workspace/.git
  fi
fi
printf '%s' "$PATH" > "$HOME/.image-path" && printf '%s\n' 'PATH=$(cat "$HOME/.image-path")' 'export PATH' > "$HOME/.profile""#
    };
}

mod arguments;
mod balance;
pub mod cache;
mod cache_layer;
pub mod changed_files;
mod desktop;
pub mod desktop_settings;
mod disk;
mod downloads;
pub mod image_build;
pub mod images;
pub mod journals;
pub mod kept_tree;
pub mod killed;
pub mod measures;
pub mod memory_gate;
pub mod own_docker;
pub mod packages;
mod platform;
pub mod private_addresses;
pub mod proxy;
mod public_only;
pub mod registry_relay;
pub mod remaining;
mod removal;
pub mod run_output;
mod shown;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
pub mod trial;

pub use arguments::RUN_WAITS_MAX;
use arguments::{
    CONTAINER_LIFETIME_GRACE, LABEL_RUN, create_arguments, prepare_arguments, run_volumes,
    volume_arguments, writable_volumes,
};
use cache::{COPY_CACHE, RunCacheMount};
use cache_layer::{CHANGES_FOLDER, NotCreated, SharedLayerSupport};
use disk::DiskBudget;
use images::SetupLimits;
use journals::{EndedCommand, RunJournals};
use kept_tree::KeptTree;
use killed::{Bounds, EXECUTE, Kill, Tried, note_of};
use measures::{COMMAND_TEXT_MAX_BYTES, CommandMemory, Measures};
use memory_gate::{MemoryGate, NoRoom, Pass, Patience, Wanted};
use own_docker::{Beside, OwnDocker};
use public_only::WayOut;
use removal::RunParts;
use run_output::{bounded_output, split};

/// What a command's output may add to the agent's context.
pub const RUN_OUTPUT_MAX_BYTES: usize = 32 * 1_024;
/// The output of all setup commands together, which is part of the prompt.
pub const RUN_SETUP_OUTPUT_MAX_BYTES: usize = 8 * 1_024;
pub const RUN_COMMAND_MAX_BYTES: usize = 8 * 1_024;
/// Commands one run may ask for. Setup commands do not count.
pub const RUN_COMMANDS_MAX: u32 = 60;
/// The same for an agent that works a setup out.
pub const BUILDER_COMMANDS_MAX: u32 = 300;
/// Kept free at the end of a run, so the agent can still report.
pub const RUN_REPORT_RESERVE: Duration = Duration::from_secs(60);
pub const RUN_PIDS_MAX: u32 = 1_024;
/// How long one command waits for memory at most. The agent's client waits for
/// as much longer than a command may take.
const COMMAND_WAIT_MAX: Duration =
    Duration::from_secs(termloop_invocation::RUN_COMMAND_WAIT_SECONDS as u64);
const AVAILABILITY_TIMEOUT: Duration = Duration::from_secs(5);
/// How long one availability answer is reused.
const AVAILABILITY_REUSED_FOR: Duration = Duration::from_secs(5);
const INSPECT_TIMEOUT: Duration = Duration::from_secs(10);
const CREATE_TIMEOUT: Duration = Duration::from_secs(60);
const COPY_TIMEOUT: Duration = Duration::from_secs(3 * 60);
const KILL_TIMEOUT: Duration = Duration::from_secs(15);
/// How often an engine that does not answer in time is asked the same.
const PATIENT_ATTEMPTS: usize = 6;
/// Bounds the program's own answers: identifiers and error text.
const ANSWER_MAX_BYTES: usize = 64 * 1_024;

const NAME_PREFIX: &str = "termloop-run-";
pub const SERVER_IDENTITY_FILE: &str = "run-container-server-id";

/// Copies the commit. `.git` only points at a folder on the server, so the
/// copy gets a repository of its own when there is one. The folder belongs to
/// the container's root, which Git has to be told is right. Without a refresh
/// some tools take every file for changed. None of it can fail a run. A login
/// shell resets `PATH` in many images, so the image's own is put back.
const COPY: &str = concat!(
    "cp -RP /source/. /workspace/ && rm -rf /workspace/.git || exit 1\n",
    copy_git!()
);
/// Every process but the first one and this shell.
const KILL_ALL: &str = "kill -9 -1 || true";

/// Where the container program finds its engine, when the admin says so in
/// the daemon's environment. They go to that program, never into a container.
const ENGINE_VARIABLES: [&str; 4] = [
    "DOCKER_HOST",
    "DOCKER_CONTEXT",
    "DOCKER_CONFIG",
    "CONTAINER_HOST",
];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ContainerProgram {
    #[default]
    Docker,
    Podman,
}

impl ContainerProgram {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "docker" => Some(Self::Docker),
            "podman" => Some(Self::Podman),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Docker => "docker",
            Self::Podman => "podman",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerRuntimeState {
    Available,
    ProgramMissing,
    EngineNotAnswering,
}

impl ContainerRuntimeState {
    pub fn code(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::ProgramMissing => "programMissing",
            Self::EngineNotAnswering => "engineNotAnswering",
        }
    }
}

/// Why a run got no container.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunContainerFailure {
    RuntimeUnavailable,
    ImageMissing,
    CreateFailed,
    CopyFailed,
    /// The copy of the commit or the setup was over the disk budget.
    DiskLimit,
    /// The engine no longer has the Project's cache volume.
    CacheMissing,
    /// The engine cannot isolate a run that has an allow-list.
    NetworkUnavailable,
    ProxyImageMissing,
    ProxyFailed,
}

impl RunContainerFailure {
    /// The typed wait reason of the step.
    pub fn reason(self) -> &'static str {
        match self {
            Self::RuntimeUnavailable => CONTAINER_RUNTIME_UNAVAILABLE,
            Self::ImageMissing => RUN_IMAGE_MISSING,
            Self::CreateFailed | Self::CopyFailed => RUN_CONTAINER_FAILED,
            Self::DiskLimit => RUN_DISK_LIMIT,
            Self::CacheMissing => RUN_CACHE_MISSING,
            Self::NetworkUnavailable => RUN_NETWORK_UNAVAILABLE,
            Self::ProxyImageMissing => RUN_PROXY_IMAGE_MISSING,
            Self::ProxyFailed => RUN_PROXY_FAILED,
        }
    }
}

pub const CONTAINER_RUNTIME_UNAVAILABLE: &str = "containerRuntimeUnavailable";
pub const RUN_IMAGE_MISSING: &str = "runImageMissing";
pub const RUN_CONTAINER_FAILED: &str = "runContainerFailed";
/// The run used more disk than its Project allows, or could not be measured.
pub const RUN_DISK_LIMIT: &str = "runDiskLimit";
/// The Project's cache is gone from the engine; warming it again makes one.
pub const RUN_CACHE_MISSING: &str = "runCacheMissing";
/// The engine cannot keep a run off every network but its proxy's.
pub const RUN_NETWORK_UNAVAILABLE: &str = "runNetworkUnavailable";
pub const RUN_PROXY_IMAGE_MISSING: &str = "runProxyImageMissing";
pub const RUN_PROXY_FAILED: &str = "runProxyFailed";

/// One answer of the container program.
#[derive(Debug, Clone, Default)]
pub struct ContainerAnswer {
    /// `None` when it did not end by itself in time.
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stdout_tail: CommandOutputTail,
    pub stderr: Vec<u8>,
}

impl ContainerAnswer {
    fn success(&self) -> bool {
        self.code == Some(0)
    }
}

/// Runs the container program with an argument vector.
pub trait ContainerCli: Send + Sync {
    /// `None` when the program is missing or could not run.
    fn call(
        &self,
        arguments: &[String],
        timeout: Duration,
        output_max_bytes: usize,
    ) -> Option<ContainerAnswer>;

    /// [`Self::call`] with something on the program's standard input, which
    /// ends early once it is called off.
    fn call_with(
        &self,
        arguments: &[String],
        input: Option<&[u8]>,
        cancelled: &Cancellation,
        timeout: Duration,
        output_max_bytes: usize,
    ) -> Option<ContainerAnswer>;

    /// Starts the program and keeps talking to it, until the first part of
    /// the answer is dropped.
    fn converse(&self, _arguments: &[String]) -> Option<(PipedProcess, ChildStdin, ChildStdout)> {
        None
    }
}

/// The program found on the server's `PATH`.
struct HostCli {
    program: ContainerProgram,
    path: Mutex<Option<PathBuf>>,
}

impl HostCli {
    fn path(&self) -> Option<PathBuf> {
        let mut path = lock(&self.path);
        if path.as_ref().is_none_or(|path| !path.is_file()) {
            *path = termloop_platform::resolve_executable(self.program.name())
                .ok()
                .map(|executable| executable.path().to_owned());
        }
        path.clone()
    }

    fn request(&self, arguments: &[String]) -> Option<CommandRequest> {
        let mut request = CommandRequest::new(self.path()?).args(arguments);
        for variable in ENGINE_VARIABLES {
            if let Some(value) = std::env::var_os(variable) {
                request = request.environment(variable, value);
            }
        }
        Some(request)
    }
}

impl ContainerCli for HostCli {
    fn call(
        &self,
        arguments: &[String],
        timeout: Duration,
        output_max_bytes: usize,
    ) -> Option<ContainerAnswer> {
        self.call_with(
            arguments,
            None,
            &Cancellation::default(),
            timeout,
            output_max_bytes,
        )
    }

    fn call_with(
        &self,
        arguments: &[String],
        input: Option<&[u8]>,
        cancelled: &Cancellation,
        timeout: Duration,
        output_max_bytes: usize,
    ) -> Option<ContainerAnswer> {
        let (head_max, tail_max) = split(output_max_bytes);
        let mut request = self
            .request(arguments)?
            .timeout(timeout)
            .cancelled_by(cancelled)
            .output_limit(head_max);
        if let Some(input) = input {
            request = request.stdin(input.to_vec());
        }
        let (outcome, stdout_tail) =
            termloop_platform::run_command_keeping_tail(request, tail_max).ok()?;
        Some(ContainerAnswer {
            code: match outcome.termination {
                CommandTermination::Exited { code } => Some(code),
                _ => None,
            },
            stdout: outcome.stdout,
            stdout_tail,
            stderr: outcome.stderr,
        })
    }

    fn converse(&self, arguments: &[String]) -> Option<(PipedProcess, ChildStdin, ChildStdout)> {
        termloop_platform::spawn_piped(&self.request(arguments)?).ok()
    }
}

/// This server's access to its container engine.
pub struct ContainerRuntime {
    program: ContainerProgram,
    cli: Arc<dyn ContainerCli>,
    identity_path: PathBuf,
    /// How everything it creates on the engine is called.
    name_prefix: &'static str,
    proxy_image: String,
    proxy_directory: PathBuf,
    /// Told, in one bounded line, why the engine failed.
    warn: Arc<dyn Fn(&str) + Send + Sync>,
    /// Set once the containers an earlier daemon left behind are gone. No
    /// container starts before, so the sweep can never meet a live one.
    swept: Mutex<Option<String>>,
    availability: Mutex<Option<(Instant, ContainerRuntimeState)>>,
    shown: shown::Shown,
    measures: Arc<Measures>,
    pub journals: RunJournals,
    gate: Arc<MemoryGate>,
    jobs: Arc<balance::Jobs>,
    layer_support: SharedLayerSupport,
    /// The engine cannot limit a run's own network, so its proxy has to.
    needs_proxy: Arc<AtomicBool>,
    /// Those of a setup, which can be called off as a whole.
    limits: SetupLimits,
    /// Those of private packages that this one's warm-ups may reach.
    registries: Mutex<Option<Arc<registry_relay::RegistryAccess>>>,
}

impl ContainerRuntime {
    pub fn new(program: ContainerProgram, state_directory: &Path) -> Self {
        Self::with_cli(
            program,
            state_directory,
            Arc::new(HostCli {
                program,
                path: Mutex::default(),
            }),
        )
    }

    pub fn with_cli(
        program: ContainerProgram,
        state_directory: &Path,
        cli: Arc<dyn ContainerCli>,
    ) -> Self {
        let proxy_directory = state_directory.join(proxy::CONFIGURATION_DIRECTORY);
        // Long before the first run: an engine in a virtual machine can miss
        // a new directory for a while. Writing a configuration makes up for a
        // failure here, or reports it.
        let _ = termloop_platform::ensure_private_directory(&proxy_directory);
        Self {
            program,
            cli,
            identity_path: state_directory.join(SERVER_IDENTITY_FILE),
            name_prefix: NAME_PREFIX,
            proxy_image: proxy::RUN_PROXY_IMAGE_DEFAULT.to_owned(),
            proxy_directory,
            warn: Arc::new(|_| ()),
            swept: Mutex::default(),
            availability: Mutex::default(),
            shown: shown::Shown::default(),
            measures: Arc::default(),
            journals: RunJournals::default(),
            gate: Arc::default(),
            jobs: Arc::default(),
            layer_support: Arc::default(),
            needs_proxy: Arc::default(),
            limits: SetupLimits::default(),
            registries: Mutex::default(),
        }
    }

    /// Where the reason of an engine failure is logged.
    #[must_use]
    pub fn with_warnings(mut self, warn: impl Fn(&str) + Send + Sync + 'static) -> Self {
        self.warn = Arc::new(warn);
        self
    }

    /// Says so when a run goes on without the small repository of its copy.
    pub fn noting_no_git(&self, git: Option<PathBuf>) -> Option<PathBuf> {
        if git.is_none() {
            (self.warn)("a run's copy of the repository has no Git data");
        }
        git
    }

    pub fn program(&self) -> ContainerProgram {
        self.program
    }

    /// Whether commands could run now. Blocking, for a few seconds at most.
    pub fn availability(&self) -> ContainerRuntimeState {
        let mut known = lock(&self.availability);
        if let Some((at, state)) = *known
            && at.elapsed() < AVAILABILITY_REUSED_FOR
        {
            return state;
        }
        // Listing containers makes the program ask its engine; asking for its
        // version would not with every program.
        let filter = format!("label={LABEL_RUN}=none");
        let state = match self.call(
            &["ps", "--quiet", "--filter", &filter],
            AVAILABILITY_TIMEOUT,
        ) {
            None => ContainerRuntimeState::ProgramMissing,
            Some(answer) if answer.success() => ContainerRuntimeState::Available,
            Some(_) => ContainerRuntimeState::EngineNotAnswering,
        };
        *known = Some((Instant::now(), state));
        state
    }

    /// The engine stopped or started: what was known of it no longer counts.
    pub fn forget_availability(&self) {
        *lock(&self.availability) = None;
    }

    fn call(&self, arguments: &[&str], timeout: Duration) -> Option<ContainerAnswer> {
        let arguments = arguments
            .iter()
            .map(|argument| (*argument).to_owned())
            .collect::<Vec<_>>();
        self.cli.call(&arguments, timeout, ANSWER_MAX_BYTES)
    }

    /// Starts the run's container, copies the commit into it, and runs the
    /// Project's setup commands. Blocking. Whatever fails before the setup
    /// leaves nothing behind; a failed setup command is only reported.
    pub fn start(
        self: &Arc<Self>,
        request: &RunContainerRequest,
    ) -> Result<PreparedRun, RunContainerFailure> {
        let container = self.create(request)?;
        let mut setup = container.set_up();
        if container.has_kept_tree()
            && let KeptTree::ReadOnly { build, .. } = &request.tree
        {
            match container.build_on_tree(&setup, build) {
                Some(built) => setup.push(built),
                None => return self.start_anew(request, &container),
            }
        }
        if container.is_over_disk_budget() {
            // Whatever its end could not remove is tried once more.
            container.remove();
            return Err(RunContainerFailure::DiskLimit);
        }
        let platform = container.platform();
        Ok(PreparedRun {
            container,
            setup,
            platform,
        })
    }

    /// The same without the kept tree, within what is left of the run's time.
    fn start_anew(
        self: &Arc<Self>,
        request: &RunContainerRequest,
        first: &RunContainer,
    ) -> Result<PreparedRun, RunContainerFailure> {
        let left = first.time_left(&lock(&first.state)) + RUN_REPORT_RESERVE;
        (self.warn)("a run builds anew, as its build over the kept one did not work");
        if !first.remove() {
            return Err(RunContainerFailure::CreateFailed);
        }
        let mut request = request.clone();
        request.tree = KeptTree::None;
        request.environment.total_seconds = u32::try_from(left.as_secs()).unwrap_or(u32::MAX);
        self.start(&request)
    }

    /// A running container that holds the commit.
    fn create(
        self: &Arc<Self>,
        request: &RunContainerRequest,
    ) -> Result<Arc<RunContainer>, RunContainerFailure> {
        let needed_proxy = self.needs_proxy.load(Ordering::Relaxed);
        let created = self.create_once(request);
        // Only now it is known, and all of the first try is gone.
        if created.is_err() && !needed_proxy && self.needs_proxy.load(Ordering::Relaxed) {
            return self.create_once(request);
        }
        created
    }

    fn create_once(
        self: &Arc<Self>,
        request: &RunContainerRequest,
    ) -> Result<Arc<RunContainer>, RunContainerFailure> {
        let server_id = self
            .swept_server_id()
            .ok_or(RunContainerFailure::RuntimeUnavailable)?;
        if !self.has_image(&request.environment.image)? {
            return Err(RunContainerFailure::ImageMissing);
        }
        let mut request = Cow::Borrowed(request);
        let is_open = request.environment.network == RunNetwork::Internet;
        let way = if is_open || request.environment.network.uses_proxy() {
            match self.check_allow_list() {
                Ok(image)
                    if is_open
                        && !self.needs_proxy.load(Ordering::Relaxed)
                        && !self.has_numbered_registry(&request) =>
                {
                    WayOut::Direct(image)
                }
                Ok(image) => WayOut::Proxy(image),
                Err(
                    RunContainerFailure::NetworkUnavailable
                    | RunContainerFailure::ProxyImageMissing,
                ) if request.does_without_the_internet() => {
                    (self.warn)("a run got no network, as the engine has nothing that limits it");
                    request.to_mut().environment.network = RunNetwork::None;
                    WayOut::Engine
                }
                Err(failure) => return Err(failure),
            }
        } else {
            WayOut::Engine
        };
        let rootless = self.is_rootless();
        let asked_docker = request.docker;
        if asked_docker.has_place() {
            self.plan_docker(request.to_mut(), way, rootless)?;
        }
        let request = &*request;
        let name = format!(
            "{}{}",
            self.name_prefix,
            termloop_platform::generate_uuid_v4()
        );
        let layer = self.plan_cache_layer(&name, request, rootless)?;
        let mut parts = self.parts_of(&name, request, way, layer);
        parts.tree = self.plan_tree_layer(&name, request, rootless);
        self.measures
            .begin(&request.run_id, parts.measured(&name).collect());
        let created = self.create_all(&server_id, &name, request, way, rootless, &mut parts);
        if let Err(failure) = created {
            self.measures.begin(&request.run_id, vec![]);
            // A failed or slow answer does not say that nothing was created.
            self.remove_run(&parts);
            return Err(failure);
        }
        let total = Duration::from_secs(request.environment.total_seconds.into());
        let docker = self.beside(&server_id, &name, request, rootless);
        let mut folders = writable_volumes(&name, request)
            .into_iter()
            .map(|(_, folder)| folder)
            .collect::<Vec<_>>();
        if docker.is_some() {
            folders.push(own_docker::DATA_FOLDER);
        }
        let container = Arc::new(RunContainer {
            runtime: self.clone(),
            run_id: request.run_id.clone(),
            name,
            has_proxy: matches!(way, WayOut::Proxy(_)),
            installs_programs: request.installs_programs(),
            disk: DiskBudget::new(
                folders,
                parts.layer.is_some(),
                parts.tree.is_some(),
                request.installs_programs(),
                request.environment.effective_disk_mb(),
            ),
            parts,
            asked_docker,
            docker,
            environment: request.environment.clone(),
            allowed_mb: Mutex::new(request.environment.memory_mb),
            reads_cache: request.cache.is_for_reading(),
            is_background: request.is_background(),
            is_a_run: request.cache.filled().is_none() && request.tree.filled().is_none(),
            commands_max: if request.makes_image {
                BUILDER_COMMANDS_MAX
            } else {
                RUN_COMMANDS_MAX
            },
            ends_at_epoch_ms: termloop_platform::current_epoch_ms()
                .saturating_add(total.as_millis() as u64),
            ends_at: Instant::now() + total,
            state: Mutex::default(),
        });
        if let Err(refusal) = container.keep_disk_budget() {
            container.remove();
            return Err(match refusal {
                RunCommandRefusal::DiskLimit => RunContainerFailure::DiskLimit,
                _ => RunContainerFailure::CopyFailed,
            });
        }
        if container.watch_disk().is_err() || self.balance_with(&container).is_err() {
            container.remove();
            return Err(RunContainerFailure::CreateFailed);
        }
        // A builder is not filled yet, which would undo its configuration.
        if request.docker == OwnDocker::Started && !request.makes_image {
            container.start_docker();
        }
        Ok(container)
    }

    /// Creates everything in turn and copies the commit in.
    fn create_parts(
        &self,
        server_id: &str,
        name: &str,
        request: &RunContainerRequest,
        way: WayOut<'_>,
        rootless: bool,
        parts: &RunParts,
    ) -> Result<(), NotCreated> {
        let (layer, tree) = (parts.layer.as_ref(), parts.tree.as_ref());
        let mut arguments = create_arguments(self.program, server_id, name, request, way, rootless)
            .ok_or(RunContainerFailure::CreateFailed)?;
        match way {
            WayOut::Engine => {}
            WayOut::Proxy(image) => self.start_proxy(server_id, name, request, image)?,
            WayOut::Direct(image) => self.open_directly(server_id, name, request, image)?,
        }
        for (volume, _) in run_volumes(name, request) {
            self.created(&volume_arguments(server_id, &volume, request))?;
        }
        self.create_filled_cache(server_id, request, rootless)?;
        self.create_filled_tree(server_id, request, rootless)?;
        let mut volumes = writable_volumes(name, request);
        if request.docker.has_place() {
            for (volume, folder) in own_docker::docker_volumes(name) {
                self.created(&volume_arguments(server_id, &volume, request))?;
                volumes.push((volume, folder));
            }
            own_docker::mount_in(name, &mut arguments);
        }
        if let Some(layer) = layer {
            self.create_layer(server_id, request, layer)?;
            volumes.push((layer.changes.clone(), CHANGES_FOLDER));
        }
        if let Some(tree) = tree {
            self.create_tree_layer(server_id, request, tree)?;
            tree.mount_in(&mut arguments);
        }
        if tree.is_some() || request.tree.filled().is_some() {
            kept_tree::builds_alike(&mut arguments);
        }
        if !volumes.is_empty() {
            let prepare = prepare_arguments(server_id, name, request, &volumes, tree.is_some());
            self.created(&prepare)?;
        }
        if let Some(layer) = layer {
            layer.mount_in(&mut arguments);
        }
        if layer.is_some() || tree.is_some() {
            self.create_on_layer(&arguments)?;
        } else {
            self.created(&arguments)?;
        }
        if layer.is_some() {
            self.try_layer(name)?;
        }
        if request.makes_image {
            return self
                .copy_into_builder(name, request)
                .ok_or(RunContainerFailure::CopyFailed.into());
        }
        if let RunCacheMount::Refill { .. } = &request.cache {
            self.call(
                &["exec", "--", name, "sh", "-c", packages::SEED],
                packages::SEED_TIMEOUT,
            )
            .filter(ContainerAnswer::success)
            .ok_or(RunContainerFailure::CopyFailed)?;
        }
        let copies_cache =
            layer.is_none() && request.cache.is_for_reading() && request.environment.copies_cache();
        if tree.is_some() {
            self.sync_tree(name)?;
        }
        [
            tree.is_none().then_some(COPY),
            copies_cache.then_some(COPY_CACHE),
        ]
        .into_iter()
        .flatten()
        .all(|script| {
            self.call(&["exec", "--", name, "sh", "-c", script], COPY_TIMEOUT)
                .is_some_and(|answer| answer.success())
        })
        .then(|| self.trust_relay(name, request))
        .flatten()
        .ok_or(RunContainerFailure::CopyFailed.into())
    }

    fn created(&self, arguments: &[String]) -> Result<(), RunContainerFailure> {
        self.answered_or_warned("a part of a run was not created", arguments)
            .ok_or(RunContainerFailure::CreateFailed)
    }

    /// Whether the engine runs as the server's own user, who is then root in
    /// its containers. Podman is told to keep the user's number instead.
    pub(crate) fn is_rootless(&self) -> bool {
        self.program == ContainerProgram::Docker
            && self
                .call(
                    &["info", "--format", "{{json .SecurityOptions}}"],
                    INSPECT_TIMEOUT,
                )
                .filter(ContainerAnswer::success)
                .is_some_and(|answer| {
                    String::from_utf8_lossy(&answer.stdout).contains("name=rootless")
                })
    }

    /// Whether the engine holds this image. None is ever pulled.
    pub fn has_image(&self, image: &str) -> Result<bool, RunContainerFailure> {
        match self.call(
            &["image", "inspect", "--format", "{{.Id}}", "--", image],
            INSPECT_TIMEOUT,
        ) {
            Some(answer) if answer.success() => Ok(true),
            Some(ContainerAnswer { code: Some(_), .. }) => Ok(false),
            _ => Err(RunContainerFailure::RuntimeUnavailable),
        }
    }
}

/// What one run's container is made from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunContainerRequest {
    pub run_id: String,
    pub environment: ProjectRunEnvironment,
    /// The pooled checkout, mounted read-only.
    pub source: PathBuf,
    /// What `.git` of its copy is made from, when it gets one.
    pub git: Option<PathBuf>,
    pub cache: RunCacheMount,
    /// What an earlier build of the tracked branch left.
    pub tree: KeptTree,
    /// Its commands are root in a container that can become an image, see
    /// [`image_build`]. It mounts no checkout; an empty `source` copies none.
    pub makes_image: bool,
    /// Whether it gets a Docker of its own.
    pub docker: OwnDocker,
}

impl RunContainerRequest {
    /// Whether programs can be installed in its container.
    pub(crate) fn installs_programs(&self) -> bool {
        self.makes_image || self.environment.network == RunNetwork::Internet
    }

    /// What the server does by itself for the runs to come, which must not
    /// stand in the way of any.
    pub(crate) fn is_background(&self) -> bool {
        self.tree.filled().is_some() || matches!(self.cache, RunCacheMount::Refill { .. })
    }

    /// A run still judges and changes code when the engine cannot offer the
    /// internet as it must be. What fetches for others has to say so instead.
    fn does_without_the_internet(&self) -> bool {
        self.environment.network == RunNetwork::Internet
            && !self.makes_image
            && self.cache.filled().is_none()
    }
}

/// A container ready for its evaluator, with how its setup went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedRun {
    pub container: Arc<RunContainer>,
    pub setup: Vec<termloop_invocation::PlaybookEvaluatorSetupCommand>,
    pub platform: termloop_invocation::RunPlatform,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunCommandOutput {
    /// `None` when it was stopped at its time limit.
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub output: String,
    pub output_bytes_left_out: u64,
    pub commands_left: u32,
    pub seconds_left: u64,
}

/// Who a command runs as in the container.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandUser {
    /// The run's user, who owns its files and no program.
    Own,
    /// The same one, without the variables that name a proxy.
    OwnWithoutProxy,
    /// Root of the container, with what installing programs takes.
    Root,
}

/// Why a command did not run. Fixed text the agent reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RunCommandRefusal {
    #[error(
        "Commands are not available to this run: its Team agent needs the Run commands permission, its Project an enabled run environment, and the run its container."
    )]
    NotAvailable,
    #[error(
        "Commands of this run cannot be root: programs can only be installed when the run's network is `internet`. Nothing ran, and it does not count."
    )]
    NoRoot,
    #[error("Another command of this run is still running. Run one command at a time.")]
    Busy,
    #[error(
        "The container engine has no memory left for this command: commands of other runs use it. Nothing ran, and it does not count. Try it again, or do something lighter first."
    )]
    EngineBusy,
    #[error("This run has used all its commands. Report what you know.")]
    CommandLimit,
    #[error("This run has no time left for commands. Report what you know now.")]
    TimeLimit,
    #[error(
        "The run's container is gone, so nothing can run in it any more. Report what you know and say so."
    )]
    ContainerGone,
    #[error(
        "This run used more disk than its Project allows, so TermLoop stopped it and removed its container. Nothing can run in it any more. Say so if you still report; TermLoop records that the run ended for this reason."
    )]
    DiskLimit,
}

#[derive(Default)]
struct RunState {
    busy: bool,
    closed: bool,
    /// Why it is closed, when it was for its disk use.
    over_disk_budget: bool,
    /// Since when the engine is too slow to say what it holds.
    unmeasured_since: Option<Instant>,
    /// The engine holds it still while it becomes an image, so nothing in it
    /// answers. No command runs there any more.
    becomes_an_image: bool,
    /// Its changes were read for a submission, which may still push them.
    changes_read: bool,
    commands: u32,
    /// How long its commands waited for memory, which costs it no time.
    waited: Duration,
    /// How long its commands ran.
    worked: Duration,
    waiting_since: Option<Instant>,
    /// The engine was asked whether anything in it was killed for memory.
    asked_if_killed: bool,
    /// It said so while a command had just failed.
    knows_of_kill: bool,
    /// Killed for memory and not run to their end since.
    killed: std::collections::HashSet<String>,
}

impl RunState {
    fn waited(&self) -> Duration {
        let now = self.waiting_since.map(|since| since.elapsed());
        self.waited + now.unwrap_or_default()
    }

    fn refusal(&self) -> RunCommandRefusal {
        if self.over_disk_budget {
            RunCommandRefusal::DiskLimit
        } else {
            RunCommandRefusal::ContainerGone
        }
    }
}

/// One run's container. Only that run's evaluation holds it.
pub struct RunContainer {
    runtime: Arc<ContainerRuntime>,
    run_id: String,
    name: String,
    parts: RunParts,
    /// `None` when nothing of it is on disk.
    disk: Option<DiskBudget>,
    /// What was wanted for it, and the one it has a place for.
    asked_docker: OwnDocker,
    docker: Option<Beside>,
    environment: ProjectRunEnvironment,
    /// Less than its environment's while others run, see [`balance`].
    allowed_mb: Mutex<u32>,
    /// It gets out by a proxy alone.
    has_proxy: bool,
    /// Its commands can be root there, see `run_command`.
    installs_programs: bool,
    reads_cache: bool,
    /// See [`RunContainerRequest::is_background`].
    is_background: bool,
    /// Work of an agent, and none that is for the runs to come.
    is_a_run: bool,
    commands_max: u32,
    ends_at_epoch_ms: u64,
    ends_at: Instant,
    state: Mutex<RunState>,
}

impl PartialEq for RunContainer {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}
impl Eq for RunContainer {}

impl std::fmt::Debug for RunContainer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RunContainer")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl RunContainer {
    pub fn environment(&self) -> &ProjectRunEnvironment {
        &self.environment
    }

    /// What the evaluator is told about it.
    pub fn evaluator_context(
        &self,
        setup: &[termloop_invocation::PlaybookEvaluatorSetupCommand],
    ) -> termloop_invocation::PlaybookEvaluatorRunEnvironment {
        use termloop_invocation::PlaybookEvaluatorRunCache as Cache;
        termloop_invocation::PlaybookEvaluatorRunEnvironment {
            network: self.environment.network,
            allowed_hosts: self.environment.allowed_hosts.clone().unwrap_or_default(),
            memory_mb: self.environment.memory_mb,
            storage: self.environment.effective_workspace_storage(),
            disk_mb: self.environment.effective_disk_mb(),
            cache: match (self.reads_cache, self.environment.copies_cache()) {
                (false, _) => Cache::None,
                (true, false) => Cache::ReadOnly,
                (true, true) => Cache::Copied,
            },
            command_timeout_seconds: self.environment.command_timeout_seconds,
            commands_max: RUN_COMMANDS_MAX,
            setup: setup.to_vec(),
            unbuilt: self.unbuilt(),
            known_failures: None,
            platform: Default::default(),
            proved: None,
            docker: self.docker_context(),
        }
    }

    /// How long the commands of a run took, those of its setup included.
    /// `None` for one that fills a cache or a tree.
    pub fn worked(&self) -> Option<Duration> {
        self.is_a_run.then(|| lock(&self.state).worked)
    }

    /// Whether its workspace began with what a build left.
    pub fn has_kept_tree(&self) -> bool {
        self.parts.tree.is_some()
    }

    pub fn unbuilt_source(&self) -> Option<termloop_domain::RunEnvironmentSource> {
        self.environment.source.filter(|source| !source.is_tried())
    }

    /// Why nothing it holds was built or tested there, if so.
    pub fn unbuilt(&self) -> Option<termloop_invocation::UnbuiltReason> {
        use termloop_domain::RunEnvironmentSource as Source;
        use termloop_invocation::UnbuiltReason;
        match self.environment.source? {
            Source::Recipe | Source::Agent => None,
            Source::General => Some(UnbuiltReason::NotPrepared),
            Source::NothingToBuild => Some(UnbuiltReason::NothingToBuild),
        }
    }

    /// When the run's total time is over.
    pub fn ends_at_epoch_ms(&self) -> u64 {
        self.ends_at_epoch_ms
            .saturating_add(self.waited().as_millis() as u64)
    }

    /// How long its commands waited so far, the one that waits now included.
    fn waited(&self) -> Duration {
        lock(&self.state).waited()
    }

    /// No container of this run can exist any more, even when nothing could
    /// be asked: it ends by itself.
    pub fn has_ended_by_itself(&self) -> bool {
        self.ends_at.elapsed() > CONTAINER_LIFETIME_GRACE + RUN_WAITS_MAX
    }

    fn set_up(&self) -> Vec<termloop_invocation::PlaybookEvaluatorSetupCommand> {
        // Setup may use half of the run; the rest is for the agent.
        let time = Duration::from_secs(self.environment.total_seconds.into()) / 2;
        self.run_configured(time, RUN_SETUP_OUTPUT_MAX_BYTES, false)
    }

    /// Runs the commands an admin configured, in order, within `time` and
    /// with `output_max_bytes` of output between them. The caller has the
    /// container to itself.
    fn run_configured(
        &self,
        time: Duration,
        output_max_bytes: usize,
        stop_at_failure: bool,
    ) -> Vec<termloop_invocation::PlaybookEvaluatorSetupCommand> {
        use termloop_invocation::PlaybookEvaluatorSetupOutcome as Outcome;
        let commands = &self.environment.setup_commands;
        let output_max_bytes = output_max_bytes / commands.len().max(1);
        let ends_at = Instant::now() + time;
        let waited_before = self.waited();
        let mut stopped = false;
        commands
            .iter()
            .map(|command| {
                let ends_at = ends_at + (self.waited() - waited_before);
                let left = ends_at.saturating_duration_since(Instant::now());
                let ran = (!stopped && left >= Duration::from_secs(1) && !self.is_closed())
                    .then(|| {
                        let timeout = left.min(self.command_timeout());
                        self.execute(command, timeout, output_max_bytes).ok()
                    })
                    .flatten();
                let (outcome, output) = match ran {
                    None => (Outcome::NotRun, String::new()),
                    Some((None, output, _)) => (Outcome::TimedOut, output),
                    Some((Some(code), output, _)) => (Outcome::Exited(code), output),
                };
                stopped |= stop_at_failure && outcome != Outcome::Exited(0);
                termloop_invocation::PlaybookEvaluatorSetupCommand {
                    command: command.clone(),
                    outcome,
                    output,
                }
            })
            .collect()
    }

    fn command_timeout(&self) -> Duration {
        Duration::from_secs(self.environment.command_timeout_seconds.into())
    }

    /// Runs one command of the agent, and lets people see it. Blocking, for
    /// at most the Project's time per command.
    pub fn run_command(
        &self,
        command: &str,
        timeout_seconds: Option<u32>,
        user: CommandUser,
    ) -> Result<RunCommandOutput, RunCommandRefusal> {
        let journals = &self.runtime.journals;
        let number = journals.command_begins(&self.run_id, command);
        let ran = self.run_unseen(command, timeout_seconds, user);
        let ended = ran.as_ref().ok().map(|output| EndedCommand {
            exit_code: output.exit_code,
            output: &output.output,
        });
        journals.command_ends(&self.run_id, number, ended);
        ran
    }

    /// The same for a command of the server's own.
    pub fn run_unseen(
        &self,
        command: &str,
        timeout_seconds: Option<u32>,
        user: CommandUser,
    ) -> Result<RunCommandOutput, RunCommandRefusal> {
        if user == CommandUser::Root && !self.installs_programs {
            return Err(RunCommandRefusal::NoRoot);
        }
        let timeout = {
            let mut state = lock(&self.state);
            if state.closed {
                return Err(state.refusal());
            }
            if state.busy {
                return Err(RunCommandRefusal::Busy);
            }
            if state.commands >= self.commands_max {
                return Err(RunCommandRefusal::CommandLimit);
            }
            let left = self.time_left(&state);
            if left < Duration::from_secs(1) {
                return Err(RunCommandRefusal::TimeLimit);
            }
            state.busy = true;
            state.commands += 1;
            timeout_seconds
                .map_or(self.command_timeout(), |seconds| {
                    Duration::from_secs(seconds.max(1).into())
                })
                .min(self.command_timeout())
                .min(left)
        };
        let bounds = Bounds {
            timeout,
            output_max_bytes: RUN_OUTPUT_MAX_BYTES,
            gives_up: true,
        };
        let ran = self.execute_as(user, command, bounds);
        let mut state = lock(&self.state);
        state.busy = false;
        if matches!(ran, Err(RunCommandRefusal::EngineBusy)) {
            state.commands -= 1;
        }
        let (exit_code, output, output_bytes_left_out) = ran?;
        let mut output = RunCommandOutput {
            exit_code,
            timed_out: exit_code.is_none(),
            output,
            output_bytes_left_out,
            commands_left: self.commands_max.saturating_sub(state.commands),
            seconds_left: self.time_left(&state).as_secs(),
        };
        downloads::explained(user, self.has_proxy, &mut output);
        Ok(output)
    }

    fn time_left(&self, state: &RunState) -> Duration {
        (self.ends_at + state.waited())
            .saturating_duration_since(Instant::now())
            .saturating_sub(RUN_REPORT_RESERVE)
    }

    /// Runs a command as it comes, once.
    fn execute_once(
        &self,
        user: CommandUser,
        command: &str,
        bounds: Bounds,
        alone: bool,
    ) -> Result<Tried, RunCommandRefusal> {
        let runs_as: &[&str] = match user {
            CommandUser::Own | CommandUser::OwnWithoutProxy => &[],
            CommandUser::Root => &["--user", "0:0"],
        };
        let sent = downloads::as_sent(user, self.has_proxy, self.environment.network, command);
        let arguments = [
            &["exec"],
            runs_as,
            &[
                "--workdir",
                "/workspace",
                "--",
                &self.name,
                "sh",
                "-c",
                EXECUTE,
                "termloop",
                note_of(user),
                &sent,
            ],
        ]
        .concat()
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
        let text = bounded_excerpt(command, COMMAND_TEXT_MAX_BYTES);
        let (pass, waited) = self.wait_for_memory(&text, bounds.gives_up, alone)?;
        // It had little while nothing ran here, and must not start with that.
        if self.allowed_mb() < self.environment.memory_mb && !pass.is_light() {
            self.runtime.balance_once();
        }
        let began = (termloop_platform::current_epoch_ms(), Instant::now());
        let Some(answer) =
            self.runtime
                .cli
                .call(&arguments, bounds.timeout, bounds.output_max_bytes)
        else {
            self.close_and_remove();
            return Err(self.refusal());
        };
        lock(&self.state).worked += began.1.elapsed();
        let (output, left_out) =
            bounded_output(&answer.stdout, &answer.stdout_tail, bounds.output_max_bytes);
        let failed = answer.code.is_some_and(|code| code != 0);
        let was_killed = failed && self.was_killed_just_now(user);
        let expected_mb = pass.expected_mb;
        let seen = pass.end(was_killed);
        if was_killed {
            self.wants_more_than_docker();
        }
        if was_killed || answer.code == Some(0) {
            self.note_kill(&text, was_killed);
        }
        let memory = CommandMemory {
            waited,
            expected_mb,
            was_killed,
            peak_mb: seen.peak_mb,
        };
        self.note_command((command, &text), began, answer.code, &output, memory);
        match answer.code {
            None => self.kill_commands(),
            // The command's own output never reaches this stream, so only a
            // container program that could not run it speaks here.
            Some(code) if code != 0 && !answer.stderr.is_empty() && !self.is_running() => {
                self.close_and_remove();
                return Err(self.refusal());
            }
            Some(_) => {}
        }
        if !self.is_closed() {
            self.keep_disk_budget()?;
        } else if self.is_over_disk_budget() {
            return Err(self.refusal());
        }
        Ok(Tried {
            exit_code: answer.code,
            output: self.with_docker_news(output),
            left_out,
            kill: was_killed.then_some(Kill {
                was_alone: seen.was_alone,
                was_kept_alone: seen.was_kept_alone,
                seen_mb: seen.peak_mb,
            }),
        })
    }

    fn wait_for_memory<'a>(
        &'a self,
        command: &'a str,
        gives_up: bool,
        alone: bool,
    ) -> Result<(Pass<'a>, Duration), RunCommandRefusal> {
        let wanted = Wanted {
            environment: &self.environment,
            container: &self.name,
            command,
            alone,
            is_background: self.is_background,
        };
        let left = RUN_WAITS_MAX.saturating_sub(self.waited());
        let patience = Patience {
            lasts: COMMAND_WAIT_MAX.min(left),
            gives_up: gives_up || self.is_background,
        };
        let entered = self.runtime.gate.enter(
            wanted,
            patience,
            &|| self.is_closed() || self.runtime.limits.cancelled.is_cancelled(),
            &|| {
                lock(&self.state).waiting_since = Some(Instant::now());
                self.note_waiting(true);
            },
        );
        let waited = {
            let mut state = lock(&self.state);
            let waited = state.waiting_since.take().map(|since| since.elapsed());
            state.waited += waited.unwrap_or_default();
            waited.unwrap_or_default()
        };
        if !waited.is_zero() {
            self.note_waiting(false);
            *lock(&self.runtime.limits.waited) += waited;
        }
        match entered {
            Ok(pass) => Ok((pass, waited)),
            Err(NoRoom::Busy) => {
                self.note_waited(waited);
                Err(RunCommandRefusal::EngineBusy)
            }
            Err(NoRoom::Over) => Err(self.refusal()),
        }
    }

    /// Stopping the container program leaves the command running inside. If
    /// it cannot be killed there, the container goes, and with it every
    /// further command of this run.
    fn kill_commands(&self) {
        // Neither user may end what the other began.
        let users: &[&[&str]] = if self.installs_programs {
            &[&[], &["--user", "0:0"]]
        } else {
            &[&[]]
        };
        let killed = users.iter().all(|user| {
            let command = ["--", &self.name, "sh", "-c", KILL_ALL];
            self.patient_call(&[&["exec"], *user, &command].concat(), KILL_TIMEOUT)
                .is_some_and(|answer| answer.success())
        });
        if !killed {
            self.close_and_remove();
        }
    }

    /// Asks again while no answer comes in time. An engine short of memory can
    /// stand still for a while, which says nothing about this run.
    fn patient_call(&self, arguments: &[&str], timeout: Duration) -> Option<ContainerAnswer> {
        let mut answer = None;
        for _ in 0..PATIENT_ATTEMPTS {
            answer = self.runtime.call(arguments, timeout);
            if answer.as_ref().is_none_or(|answer| answer.code.is_some()) {
                break;
            }
        }
        answer
    }

    fn is_running(&self) -> bool {
        let ask = [
            "inspect",
            "--type",
            "container",
            "--format",
            "{{.State.Running}}",
            "--",
            &self.name,
        ];
        self.patient_call(&ask, INSPECT_TIMEOUT)
            .is_some_and(|answer| answer.success() && answer.stdout.starts_with(b"true"))
    }

    fn close_and_remove(&self) {
        self.remove();
    }

    fn is_closed(&self) -> bool {
        lock(&self.state).closed
    }

    /// Why a closed run takes no command.
    fn refusal(&self) -> RunCommandRefusal {
        lock(&self.state).refusal()
    }

    /// Refuses every further command. Does not block on a running one.
    pub fn close(&self) {
        lock(&self.state).closed = true;
    }

    /// Removes the container and its volumes. False when that could not be confirmed.
    pub fn remove(&self) -> bool {
        self.close();
        self.note_killed();
        let removed = self.runtime.remove_run(&self.parts);
        if removed {
            self.note_gone();
        }
        removed
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
pub(crate) mod tests;
