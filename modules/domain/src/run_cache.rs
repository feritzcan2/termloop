//! A Project's dependency cache: a volume of the server's container engine
//! that runs only read, and how its last warm-up went.

use serde::{Deserialize, Serialize};

use crate::{KeptBuilds, RUN_SETUP_COMMAND_MAX_BYTES, RUN_SETUP_COMMANDS_MAX, RunPackages};

/// What the commands of one warm-up may leave as output, all together. More
/// than the daemon keeps, since it says how much it left out.
pub const RUN_CACHE_OUTPUT_MAX_BYTES: usize = 16 * 1_024;
const NAME_MAX_BYTES: usize = 255;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectRunCache {
    pub project_id: String,
    /// What runs read. `None` until a warm-up succeeded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<RunCacheVolume>,
    pub last_warm_up: RunCacheWarmUp,
    /// Packages that runs needed beside those of the warm-up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub packages: Option<RunPackages>,
    /// What runs can begin from instead of building everything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builds: Option<KeptBuilds>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunCacheVolume {
    /// Its name on the container engine.
    pub volume: String,
    pub branch: String,
    pub commit: String,
    pub warmed_at_epoch_ms: u64,
    /// `None` when nobody measured it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_mb: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunCacheWarmUp {
    pub branch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    pub started_at_epoch_ms: u64,
    pub finished_at_epoch_ms: u64,
    pub outcome: RunCacheWarmUpOutcome,
    /// Empty when no container started.
    pub commands: Vec<RunCacheCommand>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunCacheWarmUpOutcome {
    Succeeded,
    /// A command failed or ran out of time.
    CommandFailed,
    /// The branch could not be checked out.
    WorkspaceFailed,
    /// Its settings were changed meanwhile, so its result was not used.
    ConfigurationChanged,
    ContainerRuntimeUnavailable,
    RunImageMissing,
    RunContainerFailed,
    RunDiskLimit,
    RunNetworkUnavailable,
    RunProxyImageMissing,
    RunProxyFailed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunCacheCommand {
    pub command: String,
    pub outcome: RunCacheCommandOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    pub output: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunCacheCommandOutcome {
    Exited,
    TimedOut,
    NotRun,
}

impl ProjectRunCache {
    pub fn is_valid(&self) -> bool {
        let commands = &self.last_warm_up.commands;
        named(&self.project_id)
            && named(&self.last_warm_up.branch)
            && self.last_warm_up.commit.as_deref().is_none_or(named)
            && self.current.as_ref().is_none_or(RunCacheVolume::is_valid)
            && self.builds.as_ref().is_none_or(KeptBuilds::is_valid)
            && self.packages.as_ref().is_none_or(RunPackages::is_valid)
            && commands.len() <= RUN_SETUP_COMMANDS_MAX
            && commands
                .iter()
                .all(|command| command.command.len() <= RUN_SETUP_COMMAND_MAX_BYTES)
            && commands
                .iter()
                .map(|command| command.output.len())
                .sum::<usize>()
                <= RUN_CACHE_OUTPUT_MAX_BYTES
    }
}

fn named(value: &str) -> bool {
    !value.is_empty() && value.len() <= NAME_MAX_BYTES && !value.chars().any(char::is_control)
}

impl RunCacheVolume {
    pub(crate) fn is_valid(&self) -> bool {
        named(&self.branch) && named(&self.commit) && valid_volume(&self.volume)
    }
}

/// It becomes part of an argument of the container program.
fn valid_volume(name: &str) -> bool {
    name.starts_with(|first: char| first.is_ascii_lowercase())
        && name.len() <= NAME_MAX_BYTES
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_is_bounded_and_names_a_plain_volume() {
        let record = |volume: &str, output: usize| ProjectRunCache {
            project_id: "project".into(),
            current: Some(RunCacheVolume {
                volume: volume.into(),
                branch: "main".into(),
                commit: "a".repeat(40),
                warmed_at_epoch_ms: 2,
                size_mb: None,
            }),
            last_warm_up: RunCacheWarmUp {
                branch: "main".into(),
                commit: None,
                started_at_epoch_ms: 1,
                finished_at_epoch_ms: 2,
                outcome: RunCacheWarmUpOutcome::Succeeded,
                commands: vec![RunCacheCommand {
                    command: "npm ci".into(),
                    outcome: RunCacheCommandOutcome::Exited,
                    exit_code: Some(0),
                    output: "x".repeat(output),
                }],
            },
            packages: None,
            builds: None,
        };
        assert!(record("termloop-run-1-cache", RUN_CACHE_OUTPUT_MAX_BYTES).is_valid());
        assert!(!record("termloop-run-1-cache", RUN_CACHE_OUTPUT_MAX_BYTES + 1).is_valid());
        for volume in ["", "/etc", "a:/b", "-x", "a,b"] {
            assert!(!record(volume, 0).is_valid(), "{volume}");
        }
    }
}
