//! How a setup ends without an environment, and what people and its agent are
//! told of that.

use termloop_domain::{
    EnvironmentBuild, EnvironmentBuildOutcome, EnvironmentSetupFailure as Failure,
};
use termloop_teams_containers::RunContainerFailure;
use termloop_teams_containers::images::ImageFailure;
use termloop_teams_containers::run_output::{condensed, without_secrets};
use termloop_teams_containers::trial::Tried;

use crate::package_registries::RegistryNeed;
use crate::runtime::playbook_evaluation::environment_setup::agent::Judged;

/// Of what a failed command printed, for people.
const KEPT_OUTPUT_MAX_BYTES: usize = 4 * 1_024;

pub(in crate::runtime::playbook_evaluation::environment_setup) enum Ended {
    Cancelled,
    Failed(Failure, Option<String>),
    /// The packages are behind a password.
    Registry(RegistryNeed, Option<String>),
}

impl From<Failure> for Ended {
    fn from(failure: Failure) -> Self {
        Self::Failed(failure, None)
    }
}

impl Ended {
    /// Whether another setup could do better, and not another time.
    pub(super) fn is_of_the_project(&self) -> bool {
        match self {
            // An agent has no password either.
            Self::Cancelled | Self::Registry(..) => false,
            Self::Failed(failure, _) => matches!(
                failure,
                Failure::ImageFailed
                    | Failure::CacheFailed
                    | Failure::InstallFailed
                    | Failure::ToolFailed
                    | Failure::BuildFailed
                    | Failure::DiskLimit
            ),
        }
    }

    /// The same for the agent whose submission it was.
    pub(super) fn told(&self) -> Judged {
        let (reason, output) = match self {
            Self::Failed(failure, output) => (
                match failure {
                    Failure::ImageFailed => "script failed in a clean container.",
                    Failure::CacheFailed => "A command of fetchCommands failed.",
                    Failure::InstallFailed => "A command of setupCommands failed.",
                    Failure::BuildFailed => {
                        "checkCommand or testCommand did not end with 0; output starts with the one."
                    }
                    Failure::DiskLimit => "It needs more disk space than a run may use.",
                    _ => "The image lost its usual tools: git does not answer.",
                },
                output,
            ),
            Self::Cancelled | Self::Registry(..) => ("The setup is over.", &None),
        };
        Judged::Refused {
            reason: reason.into(),
            output: output.clone(),
        }
    }
}

/// Of an agent that ended without one that works, with what its last
/// submission failed with.
pub(super) fn gave_up(last: Option<Ended>) -> Ended {
    match last {
        Some(Ended::Failed(_, output)) => Ended::Failed(Failure::AgentGaveUp, output),
        _ => Failure::AgentGaveUp.into(),
    }
}

pub(super) fn image_failed(failure: ImageFailure, otherwise: Failure) -> Ended {
    match failure {
        ImageFailure::RuntimeUnavailable => Failure::ContainerRuntimeUnavailable.into(),
        ImageFailure::NoSpace => Failure::NoSpace.into(),
        ImageFailure::TooLarge => Failure::DiskLimit.into(),
        ImageFailure::Download(output) => Ended::Failed(Failure::DownloadFailed, kept(&output)),
        ImageFailure::Failed(output) => Ended::Failed(otherwise, kept(&output)),
    }
}

pub(super) fn container_failed(failure: RunContainerFailure) -> Failure {
    match failure {
        RunContainerFailure::RuntimeUnavailable => Failure::ContainerRuntimeUnavailable,
        RunContainerFailure::DiskLimit => Failure::DiskLimit,
        _ => Failure::ContainerFailed,
    }
}

pub(super) fn build_of(tried: Tried) -> EnvironmentBuild {
    let outcome = match tried.code {
        Some(0) => EnvironmentBuildOutcome::Succeeded,
        Some(_) => EnvironmentBuildOutcome::Failed,
        None => EnvironmentBuildOutcome::TimedOut,
    };
    EnvironmentBuild {
        command: tried.command,
        output: (outcome != EnvironmentBuildOutcome::Succeeded)
            .then(|| kept(&tried.output))
            .flatten(),
        outcome,
    }
}

const WITHHELD: &str = "The output may hold a secret, so it is not kept.";

/// What tells why it failed in `output`, without the lines that look like they
/// hold a secret.
pub(in crate::runtime::playbook_evaluation::environment_setup) fn kept(
    output: &str,
) -> Option<String> {
    let Some(text) = without_secrets(output) else {
        return Some(WITHHELD.into());
    };
    let kept = condensed(&text, KEPT_OUTPUT_MAX_BYTES);
    (!kept.is_empty()).then_some(kept)
}
