//! How the newest setup by button of a Project's run environment went. What
//! it may leave behind is a [`crate::ProjectRunEnvironment`]; this is only
//! what people are shown.

use serde::{Deserialize, Serialize};

use crate::{RUN_SETUP_COMMAND_MAX_BYTES, is_unsafe_display_character};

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
}

impl EnvironmentSetup {
    pub fn is_valid(&self) -> bool {
        let shown = |text: &str, max: usize| {
            !text.is_empty() && text.len() <= max && !text.chars().any(is_unsafe_display_character)
        };
        let printed = |output: &Option<String>| {
            output.as_ref().is_none_or(|output| {
                output.len() <= ENVIRONMENT_SETUP_OUTPUT_MAX_BYTES && !output.contains('\0')
            })
        };
        shown(&self.project_id, 256)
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
