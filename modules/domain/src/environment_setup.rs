//! How the newest setup by button of a Project's run environment went. What
//! it may leave behind is a [`crate::ProjectRunEnvironment`]; this is only
//! what people are shown.

use serde::{Deserialize, Serialize};

use crate::{
    PlaybookRunCommands, RUN_SETUP_COMMAND_MAX_BYTES, RunEnvironmentSource,
    is_unsafe_display_character,
};

/// The end of what one failed command printed.
pub const ENVIRONMENT_SETUP_OUTPUT_MAX_BYTES: usize = 8 * 1_024;
pub const ENVIRONMENT_SETUP_TOOLS_MAX: usize = 20;
pub const ENVIRONMENT_SETUP_FOUND_IN_MAX_BYTES: usize = 300;

/// What a setup can install.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EnvironmentTool {
    Node,
    Npm,
    Pnpm,
    Yarn,
    Rust,
    Python,
    Pip,
    Uv,
    Go,
    Dotnet,
    Java,
    Maven,
    Gradle,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstalledTool {
    pub name: EnvironmentTool,
    pub version: String,
    /// The file that said so. `None` for a default of ours.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub found_in: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EnvironmentSetupState {
    Running,
    Succeeded,
    Failed,
    Cancelled,
    Interrupted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EnvironmentSetupStep {
    /// An agent works out how the Project is built.
    Agent,
    Image,
    Cache,
    Trial,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EnvironmentSetupFailure {
    ContainerRuntimeUnavailable,
    /// The proxy's image.
    DownloadFailed,
    ImageFailed,
    RepositoryUnreadable,
    CacheFailed,
    /// A tool did not answer with its version.
    ToolFailed,
    ContainerFailed,
    DiskLimit,
    TimedOut,
    /// Somebody changed the environment meanwhile.
    ConfigurationChanged,
    /// A command that lays the dependencies out for each run did not work.
    InstallFailed,
    /// The Project's own build did not work.
    BuildFailed,
    /// A package registry wants a password that no admin gave yet.
    RegistryPasswordNeeded,
    /// It does not take the one an admin gave.
    RegistryPasswordRejected,
    /// The engine's disk is full.
    NoSpace,
    /// The server has no recipe for what the repository names.
    NotRecognised,
    /// No agent that may set environments up is there.
    AgentUnavailable,
    /// The agent ended without anything that worked.
    AgentGaveUp,
    /// The server stopped in the middle of it too often.
    Interrupted,
}

impl EnvironmentSetupFailure {
    /// Only an admin can help: nobody else has the password.
    pub fn is_of_a_registry(self) -> bool {
        matches!(
            self,
            Self::RegistryPasswordNeeded | Self::RegistryPasswordRejected
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EnvironmentBuildOutcome {
    Succeeded,
    Failed,
    TimedOut,
}

/// The Project's own build in its new environment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnvironmentBuild {
    pub command: String,
    pub outcome: EnvironmentBuildOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnvironmentSetup {
    pub project_id: String,
    pub state: EnvironmentSetupState,
    pub step: EnvironmentSetupStep,
    pub started_at_epoch_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at_epoch_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<EnvironmentSetupFailure>,
    /// Of the command that failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    pub tools: Vec<InstalledTool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<EnvironmentBuild>,
    /// What it tries. `None` for one an admin pressed for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<RunEnvironmentSource>,
    /// Of the agent that works it out, once there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_run: Option<EnvironmentSetupAgentRun>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnvironmentSetupAgentRun {
    pub id: String,
    pub started_at_epoch_ms: u64,
    /// Once it is over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commands: Option<PlaybookRunCommands>,
}

pub(crate) fn valid_output(output: &str) -> bool {
    output.len() <= ENVIRONMENT_SETUP_OUTPUT_MAX_BYTES && !output.contains('\0')
}

impl EnvironmentSetup {
    pub fn is_valid(&self) -> bool {
        let shown = |text: &str, max: usize| {
            !text.is_empty() && text.len() <= max && !text.chars().any(is_unsafe_display_character)
        };
        let printed =
            |output: &Option<String>| output.as_ref().is_none_or(|output| valid_output(output));
        shown(&self.project_id, 256)
            && self.agent_run.as_ref().is_none_or(|run| {
                shown(&run.id, 256) && run.commands.is_none_or(|commands| commands.is_valid())
            })
            && self.finished_at_epoch_ms.is_none() == (self.state == EnvironmentSetupState::Running)
            && self.failure.is_some() == (self.state == EnvironmentSetupState::Failed)
            && printed(&self.output)
            && self.tools.len() <= ENVIRONMENT_SETUP_TOOLS_MAX
            && self.tools.iter().all(|tool| {
                shown(&tool.version, 64)
                    && tool
                        .found_in
                        .as_deref()
                        .is_none_or(|file| shown(file, ENVIRONMENT_SETUP_FOUND_IN_MAX_BYTES))
            })
            && self.build.as_ref().is_none_or(|build| {
                self.state == EnvironmentSetupState::Succeeded
                    && shown(&build.command, RUN_SETUP_COMMAND_MAX_BYTES)
                    && printed(&build.output)
            })
    }
}
