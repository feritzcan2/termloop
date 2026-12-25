//! Trying a Project's new environment once, in the container a run gets: the
//! same limits and network, and its cache read-only.

use std::sync::Arc;
use std::time::Duration;

use super::killed::Bounds;
use super::{
    CommandUser, ContainerRuntime, RUN_SETUP_OUTPUT_MAX_BYTES, RunContainer, RunContainerFailure,
    RunContainerRequest, lock,
};
use termloop_invocation::PlaybookEvaluatorSetupOutcome;

const PROBE_TIMEOUT: Duration = Duration::from_secs(60);
/// Tests that still run and pass after this long have shown that they work
/// here. Every run would wait for the rest, and nobody reads it.
const TESTS_SHOWN_AFTER: Duration = Duration::from_secs(3 * 60);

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
        test: Option<&str>,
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
        let mut result = container.try_out(probes, build, test);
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
        test: Option<&str>,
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
        let tries = |user: CommandUser, command: &str, at_most: Duration| {
            let timeout = at_most.min(self.time_left(&lock(&self.state)));
            let bounds = Bounds {
                timeout,
                // Room for the line that says how much was left out.
                output_max_bytes: RUN_SETUP_OUTPUT_MAX_BYTES - 1_024,
                gives_up: false,
            };
            self.execute_as(user, command, bounds)
                .map(|(code, output, _)| Tried {
                    command: command.to_owned(),
                    code,
                    output,
                })
                .map_err(gone)
        };
        let built = tries(CommandUser::Own, build, self.command_timeout())?;
        if built.code == Some(0)
            && let Some(test) = test
        {
            // As agents run tests later.
            let at_most = self.command_timeout().min(TESTS_SHOWN_AFTER);
            let tested = tries(CommandUser::OwnWithoutProxy, test, at_most)?;
            if tested.code.is_some_and(|code| code != 0) {
                return Ok(Some(tested));
            }
        }
        Ok(Some(built))
    }
}
