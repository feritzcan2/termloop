//! Keeps the jobs that run at the same time within what the engine has. Each
//! may use its own limit while it runs by itself. Beside others it gets what it
//! uses plus a part of what is free, so when memory ends, one command of the
//! job that wanted more is killed, and neither another job nor the engine.
//! What the server does by itself only borrows what they leave: it has to give
//! that back, and is killed when it cannot.

use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use super::memory_gate::ENGINE_RESERVE_MB;
use super::{ContainerRuntime, RunContainer, lock};

const LOOK_EVERY: Duration = Duration::from_secs(2);
/// A smaller change is not worth a call.
pub(super) const WORTH_MB: u32 = 64;
pub(super) const LEAST_MB: u32 = 256;

#[derive(Default)]
struct Live {
    jobs: Vec<Weak<RunContainer>>,
    is_watched: bool,
}

#[derive(Default)]
pub(super) struct Jobs {
    live: Mutex<Live>,
    /// Held while what each may use changes.
    balancing: Mutex<()>,
}

impl Jobs {
    fn live(&self) -> Vec<Arc<RunContainer>> {
        let mut live = lock(&self.live);
        live.jobs.retain(|job| job.strong_count() > 0);
        let jobs = live.jobs.iter().filter_map(Weak::upgrade);
        jobs.filter(|job| !job.is_closed()).collect()
    }
}

#[derive(Debug, Clone, Copy)]
struct Need {
    used_mb: u32,
    limit_mb: u32,
    /// Of what is free, beside the others' weights.
    weight: u32,
}

/// What each may use of `available_mb`: what it uses, and its part of the
/// rest. What one may not take because of its limit goes to the others.
fn allowances(available_mb: u32, needs: &[Need]) -> Vec<u32> {
    let mut allowed = needs
        .iter()
        .map(|need| need.used_mb.max(LEAST_MB).min(need.limit_mb))
        .collect::<Vec<_>>();
    loop {
        let taken = allowed.iter().map(|mb| u64::from(*mb)).sum::<u64>();
        let free = u64::from(available_mb).saturating_sub(taken);
        let open = |(need, allowed): &(&Need, &mut u32)| **allowed < need.limit_mb;
        let weights = needs
            .iter()
            .zip(&mut allowed)
            .filter(open)
            .map(|(need, _)| u64::from(need.weight))
            .sum::<u64>();
        let mut given = 0;
        for (need, allowed) in needs.iter().zip(&mut allowed).filter(open) {
            let part = (free * u64::from(need.weight)).checked_div(weights);
            let part = part.and_then(|part| u32::try_from(part).ok()).unwrap_or(0);
            let part = part.min(need.limit_mb - *allowed);
            *allowed += part;
            given += part;
        }
        if given == 0 {
            return allowed;
        }
    }
}

/// What the server's own work may use beside `runs`: what they do not use,
/// but for a little that each may take before anybody looks again.
fn left_over(available_mb: u32, runs: &[Need]) -> u32 {
    runs.iter()
        .map(|run| run.used_mb.saturating_add(LEAST_MB).min(run.limit_mb))
        .fold(available_mb, u32::saturating_sub)
        .max(LEAST_MB)
}

impl ContainerRuntime {
    /// Counts the job from now on, and looks after all of them until none is
    /// left.
    pub(super) fn balance_with(self: &Arc<Self>, job: &Arc<RunContainer>) -> std::io::Result<()> {
        let mut live = lock(&self.jobs.live);
        live.jobs.push(Arc::downgrade(job));
        if live.is_watched {
            return Ok(());
        }
        let runtime = self.clone();
        std::thread::Builder::new()
            .name("run-memory-balance".into())
            .spawn(move || {
                loop {
                    runtime.balance_once();
                    std::thread::sleep(LOOK_EVERY);
                    let has_jobs = !runtime.jobs.live().is_empty();
                    let mut live = lock(&runtime.jobs.live);
                    // One may have come since.
                    live.is_watched = has_jobs || !live.jobs.is_empty();
                    if !live.is_watched {
                        return;
                    }
                }
            })?;
        live.is_watched = true;
        Ok(())
    }

