//! Which runs get a container: as many at once as there are places, and none
//! while the engine is being given other memory. Whether a run's commands have
//! memory is decided when they start, in `termloop_teams_containers::memory_gate`.

use termloop_domain::ProjectRunEnvironment;
use termloop_observability::{ContainerCommandRecord, ContainerRunRecord};

use super::NO_FREE_WORKSPACE;
use crate::CoreRuntime;
use crate::container_engine::resize::ResizeRange;
use termloop_teams_containers::images::EngineMachine;

/// The wait reason while the engine is being given other memory.
pub(crate) const ENGINE_RESTARTING: &str = "engineRestarting";

#[derive(Default)]
pub(crate) struct EnginePlaces {
    /// The engine is about to stop, or stopped: nothing starts.
    is_restarting: bool,
    /// How far its memory can be changed from here, as last looked at.
    resize: Option<ResizeRange>,
}

impl CoreRuntime {
    /// A workspace for one more run with a container, or the reason it waits
    /// for.
    pub(in crate::runtime::playbook_evaluation) fn place_for_container(
        &self,
        project_id: &str,
    ) -> Result<usize, &'static str> {
        let pool = &self.playbook_evaluation.workspaces;
        if pool.engine.is_restarting {
            return Err(ENGINE_RESTARTING);
        }
        pool.free_slot(project_id)
            .filter(|_| !pool.containers_are_full(self.run_limits().jobs_at_once))
            .ok_or(NO_FREE_WORKSPACE)
    }

    /// While the engine is given other memory nothing gets a place. Those that
    /// have one keep it until they are done.
    pub fn hold_containers(&mut self, hold: bool) {
        self.playbook_evaluation.workspaces.engine.is_restarting = hold;
        if !hold {
            self.retry_waiting_evaluations(|reason, _| reason == ENGINE_RESTARTING);
            self.retry_waiting_fixers(|request| request.waits_for(ENGINE_RESTARTING));
            // Work that waits for it is looked at on every pass.
        }
    }

    pub(in crate::runtime::playbook_evaluation) fn engine_is_restarting(&self) -> bool {
        self.playbook_evaluation.workspaces.engine.is_restarting
    }

    pub fn containers_at_work(&self) -> usize {
        let leases = &self.playbook_evaluation.workspaces.leases;
        leases.values().filter(|lease| lease.run.is_some()).count()
    }

    /// Takes how far the engine's memory can be changed from here.
    pub fn note_engine_resize(&mut self, range: ResizeRange) {
        self.playbook_evaluation.workspaces.engine.resize = Some(range);
    }

    pub(crate) fn engine_resize(&self) -> Option<ResizeRange> {
        self.playbook_evaluation.workspaces.engine.resize
    }

    /// What the engine last said it has.
    pub(crate) fn engine_machine(&self) -> Option<EngineMachine> {
        let containers = self.playbook_evaluation.workspaces.containers.as_ref()?;
        containers.known_machine()
    }

    /// What earlier runs and their commands used, the oldest first, as the
    /// server kept it.
    pub fn learn_container_runs(
        &self,
        runs: &[ContainerRunRecord],
        commands: &[ContainerCommandRecord],
    ) {
        if let Some(containers) = &self.playbook_evaluation.workspaces.containers {
            containers.learn(runs, commands);
        }
    }

    /// What a heavy command of the Project needs, and the highest its runs
    /// were seen to use with how many were measured.
    pub(crate) fn command_memory(
        &self,
        environment: &ProjectRunEnvironment,
    ) -> (u32, Option<(u32, usize)>) {
        let containers = self.playbook_evaluation.workspaces.containers.as_ref();
        containers.map_or((environment.memory_mb, None), |containers| {
            containers.command_memory(environment)
        })
    }
}
