//! The images this server makes for its Projects, and the engine they are on.
//! This and `image_build.rs` alone let the engine download anything, and only
//! a setup calls them.
//!
//! An image is reused, replaced, or removed only when it carries this
//! server's label and name.

use std::path::PathBuf;
use std::process::{ChildStdin, ChildStdout};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use termloop_platform::{Cancellation, CommandOutputTail, PipedProcess};

use termloop_domain::ProjectRunEnvironment;
use termloop_observability::{ContainerCommandRecord, ContainerRunRecord};

use super::arguments::{LABEL_RUN, LABEL_SERVER, PROXY_VARIABLES};
use super::proxy::{BUILT_PROXY_DOCKERFILE, BUILT_PROXY_IMAGE, RUN_PROXY_IMAGE_DEFAULT};
use super::{
    ContainerAnswer, ContainerCli, ContainerProgram, ContainerRuntime, INSPECT_TIMEOUT,
    bounded_output, lock,
};

/// Marks an image a setup made, with the hash of its text.
pub(super) const LABEL_ENVIRONMENT: &str = "dev.termloop.environment";
const IMAGE_PREFIX: &str = "termloop-env/";
const PULL_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const REMOVE_IMAGE_TIMEOUT: Duration = Duration::from_secs(60);
/// The proxy image has Perl, but no `df`.
const FREE_DISK: &str = include_str!("free_disk.pl");
/// Of a build's own words, which it writes to its standard error.
const BUILD_OUTPUT_MAX_BYTES: usize = 4 * 1_024 * 1_024;

/// Where the engine runs, which decides how it can be given more memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum EngineKind {
    DockerDesktop,
    /// Another virtual machine, on this computer or elsewhere.
    VirtualMachine,
    NativeLinux,
    Unknown,
}

/// What the engine's machine has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineMachine {
    pub kind: EngineKind,
    pub cpus: u32,
    pub memory_mb: u32,
    /// Where it keeps its images and volumes. `None` when that is not visible
    /// from here, as with an engine in a virtual machine.
    pub free_disk_mb: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvironmentImage {
    Ready,
    Absent,
    /// The name is taken by an image this server did not make.
    Foreign,
}

/// Why no image came of a setup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageFailure {
    RuntimeUnavailable,
    /// The engine's own disk is full.
    NoSpace,
    /// A registry did not hand an image out that it has; what it said.
    Download(String),
    /// It would have held more than a job may.
    TooLarge,
    /// The end of what the engine printed.
    Failed(String),
}

/// Calls that take long and can be given up end when the setup is called off
/// or out of time. Everything that cleans up still runs then.
struct LimitedCli {
    cli: Arc<dyn ContainerCli>,
    limits: SetupLimits,
    ends_at: Instant,
}

/// What a setup shares with the containers it uses.
#[derive(Clone, Default)]
pub(super) struct SetupLimits {
    pub(super) cancelled: Cancellation,
    /// How long its commands waited for memory, which costs it no time.
    pub(super) waited: Arc<Mutex<Duration>>,
}

impl LimitedCli {
    fn call_limited(
        &self,
        arguments: &[String],
        input: Option<&[u8]>,
        timeout: Duration,
        output_max_bytes: usize,
    ) -> Option<ContainerAnswer> {
        let limited = arguments.first().is_some_and(|verb| {
            matches!(verb.as_str(), "exec" | "build" | "pull" | "commit" | "cp")
        });
        if !limited {
            return self.cli.call(arguments, timeout, output_max_bytes);
        }
        let ends_at = self.ends_at + *lock(&self.limits.waited);
        let left = ends_at.saturating_duration_since(Instant::now());
        if left.is_zero() || self.limits.cancelled.is_cancelled() {
            return Some(ContainerAnswer::default());
        }
        self.cli.call_with(
            arguments,
            input,
            &self.limits.cancelled,
            timeout.min(left),
            output_max_bytes,
        )
    }
}

