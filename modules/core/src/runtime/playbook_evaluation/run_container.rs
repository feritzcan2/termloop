//! The containers that run an evaluator's commands. The pull request's code
//! is untrusted, so it runs only here: in a container of its own for each
//! run, without any credential, with the commit mounted read-only and copied
//! to a private folder that goes away with it. The agent itself stays outside.
//!
//! Core drives an OCI command line program and never its socket API. Every
//! value reaches it as one argument of an argument vector; nothing passes a
//! shell on the server. All calls block, so none is made under the core lock.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use termloop_domain::{ProjectRunEnvironment, RunNetwork};
use termloop_platform::{CommandOutputTail, CommandRequest, CommandTermination};

pub(crate) mod changed_files;

use super::run_commands::{RUN_CONTAINER_FAILED, RUN_IMAGE_MISSING};
use super::run_output::{bounded_output, split};

/// What a command's output may add to the agent's context.
pub const RUN_OUTPUT_MAX_BYTES: usize = 32 * 1_024;
/// The output of all setup commands together, which is part of the prompt.
pub const RUN_SETUP_OUTPUT_MAX_BYTES: usize = 8 * 1_024;
pub const RUN_COMMAND_MAX_BYTES: usize = 8 * 1_024;
/// Commands one run may ask for. Setup commands do not count.
pub const RUN_COMMANDS_MAX: u32 = 60;
/// Kept free at the end of a run, so the agent can still report.
pub const RUN_REPORT_RESERVE: Duration = Duration::from_secs(60);
pub const RUN_PIDS_MAX: u32 = 1_024;
/// How long a started container may exist beyond its run's total time before
/// it ends by itself, should the daemon no longer be there to remove it.
const CONTAINER_LIFETIME_GRACE: Duration = Duration::from_secs(10 * 60);

const AVAILABILITY_TIMEOUT: Duration = Duration::from_secs(5);
/// How long one availability answer is reused.
const AVAILABILITY_REUSED_FOR: Duration = Duration::from_secs(5);
const INSPECT_TIMEOUT: Duration = Duration::from_secs(10);
const CREATE_TIMEOUT: Duration = Duration::from_secs(60);
const COPY_TIMEOUT: Duration = Duration::from_secs(3 * 60);
const KILL_TIMEOUT: Duration = Duration::from_secs(15);
const REMOVE_TIMEOUT: Duration = Duration::from_secs(30);
const REMOVE_ATTEMPTS: usize = 3;
/// Bounds the program's own answers: identifiers and error text.
const ANSWER_MAX_BYTES: usize = 64 * 1_024;

const LABEL_SERVER: &str = "dev.termloop.server";
const LABEL_RUN: &str = "dev.termloop.run";
const LABEL_PROJECT: &str = "dev.termloop.project";
const NAME_PREFIX: &str = "termloop-run-";
const HOME: &str = "/home/termloop";
/// Used when the checkout's owner is root or unknown; never root.
const FALLBACK_USER: u32 = 10_001;
const SERVER_IDENTITY_FILE: &str = "run-container-server-id";

/// The container's first process. It outlives every command, a killed one
/// included, and ends the container by itself after `$1` seconds.
const KEEPALIVE: &str =
    r#"end=$(($(date +%s) + $1)); while [ "$(date +%s)" -lt "$end" ]; do sleep 5 & wait; done"#;
/// Copies the commit. `.git` only points at a folder on the server. A login
/// shell resets `PATH` in many images, so the image's own is put back.
const COPY: &str = r#"cp -RP /source/. /workspace/ && rm -rf /workspace/.git && printf '%s' "$PATH" > "$HOME/.image-path" && printf '%s\n' 'PATH=$(cat "$HOME/.image-path")' 'export PATH' > "$HOME/.profile""#;
/// Both output streams in the order they were written. What the container
/// program itself says then stands alone on its standard error.
const EXECUTE: &str = r#"exec sh -lc "$1" 2>&1"#;
/// Every process but the first one and this shell.
const KILL_ALL: &str = "kill -9 -1 || true";

