//! What is kept of everything that had a place for a container once it is
//! over: what it was, what it could use and used, and how it ended. The
//! server writes it to its history, outside the core lock.

use serde::Serialize;
use termloop_domain::ProjectRunEnvironment;
use termloop_observability::{ContainerCommandRecord, ContainerRunKind, ContainerRunRecord};

use super::{Lease, LeaseUse};
use crate::CoreRuntime;
use termloop_teams_containers::measures::RunMeasure;

/// What a command waits for.
pub(crate) const ENGINE_MEMORY: &str = "engineMemory";
/// Kept while the server does not take them, which it does every few seconds.
const ENDED_RUNS_MAX: usize = 200;

/// One that is over, with its commands.
pub struct EndedContainerRun {
    pub record: ContainerRunRecord,
    pub commands: Vec<ContainerCommandRecord>,
    used_for: LeaseUse,
}

#[cfg(test)]
impl EndedContainerRun {
    pub(crate) fn kept(record: ContainerRunRecord, commands: Vec<ContainerCommandRecord>) -> Self {
        Self {
            record,
            commands,
            used_for: LeaseUse::default(),
        }
    }
}

impl Lease {
    fn kind(&self) -> ContainerRunKind {
        if self.is_set_up {
            ContainerRunKind::SetUp
        } else if self.used_for.warm_up {
            ContainerRunKind::CacheWarmUp
        } else {
            ContainerRunKind::Run
        }
    }

    /// `None` for one without a container.
    fn record(
        &self,
        run_id: &str,
        measure: &RunMeasure,
        engine_memory_mb: Option<u32>,
        now: u64,
    ) -> Option<ContainerRunRecord> {
        let environment: &ProjectRunEnvironment = self.run.as_ref()?;
        let was_sampled = measure.samples > 0;
        let failed = |command: &&ContainerCommandRecord| command.exit_code != Some(0);
        let run = &self.used_for.run;
        let (outcome, detail) = self.ended_as.clone().unzip();
        Some(ContainerRunRecord {
            id: run_id.to_owned(),
            kind: self.kind(),
            project_id: self.project_id.clone(),
            run: run.kind.zip(run.id.clone()).map(|(kind, id)| {
                (
                    crate::runtime::agent_run_history::kind_name(kind).into(),
                    id,
                )
            }),
            title: run.title.clone(),
            started_at_epoch_ms: self.used_for.since_epoch_ms,
            finished_at_epoch_ms: now.max(self.used_for.since_epoch_ms),
            outcome,
            detail: detail.flatten(),
            image: environment.image.clone(),
            memory_limit_mb: environment.memory_mb,
            cpu_limit: environment.cpus,
            disk_limit_mb: environment.effective_disk_mb(),
            expected_mb: measure.expected_mb(),
            engine_memory_mb,
            waited: (measure.waited_ms > 0).then(|| (measure.waited_ms, ENGINE_MEMORY.to_owned())),
            memory_peak_mb: was_sampled.then_some(measure.memory_peak_mb),
            cpu_peak_percent: was_sampled.then_some(measure.cpu_peak_percent),
            cpu_average_percent: measure.cpu_average_percent(),
            killed_for_memory: measure.killed_for_memory,
            engine_used_peak_mb: was_sampled.then_some(measure.engine_used_peak_mb),
            disk_peak_mb: measure.disk_peak_mb,
            command_count: measure.commands.len() as u32,
            failed_command_count: measure.commands.iter().filter(failed).count() as u32,
        })
    }
}

impl CoreRuntime {
    fn engine_memory_mb(&self) -> Option<u32> {
        Some(self.engine_machine()?.memory_mb)
    }

    /// Notes how a warm-up or a setup ended, before its lease does.
    pub(in crate::runtime::playbook_evaluation) fn note_lease_outcome(
        &mut self,
        run_id: &str,
        outcome: impl Serialize,
        detail: Option<String>,
    ) {
        if let Some(lease) = self.playbook_evaluation.workspaces.leases.get_mut(run_id)
            && let Ok(serde_json::Value::String(outcome)) = serde_json::to_value(outcome)
        {
            lease.ended_as = Some((outcome, detail));
        }
    }

    /// Keeps what is known of a lease that just ended, and learns from it.
    pub(super) fn note_ended_container_run(&mut self, run_id: &str, lease: &Lease) {
        let pool = &self.playbook_evaluation.workspaces;
        let measure = pool
            .containers
            .as_ref()
            .and_then(|containers| containers.take_measured(run_id))
            .unwrap_or_default();
        let now = termloop_platform::current_epoch_ms();
        let Some(record) = lease.record(run_id, &measure, self.engine_memory_mb(), now) else {
            return;
        };
        self.learn_container_runs(std::slice::from_ref(&record), &[]);
        self.propose_higher_limits(&record);
        if let (Some(id), Some(memory_mb)) = (&lease.used_for.run.id, record.memory_peak_mb) {
            self.note_trial_memory(&lease.project_id, id, memory_mb);
        }
        let ended = &mut self.playbook_evaluation.workspaces.ended_runs;
        if ended.len() < ENDED_RUNS_MAX {
            ended.push(EndedContainerRun {
                record,
                commands: measure.commands,
                used_for: lease.used_for.clone(),
            });
        }
    }

    /// Those that ended since the last call, each with how its agent's run
    /// ended by its own record.
    pub fn take_ended_container_runs(&mut self) -> Vec<EndedContainerRun> {
        let mut ended = std::mem::take(&mut self.playbook_evaluation.workspaces.ended_runs);
        for run in &mut ended {
            if run.record.outcome.is_none() {
                run.record.outcome = self.outcome_of_run(&run.used_for.run).map(str::to_owned);
            }
            // One that never came to an agent is in no list.
            if run.record.outcome.is_none() {
                run.record.run = None;
            }
        }
        ended
    }

    /// Those that have a place now, as they stand.
    pub(crate) fn container_runs_at_work(&self) -> Vec<(ContainerRunRecord, RunMeasure)> {
        let pool = &self.playbook_evaluation.workspaces;
        let now = termloop_platform::current_epoch_ms();
        let mut runs = pool
            .leases
            .iter()
            .filter_map(|(run_id, lease)| {
                let measure = pool
                    .containers
                    .as_ref()
                    .and_then(|containers| containers.measured(run_id))
                    .unwrap_or_default();
                let mut record = lease.record(run_id, &measure, self.engine_memory_mb(), now)?;
                // Not in the list of runs before its agent started.
                if self.outcome_of_run(&lease.used_for.run).is_none() {
                    record.run = None;
                }
                Some((record, measure))
            })
            .collect::<Vec<_>>();
        runs.sort_by(|(one, _), (other, _)| {
            (one.started_at_epoch_ms, &one.id).cmp(&(other.started_at_epoch_ms, &other.id))
        });
        runs
    }
}
