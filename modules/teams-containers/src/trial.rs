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
pub struct Probe {
    pub command: String,
    pub says: String,
}

/// A command of the Project. `code` is `None` when it did not end in time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tried {
    pub command: String,
    pub code: Option<i32>,
    pub output: String,
    pub seen: Seen,
}

/// What a build and its tests really did, beside ending well.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Seen {
    /// Runtimes for another processor that something was built for. It does
    /// not load here.
    pub foreign_runtimes: Vec<String>,
    /// The build's own `dotnet test` found no test to run.
    pub build_ran_no_test: bool,
    /// The same of the test command.
    pub test_ran_no_test: bool,
}

/// Whether tests of .NET ended well only because there were none.
fn ran_no_test(command: &str, output: &str) -> bool {
    let counted = |label: &str| {
        output.split(label).skip(1).any(|rest| {
            let rest = rest.trim_start();
            let digits = rest.bytes().take_while(u8::is_ascii_digit);
            digits.into_iter().any(|digit| digit != b'0')
        })
    };
    command.contains("dotnet ")
        && ["No test is available", "No test matches"]
            .iter()
            .any(|none| output.contains(none))
        && !["Passed:", "Total tests:", "succeeded:"]
            .iter()
            .any(|label| counted(label))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrialFailure {
    Container(RunContainerFailure),
    /// A tool did not answer as it should; what it said instead.
    Tool(String),
    /// A setup command did not work, so no run would have the dependencies.
    Install(String),
}

pub struct Trial {
    /// The Project's own build, when it has one.
    pub result: Result<Option<Tried>, TrialFailure>,
    /// Its commands could use a Docker of its own.
    pub had_docker: bool,
    /// The container, when it could not be removed.
    pub leftover: Option<Arc<RunContainer>>,
}

impl ContainerRuntime {
    /// Blocking, for at most the request's time.
    pub fn try_out(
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
                    seen: Seen::default(),
                })
                .map_err(gone)
        };
        let mut built = tries(CommandUser::Own, build, self.command_timeout())?;
        if built.code == Some(0)
            && let Some(test) = test
        {
            // As agents run tests later.
            let at_most = self.command_timeout().min(TESTS_SHOWN_AFTER);
            let tested = tries(CommandUser::OwnWithoutProxy, test, at_most)?;
            if tested.code.is_some_and(|code| code != 0) {
                return Ok(Some(tested));
            }
            built.seen.test_ran_no_test = ran_no_test(test, &tested.output);
        }
        if built.code == Some(0) {
            built.seen.build_ran_no_test = ran_no_test(build, &built.output);
            // Project files are the next best to go by.
            built.seen.foreign_runtimes = self
                .built_for_others()
                .unwrap_or_else(|| self.platform().foreign_runtimes);
        }
        Ok(Some(built))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tests_that_found_nothing_to_run_are_not_taken_for_tests() {
        const NONE: &str = "No test is available in /workspace/bin/A.Tests.dll. Make sure that";
        const PASSED: &str =
            "Passed!  - Failed:     0, Passed:    12, Skipped:     0, Total:    12";
        let test = "dotnet test App.sln -c Release";
        assert!(ran_no_test(test, NONE));
        assert!(ran_no_test(
            test,
            "No test matches the given testcase filter `x`\nPassed:   0"
        ));
        assert!(!ran_no_test(test, &format!("{NONE}\n{PASSED}")));
        assert!(!ran_no_test(test, PASSED));
        assert!(!ran_no_test(test, ""));
        assert!(!ran_no_test("npm test", NONE));
    }
}