/// Every spelling of a proxy variable. The container program may fill them
/// from its own configuration unless they are given.
const PROXY_VARIABLES: [&str; 10] = [
    "HTTP_PROXY",
    "http_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "FTP_PROXY",
    "ftp_proxy",
    "NO_PROXY",
    "no_proxy",
    "ALL_PROXY",
    "all_proxy",
];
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

/// Why a run got no container.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunContainerFailure {
    RuntimeUnavailable,
    ImageMissing,
    CreateFailed,
    CopyFailed,
}

impl RunContainerFailure {
    /// The typed wait reason of the step.
    pub(crate) fn reason(self) -> &'static str {
        match self {
            Self::RuntimeUnavailable => CONTAINER_RUNTIME_UNAVAILABLE,
            Self::ImageMissing => RUN_IMAGE_MISSING,
            Self::CreateFailed | Self::CopyFailed => RUN_CONTAINER_FAILED,
        }
    }
}

pub(crate) const CONTAINER_RUNTIME_UNAVAILABLE: &str = "containerRuntimeUnavailable";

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
}

impl ContainerCli for HostCli {
    fn call(
        &self,
        arguments: &[String],
        timeout: Duration,
        output_max_bytes: usize,
    ) -> Option<ContainerAnswer> {
        let (head_max, tail_max) = split(output_max_bytes);
        let mut request = CommandRequest::new(self.path()?)
            .args(arguments)
            .timeout(timeout)
            .output_limit(head_max);
        for variable in ENGINE_VARIABLES {
            if let Some(value) = std::env::var_os(variable) {
                request = request.environment(variable, value);
            }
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
}

/// This server's access to its container engine.
pub struct ContainerRuntime {
    program: ContainerProgram,
    cli: Arc<dyn ContainerCli>,
    identity_path: PathBuf,
    /// Set once the containers an earlier daemon left behind are gone. No
    /// container starts before, so the sweep can never meet a live one.
    swept: Mutex<Option<String>>,
    availability: Mutex<Option<(Instant, ContainerRuntimeState)>>,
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

    pub(crate) fn with_cli(
        program: ContainerProgram,
        state_directory: &Path,
        cli: Arc<dyn ContainerCli>,
    ) -> Self {
        Self {
            program,
            cli,
            identity_path: state_directory.join(SERVER_IDENTITY_FILE),
            swept: Mutex::default(),
            availability: Mutex::default(),
        }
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

    /// Removes the containers an earlier daemon of this server left behind.
    /// A server that never started one has no identity and asks nothing.
    pub fn sweep_orphans(&self) -> bool {
        match termloop_platform::read_bounded_file_if_present(&self.identity_path, 128) {
            Ok(None) => true,
            _ => self.swept_server_id().is_some(),
        }
    }

    /// This server's identity, once its orphans are gone.
    fn swept_server_id(&self) -> Option<String> {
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

    fn remove_labelled(&self, server_id: &str) -> Option<()> {
        let server = format!("label={LABEL_SERVER}={server_id}");
        let run = format!("label={LABEL_RUN}");
        let listed = self.call(
            &[
                "ps",
                "--all",
                "--quiet",
                "--no-trunc",
                "--filter",
                &server,
                "--filter",
                &run,
            ],
            INSPECT_TIMEOUT,
        )?;
        if !listed.success() {
            return None;
        }
        let listed = String::from_utf8(listed.stdout).ok()?;
        for id in listed.lines().map(str::trim).filter(|id| !id.is_empty()) {
            if !id.bytes().all(|byte| byte.is_ascii_hexdigit()) || !self.remove(id) {
                return None;
            }
        }
        Some(())
    }

    fn remove(&self, container: &str) -> bool {
        (0..REMOVE_ATTEMPTS).any(|_| {
            self.call(
                &["rm", "--force", "--volumes", "--", container],
                REMOVE_TIMEOUT,
            )
            .is_some_and(|answer| {
                answer.success()
                    || String::from_utf8_lossy(&answer.stderr)
                        .to_ascii_lowercase()
                        .contains("no such container")
            })
        })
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
    /// leaves no container behind; a failed setup command is only reported.
    pub fn start(
        self: &Arc<Self>,
        request: &RunContainerRequest,
    ) -> Result<PreparedRun, RunContainerFailure> {
        let server_id = self
            .swept_server_id()
            .ok_or(RunContainerFailure::RuntimeUnavailable)?;
        match self.call(
            &[
                "image",
                "inspect",
                "--format",
                "{{.Id}}",
                "--",
                &request.environment.image,
            ],
            INSPECT_TIMEOUT,
        ) {
            Some(answer) if answer.success() => {}
            Some(ContainerAnswer { code: Some(_), .. }) => {
                return Err(RunContainerFailure::ImageMissing);
            }
            _ => return Err(RunContainerFailure::RuntimeUnavailable),
        }
        let name = format!("{NAME_PREFIX}{}", termloop_platform::generate_uuid_v4());
        let arguments = create_arguments(self.program, &server_id, &name, request)
            .ok_or(RunContainerFailure::CreateFailed)?;
        let created = self
            .cli
            .call(&arguments, CREATE_TIMEOUT, ANSWER_MAX_BYTES)
            .is_some_and(|answer| answer.success());
        if !created {
            // A failed or slow answer does not say that nothing was created.
            self.remove(&name);
            return Err(RunContainerFailure::CreateFailed);
        }
        let copied = self
            .call(&["exec", "--", &name, "sh", "-c", COPY], COPY_TIMEOUT)
            .is_some_and(|answer| answer.success());
        if !copied {
            self.remove(&name);
            return Err(RunContainerFailure::CopyFailed);
        }
        let total = Duration::from_secs(request.environment.total_seconds.into());
        let container = Arc::new(RunContainer {
            runtime: self.clone(),
            name,
            environment: request.environment.clone(),
            ends_at_epoch_ms: termloop_platform::current_epoch_ms()
                .saturating_add(total.as_millis() as u64),
            ends_at: Instant::now() + total,
            state: Mutex::default(),
        });
        let setup = container.set_up();
        Ok(PreparedRun { container, setup })
    }
}

/// What one run's container is made from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunContainerRequest {
    pub run_id: String,
    pub environment: ProjectRunEnvironment,
    /// The pooled checkout, mounted read-only.
    pub source: PathBuf,
}

/// The one command line that creates a container. `None` when the checkout's
/// path cannot be written as a mount.
fn create_arguments(
    program: ContainerProgram,
    server_id: &str,
    name: &str,
    request: &RunContainerRequest,
) -> Option<Vec<String>> {
    let environment = &request.environment;
    let source = request.source.to_str().filter(|path| {
        // The mount is one comma-separated record.
        request.source.is_absolute()
            && !path
                .chars()
                .any(|character| matches!(character, ',' | '"') || character.is_control())
    })?;
    let memory = format!("{}m", environment.memory_mb);
    // The folders live in memory and count towards its limit, which bounds
    // them together. Each one's own bound keeps a full disk an error the
    // command sees instead of the end of its processes.
    let folder = |path: &str, parts: u32| {
        let copy_up = match program {
            ContainerProgram::Docker => "",
            ContainerProgram::Podman => ",notmpcopyup",
        };
        format!(
            "{path}:rw,exec,nosuid,nodev,size={}m,mode=1777{copy_up}",
            environment.memory_mb / parts
        )
    };
    let lifetime = Duration::from_secs(environment.total_seconds.into()) + CONTAINER_LIFETIME_GRACE;
    let mut arguments = vec![
        "run".to_owned(),
        "--detach".into(),
        "--rm".into(),
        "--pull=never".into(),
        "--name".into(),
        name.into(),
        "--label".into(),
        format!("{LABEL_SERVER}={server_id}"),
        "--label".into(),
        format!("{LABEL_RUN}={}", request.run_id),
        "--label".into(),
        format!("{LABEL_PROJECT}={}", environment.project_id),
        "--network".into(),
        match environment.network {
            RunNetwork::None => "none",
            RunNetwork::Open => "bridge",
        }
        .into(),
        "--user".into(),
        container_user(termloop_platform::path_owner(&request.source)),
        "--cap-drop=ALL".into(),
        "--security-opt=no-new-privileges".into(),
        "--pids-limit".into(),
        RUN_PIDS_MAX.to_string(),
        "--memory".into(),
        memory.clone(),
        "--memory-swap".into(),
        memory,
        "--cpus".into(),
        environment.cpus.to_string(),
        "--read-only".into(),
        "--tmpfs".into(),
        folder("/workspace", 2),
        "--tmpfs".into(),
        folder(HOME, 2),
        "--tmpfs".into(),
        folder("/tmp", 4),
        "--mount".into(),
        format!("type=bind,source={source},target=/source,readonly"),
        "--workdir".into(),
        "/workspace".into(),
        "--env".into(),
        format!("HOME={HOME}"),
        "--env".into(),
        "CI=1".into(),
    ];
    for variable in PROXY_VARIABLES {
        arguments.extend(["--env".into(), format!("{variable}=")]);
    }
    if program == ContainerProgram::Podman {
        arguments.extend([
            // The mounted checkout keeps its owner for the user above.
            "--userns=keep-id".into(),
            // Without it the program adds unbounded writable folders.
            "--read-only-tmpfs=false".into(),
        ]);
    }
    arguments.extend([
        "--no-healthcheck".into(),
        "--entrypoint".into(),
        "sh".into(),
        "--".into(),
        environment.image.clone(),
        "-c".into(),
        KEEPALIVE.into(),
        "termloop".into(),
        lifetime.as_secs().to_string(),
    ]);
    Some(arguments)
}

/// Commands run as the checkout's owner, who can read it, and never as root.
fn container_user(owner: Option<(u32, u32)>) -> String {
    match owner {
        Some((user, group)) if user != 0 => {
            format!("{user}:{}", if group == 0 { user } else { group })
        }
        _ => format!("{FALLBACK_USER}:{FALLBACK_USER}"),
    }
}

/// A container ready for its evaluator, with how its setup went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedRun {
    pub container: Arc<RunContainer>,
    pub setup: Vec<termloop_invocation::PlaybookEvaluatorSetupCommand>,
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

/// Why a command did not run. Fixed text the agent reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RunCommandRefusal {
    #[error(
        "Commands are not available to this run: its Team agent needs the Run commands permission, its Project an enabled run environment, and the run its container."
    )]
    NotAvailable,
    #[error("Another command of this run is still running. Run one command at a time.")]
    Busy,
    #[error("This run has used all its commands. Report what you know.")]
    CommandLimit,
    #[error("This run has no time left for commands. Report what you know now.")]
    TimeLimit,
    #[error(
        "The run's container is gone, so nothing can run in it any more. Report what you know and say so."
    )]
    ContainerGone,
}