impl ContainerCli for LimitedCli {
    fn call(
        &self,
        arguments: &[String],
        timeout: Duration,
        output_max_bytes: usize,
    ) -> Option<ContainerAnswer> {
        self.call_limited(arguments, None, timeout, output_max_bytes)
    }

    fn call_with(
        &self,
        arguments: &[String],
        input: Option<&[u8]>,
        _cancelled: &Cancellation,
        timeout: Duration,
        output_max_bytes: usize,
    ) -> Option<ContainerAnswer> {
        self.call_limited(arguments, input, timeout, output_max_bytes)
    }

    fn converse(&self, arguments: &[String]) -> Option<(PipedProcess, ChildStdin, ChildStdout)> {
        self.cli.converse(arguments)
    }
}

impl ContainerRuntime {
    /// The same engine for one setup. `None` while it does not answer.
    pub fn limited(&self, cancelled: &Cancellation, ends_at: Instant) -> Option<Arc<Self>> {
        let server_id = self.swept_server_id()?;
        let limits = SetupLimits {
            cancelled: cancelled.clone(),
            ..SetupLimits::default()
        };
        Some(Arc::new(Self {
            program: self.program,
            cli: Arc::new(LimitedCli {
                cli: self.cli.clone(),
                limits: limits.clone(),
                ends_at,
            }),
            identity_path: self.identity_path.clone(),
            name_prefix: self.name_prefix,
            proxy_image: self.proxy_image.clone(),
            proxy_directory: self.proxy_directory.clone(),
            warn: self.warn.clone(),
            swept: Mutex::new(Some(server_id)),
            availability: Mutex::default(),
            shown: super::shown::Shown::default(),
            measures: self.measures.clone(),
            journals: self.journals.clone(),
            gate: self.gate.clone(),
            jobs: self.jobs.clone(),
            layer_support: self.layer_support.clone(),
            needs_proxy: self.needs_proxy.clone(),
            limits,
            registries: Mutex::default(),
        }))
    }

    /// What the engine last said it has, without asking it.
    pub fn known_machine(&self) -> Option<EngineMachine> {
        self.gate.machine()
    }

    /// Takes what [`Self::machine`] said. Without an answer the last counts.
    pub fn note_machine(&self, machine: Option<EngineMachine>) {
        self.gate.note_machine(machine);
    }

    /// Takes the first guess of what a run of the Project needs at most.
    pub fn note_memory_guess(&self, project_id: &str, mb: Option<u32>) {
        self.gate.note_guess(project_id, mb);
    }

    pub fn learn(&self, runs: &[ContainerRunRecord], commands: &[ContainerCommandRecord]) {
        runs.iter().for_each(|run| self.gate.learn_run(run));
        self.gate.learn_commands(commands);
    }

    pub fn command_memory(
        &self,
        environment: &ProjectRunEnvironment,
    ) -> (u32, Option<(u32, usize)>) {
        let expected_mb = self.gate.expected_of_project(environment);
        (expected_mb, self.gate.measured(environment))
    }

    /// Blocking. `None` when the engine does not say.
    pub fn machine(&self) -> Option<EngineMachine> {
        let format = match self.program {
            ContainerProgram::Docker => {
                "{{.NCPU}}\t{{.MemTotal}}\t{{.DockerRootDir}}\t{{.OperatingSystem}}"
            }
            ContainerProgram::Podman => {
                "{{.Host.CPUs}}\t{{.Host.MemTotal}}\t{{.Store.GraphRoot}}\t{{.Host.Distribution.Distribution}}"
            }
        };
        let answer = self
            .call(&["info", "--format", format], INSPECT_TIMEOUT)
            .filter(ContainerAnswer::success)?;
        let text = String::from_utf8(answer.stdout).ok()?;
        let mut facts = text.trim().split('\t');
        let cpus = facts.next()?.parse().ok()?;
        // An engine that does not answer has zero of everything.
        let memory = facts
            .next()?
            .parse()
            .ok()
            .filter(|bytes: &u64| *bytes > 0)?;
        let folder = facts.next().map(PathBuf::from).unwrap_or_default();
        let system = facts.next().unwrap_or_default();
        let is_here = folder.is_absolute() && folder.is_dir();
        Some(EngineMachine {
            kind: if system.contains("Docker Desktop") {
                EngineKind::DockerDesktop
            } else if is_here {
                EngineKind::NativeLinux
            } else if system.is_empty() {
                EngineKind::Unknown
            } else {
                EngineKind::VirtualMachine
            },
            cpus,
            memory_mb: u32::try_from(memory >> 20).ok()?,
            free_disk_mb: is_here
                .then(|| termloop_platform::free_disk_bytes(&folder))
                .flatten()
                .map(|bytes| bytes >> 20),
        })
    }

