//! What is kept of a build of the tracked branch, for a Project's runs to
//! begin from.

use serde::{Deserialize, Serialize};

use crate::{RUN_SETUP_COMMAND_MAX_BYTES, RUN_SETUP_COMMANDS_MAX, RunCacheVolume};

/// A build of the tracked branch, and when runs asked for one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeptBuilds {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<KeptBuild>,
    /// When a run last had something to build.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wanted_at_epoch_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_try: Option<KeptBuildTry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeptBuild {
    /// `warmed_at_epoch_ms` is when the build was over.
    pub place: RunCacheVolume,
    pub made_with: BuiltWith,
}

/// What a build depends on beside its sources. With anything else in it, what
/// was kept says nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BuiltWith {
    pub image: String,
    pub setup_commands: Vec<String>,
    /// The command that was proved to build the Project.
    pub build: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeptBuildTry {
    pub at_epoch_ms: u64,
    /// `None` when the branch could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    pub made_with: BuiltWith,
    pub outcome: KeptBuildOutcome,
    /// Which rules decided what can be kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KeptBuildOutcome {
    Kept,
    /// A command failed, or what it left cannot be kept.
    Failed,
    /// The engine or its disk had no room, or something went wrong there.
    Interrupted,
}

impl KeptBuilds {
    pub fn is_valid(&self) -> bool {
        self.current
            .as_ref()
            .is_none_or(|current| current.place.is_valid() && current.made_with.is_valid())
            && self.last_try.as_ref().is_none_or(|last| {
                last.made_with.is_valid()
                    && last.commit.as_ref().is_none_or(|commit| {
                        (1..=64).contains(&commit.len())
                            && commit.bytes().all(|byte| byte.is_ascii_hexdigit())
                    })
            })
    }
}

impl BuiltWith {
    fn is_valid(&self) -> bool {
        crate::run_environment::valid_image_reference(&self.image)
            && !self.build.is_empty()
            && self.setup_commands.len() <= RUN_SETUP_COMMANDS_MAX
            && self
                .setup_commands
                .iter()
                .chain([&self.build])
                .all(|command| command.len() <= RUN_SETUP_COMMAND_MAX_BYTES)
    }
}