#[derive(Default)]
struct RunState {
    busy: bool,
    closed: bool,
    commands: u32,
}

/// One run's container. Only that run's evaluation holds it.
pub struct RunContainer {
    runtime: Arc<ContainerRuntime>,
    name: String,
    environment: ProjectRunEnvironment,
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
    pub(crate) fn environment(&self) -> &ProjectRunEnvironment {
        &self.environment
    }

    /// What the evaluator is told about it.
    pub(crate) fn evaluator_context(
        &self,
        setup: &[termloop_invocation::PlaybookEvaluatorSetupCommand],
    ) -> termloop_invocation::PlaybookEvaluatorRunEnvironment {
        termloop_invocation::PlaybookEvaluatorRunEnvironment {
            network: self.environment.network,
            memory_mb: self.environment.memory_mb,
            command_timeout_seconds: self.environment.command_timeout_seconds,
            commands_max: RUN_COMMANDS_MAX,
            setup: setup.to_vec(),
        }
    }

    /// When the run's total time is over.
    pub(crate) fn ends_at_epoch_ms(&self) -> u64 {
        self.ends_at_epoch_ms
    }

    /// No container of this run can exist any more, even when nothing could
    /// be asked: it ends by itself.
    pub(crate) fn has_ended_by_itself(&self) -> bool {
        self.ends_at.elapsed() > CONTAINER_LIFETIME_GRACE
    }

