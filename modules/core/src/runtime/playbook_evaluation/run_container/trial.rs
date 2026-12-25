//! Trying a Project's new environment once, in the container a run gets: the
//! same limits and network, and its cache read-only.

use std::sync::Arc;
use std::time::Duration;

use super::{
    ContainerRuntime, RUN_SETUP_OUTPUT_MAX_BYTES, RunContainer, RunContainerFailure,
    RunContainerRequest, lock,
};
use termloop_invocation::PlaybookEvaluatorSetupOutcome;

const PROBE_TIMEOUT: Duration = Duration::from_secs(60);

/// A command that must answer with something.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Probe {
    pub(crate) command: String,
    pub(crate) says: String,
}

/// A command of the Project. `code` is `None` when it did not end in time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Tried {
    pub(crate) command: String,
    pub(crate) code: Option<i32>,
    pub(crate) output: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TrialFailure {
    Container(RunContainerFailure),
    /// A tool did not answer as it should; what it said instead.
    Tool(String),
    /// A setup command did not work, so no run would have the dependencies.
    Install(String),
}

pub(crate) struct Trial {
    /// The Project's own build, when it has one.
    pub(crate) result: Result<Option<Tried>, TrialFailure>,
    /// Its commands could use a Docker of its own.
    pub(crate) had_docker: bool,
    /// The container, when it could not be removed.
    pub(crate) leftover: Option<Arc<RunContainer>>,
}

impl ContainerRuntime {
    /// Blocking, for at most the request's time.
    pub(crate) fn try_out(
        self: &Arc<Self>,
        request: &RunContainerRequest,
        probes: &[Probe],
        build: Option<&str>,
    ) -> Trial {
        let container = match self.create(request) {
            Ok(container) => container,
            Err(failure) => {
                return Trial {
                    result: Err(TrialFailure::Container(failure)),
                    had_docker: false,
                    leftover: None,
                };
            }
        };
        let had_docker = container.has_docker();
        let mut result = container.try_out(probes, build);
        if container.is_over_disk_budget() {
            result = Err(TrialFailure::Container(RunContainerFailure::DiskLimit));
        }
        Trial {
            result,
            had_docker,
            leftover: (!container.remove()).then_some(container),
        }
    }
}

impl RunContainer {
    fn try_out(
        &self,
        probes: &[Probe],
        build: Option<&str>,
    ) -> Result<Option<Tried>, TrialFailure> {
        let gone = |_| TrialFailure::Container(RunContainerFailure::CreateFailed);
        for probe in probes {
            let (code, output, _) = self
                .execute(
                    &probe.command,
                    PROBE_TIMEOUT,
                    RUN_SETUP_OUTPUT_MAX_BYTES / 2,
                )
                .map_err(gone)?;
            if code != Some(0) || !output.contains(&probe.says) {
                return Err(TrialFailure::Tool(format!("{}\n{output}", probe.command)));
            }
        }
        for command in self.set_up() {
            let ended = match command.outcome {
                PlaybookEvaluatorSetupOutcome::Exited(0) => continue,
                PlaybookEvaluatorSetupOutcome::Exited(_) => "",
                PlaybookEvaluatorSetupOutcome::TimedOut | PlaybookEvaluatorSetupOutcome::NotRun => {
                    "\nIt did not end in time."
                }
            };
            return Err(TrialFailure::Install(format!(
                "{}\n{}{ended}",
                command.command, command.output
            )));
        }
        let Some(build) = build else {
            return Ok(None);
        };
        let timeout = self
            .command_timeout()
            .min(self.time_left(&lock(&self.state)));
        // Room for the line that says how much was left out.
        let (code, output, _) = self
            .execute(build, timeout, RUN_SETUP_OUTPUT_MAX_BYTES - 1_024)
            .map_err(gone)?;
        Ok(Some(Tried {
            command: build.to_owned(),
            code,
            output,
        }))
    }
}