    /// Free where the engine keeps images and volumes. `None` when nothing can
    /// say so: the server's own disk may be quite another one. Blocking.
    pub fn free_disk_mb(&self, machine: EngineMachine) -> Option<u64> {
        if machine.free_disk_mb.is_some() {
            return machine.free_disk_mb;
        }
        let inside = self.free_disk_in_engine_mb();
        if machine.kind != EngineKind::DockerDesktop {
            return inside;
        }
        // Its disk is a file that grows on the computer's own, which can be
        // the fuller one.
        let outside = super::desktop_settings::desktop_disk_folder()
            .and_then(|folder: PathBuf| termloop_platform::free_disk_bytes(&folder))
            .map(|bytes| bytes >> 20);
        match (inside, outside) {
            (Some(inside), Some(outside)) => Some(inside.min(outside)),
            _ => None,
        }
    }

    /// Asks from a container that can do nothing else. It takes an image that
    /// is there already.
    pub(super) fn free_disk_in_engine_mb(&self) -> Option<u64> {
        let server_id = self.swept_server_id()?;
        let image = self.present_proxy_image().ok()??;
        let name = format!(
            "{}{}",
            self.name_prefix,
            termloop_platform::generate_uuid_v4()
        );
        let labels = [
            format!("{LABEL_SERVER}={server_id}"),
            format!("{LABEL_RUN}=free-disk"),
        ];
        let answer = self.call(
            &[
                "run",
                "--rm",
                "--pull=never",
                "--name",
                &name,
                "--label",
                &labels[0],
                "--label",
                &labels[1],
                "--network",
                "none",
                "--user",
                "10001:10001",
                "--cap-drop=ALL",
                "--security-opt=no-new-privileges",
                "--pids-limit",
                "32",
                "--memory",
                "64m",
                "--read-only",
                "--entrypoint",
                "perl",
                "--",
                image,
                "-e",
                FREE_DISK,
            ],
            INSPECT_TIMEOUT,
        );
        if !answer.as_ref().is_some_and(ContainerAnswer::success) {
            self.warn_of("the free disk of the engine is not known", answer.as_ref());
            self.remove(&name);
            return None;
        }
        let text = String::from_utf8(answer?.stdout).ok()?;
        Some(text.trim().parse::<u64>().ok()? >> 10)
    }

    /// What the image with this hash is called.
    pub fn environment_image_name(&self, hash: &str) -> Option<String> {
        let server_id = self.swept_server_id()?.to_ascii_lowercase();
        Some(format!("{IMAGE_PREFIX}{server_id}:{hash}"))
    }

    pub fn environment_image(&self, hash: &str) -> Option<EnvironmentImage> {
        let (server_id, name) = (self.swept_server_id()?, self.environment_image_name(hash)?);
        let format = format!(
            "{{{{index .Config.Labels \"{LABEL_SERVER}\"}}}}\t{{{{index .Config.Labels \"{LABEL_ENVIRONMENT}\"}}}}"
        );
        let answer = self.call(
            &["image", "inspect", "--format", &format, "--", &name],
            INSPECT_TIMEOUT,
        )?;
        match answer.code? {
            0 if String::from_utf8_lossy(&answer.stdout).trim()
                == format!("{server_id}\t{hash}") =>
            {
                Some(EnvironmentImage::Ready)
            }
            0 => Some(EnvironmentImage::Foreign),
            _ => String::from_utf8_lossy(&answer.stderr)
                .to_ascii_lowercase()
                .contains("no such image")
                .then_some(EnvironmentImage::Absent),
        }
    }