    fn set_up(&self) -> Vec<termloop_invocation::PlaybookEvaluatorSetupCommand> {
        use termloop_invocation::PlaybookEvaluatorSetupOutcome as Outcome;
        let commands = &self.environment.setup_commands;
        let output_max_bytes = RUN_SETUP_OUTPUT_MAX_BYTES / commands.len().max(1);
        // Setup may use half of the run; the rest is for the agent.
        let ends_at =
            Instant::now() + Duration::from_secs(self.environment.total_seconds.into()) / 2;
        commands
            .iter()
            .map(|command| {
                let left = ends_at.saturating_duration_since(Instant::now());
                let ran = (left >= Duration::from_secs(1))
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

    /// Runs one command of the agent. Blocking, for at most the Project's
    /// time per command.
    pub fn run_command(
        &self,
        command: &str,
        timeout_seconds: Option<u32>,
    ) -> Result<RunCommandOutput, RunCommandRefusal> {
        let timeout = {
            let mut state = lock(&self.state);
            if state.closed {
                return Err(RunCommandRefusal::ContainerGone);
            }
            if state.busy {
                return Err(RunCommandRefusal::Busy);
            }
            if state.commands >= RUN_COMMANDS_MAX {
                return Err(RunCommandRefusal::CommandLimit);
            }
            let left = self.time_left();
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
        let ran = self.execute(command, timeout, RUN_OUTPUT_MAX_BYTES);
        let mut state = lock(&self.state);
        state.busy = false;
        let (exit_code, output, output_bytes_left_out) = ran?;
        Ok(RunCommandOutput {
            exit_code,
            timed_out: exit_code.is_none(),
            output,
            output_bytes_left_out,
            commands_left: RUN_COMMANDS_MAX.saturating_sub(state.commands),
            seconds_left: self.time_left().as_secs(),
        })
    }

    fn time_left(&self) -> Duration {
        self.ends_at
            .saturating_duration_since(Instant::now())
            .saturating_sub(RUN_REPORT_RESERVE)
    }

    /// The exit code, or `None` once the time was up and the command killed.
    fn execute(
        &self,
        command: &str,
        timeout: Duration,
        output_max_bytes: usize,
    ) -> Result<(Option<i32>, String, u64), RunCommandRefusal> {
        let arguments = [
            "exec",
            "--workdir",
            "/workspace",
            "--",
            &self.name,
            "sh",
            "-c",
            EXECUTE,
            "termloop",
            command,
        ]
        .map(str::to_owned);
        let Some(answer) = self.runtime.cli.call(&arguments, timeout, output_max_bytes) else {
            self.close_and_remove();
            return Err(RunCommandRefusal::ContainerGone);
        };
        match answer.code {
            None => self.kill_commands(),
            // The command's own output never reaches this stream, so only a
            // container program that could not run it speaks here.
            Some(code) if code != 0 && !answer.stderr.is_empty() && !self.is_running() => {
                self.close_and_remove();
                return Err(RunCommandRefusal::ContainerGone);
            }
            Some(_) => {}
        }
        let (output, left_out) =
            bounded_output(&answer.stdout, &answer.stdout_tail, output_max_bytes);
        Ok((answer.code, output, left_out))
    }

    /// Stopping the container program leaves the command running inside. If
    /// it cannot be killed there, the container goes, and with it every
    /// further command of this run.
    fn kill_commands(&self) {
        let killed = self
            .runtime
            .call(
                &["exec", "--", &self.name, "sh", "-c", KILL_ALL],
                KILL_TIMEOUT,
            )
            .is_some_and(|answer| answer.success());
        if !killed {
            self.close_and_remove();
        }
    }

    fn is_running(&self) -> bool {
        self.runtime
            .call(
                &[
                    "inspect",
                    "--type",
                    "container",
                    "--format",
                    "{{.State.Running}}",
                    "--",
                    &self.name,
                ],
                INSPECT_TIMEOUT,
            )
            .is_some_and(|answer| answer.success() && answer.stdout.starts_with(b"true"))
    }

    fn close_and_remove(&self) {
        self.close();
        self.runtime.remove(&self.name);
    }

    /// Refuses every further command. Does not block on a running one.
    pub(crate) fn close(&self) {
        lock(&self.state).closed = true;
    }

    /// Removes the container. False when that could not be confirmed.
    pub(crate) fn remove(&self) -> bool {
        self.close();
        self.runtime.remove(&self.name)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
pub(crate) mod tests;
