//! What one job may use: one setting for the whole server. Until an admin
//! chooses, it is all the engine has: a job stops only when it does not fit
//! there, and the memory gate keeps jobs from crowding each other. What was
//! chosen is never applied beyond what one job may have on the engine as it is now.

use serde::Deserialize;
use serde_json::{Value, json};
use termloop_domain::{
    ProjectRunEnvironment, RUN_CPUS_DEFAULT, RUN_CPUS_MAX, RUN_JOBS_AT_ONCE_DEFAULT,
    RUN_MEMORY_DEFAULT_MB, RUN_MEMORY_MAX_MB, RUN_MEMORY_MIN_MB, SharedRunLimits,
};

use crate::runtime::playbook_evaluation::run_container::images::EngineMachine;
use crate::runtime::playbook_evaluation::run_container::memory_gate::ENGINE_RESERVE_MB;
use crate::runtime::playbook_evaluation::run_container::proxy::PROXY_MEMORY_MB;
use crate::{CoreError, CoreRuntime, store_error};

const USUAL_CPUS: u32 = 4;
/// Compiled programs leave gigabytes of parts behind.
const DISK_MB: u32 = 40_960;
const COMMAND_SECONDS: u32 = 1_800;
const TOTAL_SECONDS: u32 = 3_600;

/// The most memory and CPUs one job may have.
pub(crate) fn most_for_one_job(machine: EngineMachine) -> (u32, u32) {
    // The engine's own part, and that of the job's proxy.
    let kept = ENGINE_RESERVE_MB + PROXY_MEMORY_MB;
    (
        machine
            .memory_mb
            .saturating_sub(kept)
            .clamp(RUN_MEMORY_MIN_MB, RUN_MEMORY_MAX_MB),
        machine.cpus.saturating_sub(1).clamp(1, RUN_CPUS_MAX),
    )
}

pub(crate) fn default_limits(machine: Option<EngineMachine>) -> SharedRunLimits {
    let (memory_mb, cpus) = machine.map_or((RUN_MEMORY_DEFAULT_MB, RUN_CPUS_DEFAULT), |machine| {
        let (memory_mb, cpus) = most_for_one_job(machine);
        (memory_mb, cpus.min(USUAL_CPUS))
    });
    SharedRunLimits {
        memory_mb,
        cpus,
        disk_mb: DISK_MB,
        command_timeout_seconds: COMMAND_SECONDS,
        total_seconds: TOTAL_SECONDS,
        jobs_at_once: RUN_JOBS_AT_ONCE_DEFAULT,
    }
}

/// The limits that apply on this engine.
pub(crate) fn effective(
    saved: Option<&SharedRunLimits>,
    machine: Option<EngineMachine>,
) -> SharedRunLimits {
    let Some(saved) = saved else {
        return default_limits(machine);
    };
    let (memory_mb, cpus) = machine.map_or((u32::MAX, u32::MAX), most_for_one_job);
    SharedRunLimits {
        memory_mb: saved.memory_mb.min(memory_mb),
        cpus: saved.cpus.min(cpus),
        ..*saved
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetParams {
    limits: SharedRunLimits,
}

impl CoreRuntime {
    /// What a job may use now.
    pub(crate) fn run_limits(&self) -> SharedRunLimits {
        effective(self.store.shared_run_limits(), self.engine_machine())
    }

    /// The environment as the Project's jobs run in it.
    pub(crate) fn with_run_limits(
        &self,
        environment: ProjectRunEnvironment,
    ) -> ProjectRunEnvironment {
        self.run_limits().applied_to(environment)
    }

    pub fn run_limits_value(&self) -> Value {
        let mut value = json!({
            "current": self.run_limits(),
            "isDefault": self.store.shared_run_limits().is_none(),
        });
        if let Some(machine) = self.engine_machine() {
            let (memory_mb, cpus) = most_for_one_job(machine);
            value["memoryMaxMb"] = json!(memory_mb);
            value["cpusMax"] = json!(cpus);
        }
        value
    }

    /// `containerEngine.setLimits`. Jobs under way keep what they began with.
    pub fn set_run_limits(&mut self, params: Value) -> Result<Value, CoreError> {
        let SetParams { limits } = serde_json::from_value(params)
            .map_err(|_| CoreError::InvalidParams("limits".into()))?;
        self.save_run_limits(limits)?;
        Ok(json!({ "limits": self.run_limits_value() }))
    }

    pub(crate) fn save_run_limits(&mut self, limits: SharedRunLimits) -> Result<(), CoreError> {
        if let Some(problem) = self.run_limits_problem(&limits) {
            return Err(CoreError::InvalidParams(problem));
        }
        self.store
            .set_shared_run_limits(&self.write_authority, limits)
            .map_err(store_error)?;
        // Another job may start now, and one that was stopped may do now.
        let projects = self.store.projects().iter().map(|project| &project.id);
        for project_id in projects.cloned().collect::<Vec<_>>() {
            self.retry_steps_waiting_for_run_environment(&project_id);
        }
        self.retry_waiting_fixers(|_| true);
        Ok(())
    }

    /// What is wrong with them, on this engine too.
    pub(crate) fn run_limits_problem(&self, limits: &SharedRunLimits) -> Option<String> {
        limits.problem().or_else(|| {
            let (memory_mb, cpus) = most_for_one_job(self.engine_machine()?);
            if limits.memory_mb > memory_mb {
                Some(format!(
                    "memoryMb: one job may have at most {memory_mb} MB of this container engine"
                ))
            } else if limits.cpus > cpus {
                Some(format!(
                    "cpus: one job may have at most {cpus} CPUs of this container engine"
                ))
            } else {
                None
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::playbook_evaluation::run_container::images::EngineKind;

    fn machine(memory_mb: u32, cpus: u32) -> EngineMachine {
        EngineMachine {
            kind: EngineKind::DockerDesktop,
            cpus,
            memory_mb,
            free_disk_mb: None,
        }
    }

    #[test]
    fn the_default_is_all_the_engine_has_beside_its_own_part() {
        let of = |memory_mb, cpus| {
            let limits = default_limits(Some(machine(memory_mb, cpus)));
            assert_eq!(limits.problem(), None);
            (limits.memory_mb, limits.cpus)
        };
        assert_eq!(of(7_936, 8), (7_168, 4));
        assert_eq!(of(16_384, 12), (15_616, 4));
        assert_eq!(of(65_536, 32), (64_768, 4));
        assert_eq!(of(131_072, 32), (65_536, 4));
        assert_eq!(of(2_000, 1), (1_232, 1));
        assert_eq!(of(900, 1), (256, 1));
        let unknown = default_limits(None);
        assert_eq!((unknown.memory_mb, unknown.cpus), (4_096, 2));
        assert_eq!(unknown.problem(), None);
    }

    #[test]
    fn what_was_chosen_shrinks_with_the_engine_and_comes_back() {
        let chosen = SharedRunLimits {
            memory_mb: 12_288,
            cpus: 8,
            jobs_at_once: 2,
            ..default_limits(None)
        };
        let on = |machine| effective(Some(&chosen), machine);
        assert_eq!(on(None), chosen);
        assert_eq!(on(Some(machine(32_768, 12))), chosen);
        let small = on(Some(machine(8_192, 4)));
        assert_eq!((small.memory_mb, small.cpus), (7_424, 3));
        assert_eq!(small.jobs_at_once, 2);
    }
}