    /// Downloads the image of the hosts' proxy when it is not there, or makes
    /// it here when the engine cannot take the download.
    pub fn ensure_proxy_image(&self) -> Result<(), ImageFailure> {
        match self.present_proxy_image() {
            Ok(Some(_)) => return Ok(()),
            Ok(None) => {}
            Err(_) => return Err(ImageFailure::RuntimeUnavailable),
        }
        let answer = self
            .cli
            .call(
                &["pull", "--quiet", "--", &self.proxy_image].map(str::to_owned),
                PULL_TIMEOUT,
                BUILD_OUTPUT_MAX_BYTES,
            )
            .ok_or(ImageFailure::RuntimeUnavailable)?;
        if answer.success() {
            return Ok(());
        }
        let refused = ImageFailure::Download(printed(&answer));
        if self.proxy_image != RUN_PROXY_IMAGE_DEFAULT {
            return Err(refused);
        }
        let built = self
            .cli
            .call_with(
                &build_arguments(BUILT_PROXY_IMAGE, &[]),
                Some(BUILT_PROXY_DOCKERFILE.as_bytes()),
                &Cancellation::default(),
                PULL_TIMEOUT,
                BUILD_OUTPUT_MAX_BYTES,
            )
            .is_some_and(|answer| answer.success());
        if built { Ok(()) } else { Err(refused) }
    }

    /// The images setups of this server made. `None` when the engine does not
    /// say. Blocking.
    pub fn environment_images(&self) -> Option<Vec<String>> {
        // Before the first container there is no identity, and so no image.
        if let Ok(None) = termloop_platform::read_bounded_file_if_present(&self.identity_path, 128)
        {
            return Some(vec![]);
        }
        let server_id = self.swept_server_id()?;
        self.listed(
            &["image", "ls", "--format", "{{.Repository}}:{{.Tag}}"],
            &server_id,
            LABEL_ENVIRONMENT,
        )
    }

    /// Removes one of [`Self::environment_images`]. Blocking. The engine
    /// keeps one a container still uses.
    pub fn remove_environment_image(&self, name: &str) -> bool {
        let Some(hash) = self
            .environment_image_name("")
            .and_then(|start| name.strip_prefix(&start).map(str::to_owned))
        else {
            return false;
        };
        self.environment_image(&hash) == Some(EnvironmentImage::Ready)
            && self
                .call(&["image", "rm", "--", name], REMOVE_IMAGE_TIMEOUT)
                .is_some_and(|answer| answer.success())
    }
}

/// The end of what a build or a download printed.
pub(super) fn printed(answer: &ContainerAnswer) -> String {
    let bytes = if answer.stderr.is_empty() {
        &answer.stdout
    } else {
        &answer.stderr
    };
    // The output is for a page of text: its start says nothing about why.
    let start = bytes
        .len()
        .saturating_sub(super::RUN_SETUP_OUTPUT_MAX_BYTES - 1_024);
    let (text, _) = bounded_output(
        &bytes[start..],
        &CommandOutputTail::default(),
        super::RUN_SETUP_OUTPUT_MAX_BYTES,
    );
    text
}

/// The one command line that makes an image. The text comes on its standard
/// input. The program's configuration may name proxies, whose addresses can
/// hold a password; given as empty, they stay out of the build.
fn build_arguments(name: &str, labels: &[String]) -> Vec<String> {
    let mut arguments = [
        "build",
        "--pull=false",
        "--network",
        "default",
        "--tag",
        name,
    ]
    .map(str::to_owned)
    .to_vec();
    for label in labels {
        arguments.extend(["--label".into(), label.clone()]);
    }
    for variable in PROXY_VARIABLES {
        arguments.extend(["--build-arg".into(), format!("{variable}=")]);
    }
    arguments.push("-".into());
    arguments
}
