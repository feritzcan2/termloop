//! What one job with a container may use, whatever its Project: one setting
//! for the whole server. A Project's run environment still carries numbers of
//! its own from before, which decide nothing any more.

use serde::{Deserialize, Serialize};

use crate::{ProjectRunEnvironment, RunLimitsProblem, run_limits_problem};

pub const RUN_JOBS_AT_ONCE_MIN: u32 = 1;
pub const RUN_JOBS_AT_ONCE_MAX: u32 = 8;
pub const RUN_JOBS_AT_ONCE_DEFAULT: u32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SharedRunLimits {
    pub memory_mb: u32,
    pub cpus: u32,
    pub disk_mb: u32,
    pub command_timeout_seconds: u32,
    pub total_seconds: u32,
    pub jobs_at_once: u32,
}

impl SharedRunLimits {
    pub fn problem(&self) -> RunLimitsProblem {
        if !(RUN_JOBS_AT_ONCE_MIN..=RUN_JOBS_AT_ONCE_MAX).contains(&self.jobs_at_once) {
            return Some(format!(
                "jobsAtOnce: must be between {RUN_JOBS_AT_ONCE_MIN} and {RUN_JOBS_AT_ONCE_MAX}"
            ));
        }
        run_limits_problem(
            self.memory_mb,
            self.cpus,
            self.disk_mb,
            self.command_timeout_seconds,
            self.total_seconds,
        )
    }

    /// The environment as its jobs run with these limits.
    #[must_use]
    pub fn applied_to(&self, environment: ProjectRunEnvironment) -> ProjectRunEnvironment {
        ProjectRunEnvironment {
            memory_mb: self.memory_mb,
            cpus: self.cpus,
            command_timeout_seconds: self.command_timeout_seconds,
            total_seconds: self.total_seconds,
            disk_mb: Some(self.disk_mb),
            ..environment
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shared_numbers_replace_those_of_a_project_and_nothing_else() {
        let limits = SharedRunLimits {
            memory_mb: 6_144,
            cpus: 3,
            disk_mb: 40_960,
            command_timeout_seconds: 1_800,
            total_seconds: 3_600,
            jobs_at_once: 4,
        };
        assert_eq!(limits.problem(), None);
        let old = ProjectRunEnvironment {
            enabled: true,
            image: "node:22".into(),
            memory_mb: 512,
            ..ProjectRunEnvironment::unconfigured("project")
        };
        let applied = limits.applied_to(old.clone());
        assert_eq!((applied.memory_mb, applied.cpus), (6_144, 3));
        assert_eq!(applied.disk_mb, Some(40_960));
        assert!(applied.runs_like(&old) && applied.is_valid());
        assert!(!applied.runs_like(&ProjectRunEnvironment {
            image: "node:24".into(),
            ..old
        }));

        type Change = fn(&mut SharedRunLimits);
        let wrong: [(Change, &str); 4] = [
            (|limits| limits.jobs_at_once = 0, "jobsAtOnce"),
            (|limits| limits.jobs_at_once = 9, "jobsAtOnce"),
            (|limits| limits.memory_mb = 1, "memoryMb"),
            (
                |limits| limits.command_timeout_seconds = 3_601,
                "commandTimeoutSeconds",
            ),
        ];
        for (change, name) in wrong {
            let mut limits = limits;
            change(&mut limits);
            assert!(limits.problem().unwrap().starts_with(name));
        }
    }
}