    pub(super) fn balance_once(&self) {
        let _one_at_a_time = lock(&self.jobs.balancing);
        let jobs = self.jobs.live();
        let Some(machine) = self.gate.machine().filter(|_| !jobs.is_empty()) else {
            return;
        };
        let names = jobs.iter().map(|job| job.name.as_str()).collect::<Vec<_>>();
        let taken = self.gate.used_by_others(&names) + u64::from(ENGINE_RESERVE_MB);
        let available_mb = u64::from(machine.memory_mb).saturating_sub(taken);
        let available_mb = u32::try_from(available_mb).unwrap_or(u32::MAX);
        // Even a single job shares the engine with unrelated containers.
        // Skip the usage probe only when its whole limit fits.
        if let [only] = &jobs[..]
            && available_mb >= only.environment.memory_mb
        {
            only.allow_memory(only.environment.memory_mb);
            return;
        }
        let (background, runs) = jobs.iter().partition::<Vec<_>, _>(|job| job.is_background);
        let needs = runs
            .iter()
            .map(|job| Need {
                // One that does not answer keeps what it has.
                used_mb: job.used_with_docker().unwrap_or_else(|| job.allowed_mb()),
                limit_mb: job.environment.memory_mb,
                weight: self.gate.weight_of(&job.name),
            })
            .collect::<Vec<_>>();
        let left_mb = left_over(available_mb, &needs);
        let mut changes = runs
            .into_iter()
            .zip(allowances(available_mb, &needs))
            .chain(background.into_iter().map(|job| {
                // There is one at a time.
                (job, left_mb.min(job.environment.memory_mb))
            }))
            .collect::<Vec<_>>();
        // First those that give, so that runs together never get more than
        // there is.
        changes.sort_by_key(|(job, mb)| *mb > job.allowed_mb());
        for (job, mb) in changes {
            let gives = mb < job.allowed_mb();
            if !job.allow_memory(mb) && gives {
                return;
            }
        }
    }
}

impl RunContainer {
    /// What it may use now, together with its own Docker.
    pub(super) fn allowed_mb(&self) -> u32 {
        *lock(&self.allowed_mb)
    }

    fn used_with_docker(&self) -> Option<u32> {
        let own = self.memory_of(&self.name)?.used_mb;
        let docker = self.docker.as_ref().filter(|_| self.has_docker());
        let docker = docker.and_then(|beside| self.memory_of(&beside.name));
        Some(own.saturating_add(docker.map_or(0, |docker| docker.used_mb)))
    }

    /// False when the engine did not do it.
    fn allow_memory(&self, mb: u32) -> bool {
        let had_mb = self.allowed_mb();
        let is_whole = mb == self.environment.memory_mb;
        if mb == had_mb || (mb.abs_diff(had_mb) < WORTH_MB && !is_whole) {
            return true;
        }
        *lock(&self.allowed_mb) = mb;
        let done = match self.docker.as_ref().filter(|_| self.has_docker()) {
            Some(beside) => self.share_memory_once(beside),
            None => self.limit_memory(&self.name, mb),
        };
        if !done {
            *lock(&self.allowed_mb) = had_mb;
        }
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn need(used_mb: u32, limit_mb: u32, weight: u32) -> Need {
        Need {
            used_mb,
            limit_mb,
            weight,
        }
    }

    #[test]
    fn together_they_get_all_there_is_and_never_more() {
        let two = [need(3_000, 7_000, 4), need(1_000, 7_000, 4)];
        assert_eq!(allowances(7_400, &two), [4_700, 2_700]);
        // The one that rests leaves most of what is free to the other.
        let resting = [need(3_000, 7_000, 4), need(1_000, 7_000, 1)];
        assert_eq!(allowances(7_400, &resting), [5_720, 1_680]);
        // What a small one may not take is the other's.
        let small = [need(0, 512, 4), need(1_000, 7_000, 4)];
        assert_eq!(allowances(7_400, &small), [512, 6_888]);
    }

    #[test]
    fn the_servers_own_work_has_what_runs_leave() {
        let resting = [need(100, 7_000, 1)];
        assert_eq!(left_over(7_400, &resting), 7_400 - 100 - LEAST_MB);
        // As one uses more the other gives it back.
        assert_eq!(left_over(7_400, &[need(6_000, 7_000, 4)]), 1_144);
        assert_eq!(left_over(7_400, &[need(7_000, 7_000, 4)]), 400);
        assert_eq!(left_over(7_400, &[need(7_400, 9_000, 4)]), LEAST_MB);
    }

    #[test]
    fn with_nothing_free_each_keeps_what_it_uses() {
        let full = [need(5_000, 7_000, 4), need(3_000, 7_000, 4)];
        assert_eq!(allowances(7_400, &full), [5_000, 3_000]);
        assert_eq!(allowances(7_400, &[]), [0; 0]);
    }
}
