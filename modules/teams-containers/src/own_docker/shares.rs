//! One limit for two containers. A job and its own Docker may use together
//! what a job may use alone, so each has a part of that and both parts are
//! never more than the whole. The parts follow what the two use: every other
//! second what is free goes to both again.

use std::sync::Arc;
use std::time::Duration;

use super::super::balance::{LEAST_MB, WORTH_MB};
use super::super::{ContainerAnswer, INSPECT_TIMEOUT, RunContainer, lock};
use super::Beside;

const SHARED_EVERY: Duration = Duration::from_secs(2);
const UPDATE_TIMEOUT: Duration = Duration::from_secs(20);

/// What the container uses, without file cache that can be taken back, and
/// how many of its processes were killed for memory. Both of the kernel.
const MEMORY: &str = r#"used= cache=0 kills=0
for folder in /sys/fs/cgroup /sys/fs/cgroup/memory; do for file in memory.current memory.usage_in_bytes; do
[ -z "$used" ] && [ -r "$folder/$file" ] && read -r used < "$folder/$file"
done; for file in memory.stat memory.events memory.oom_control; do
[ -r "$folder/$file" ] && while read -r name value; do case $name in inactive_file|total_inactive_file) cache=$value;; oom_kill) kills=$value;; esac; done < "$folder/$file"
done; done
echo "$used $cache $kills""#;

/// Who gets most of what is free: the one that wanted more than it had.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Lean {
    None,
    ToDocker,
    ToJob,
}

pub(super) struct Share {
    /// Of both together. What it is may have changed while the Docker
    /// started, so the first look always sets it.
    pub(super) total_mb: u32,
    pub(super) docker_mb: u32,
    pub(super) lean: Lean,
}

impl Share {
    pub(super) fn new(docker_mb: u32) -> Self {
        Self {
            total_mb: 0,
            docker_mb,
            lean: Lean::None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) struct Memory {
    pub(in super::super) used_mb: u32,
    pub(super) kills: u64,
}

fn memory_in(printed: &[u8]) -> Option<Memory> {
    let text = std::str::from_utf8(printed).ok()?;
    let mut numbers = text.split_whitespace().map(str::parse::<u64>);
    let mut next = || numbers.next()?.ok();
    let (used, cache, kills) = (next()?, next()?, next()?);
    Some(Memory {
        used_mb: u32::try_from(used.saturating_sub(cache).div_ceil(1 << 20)).ok()?,
        kills,
    })
}

/// The part of `total_mb` that is the Docker's. The rest is the job's.
pub(super) fn docker_share(total_mb: u32, job_mb: u32, docker_mb: u32, lean: Lean) -> u32 {
    let free = total_mb.saturating_sub(job_mb).saturating_sub(docker_mb);
    let of_free = match lean {
        Lean::None => free / 2,
        Lean::ToDocker => free / 8 * 7,
        Lean::ToJob => free / 8,
    };
    let least = LEAST_MB.min(total_mb / 4);
    (docker_mb + of_free).clamp(least, total_mb - least)
}

impl RunContainer {
    pub(in super::super) fn memory_of(&self, container: &str) -> Option<Memory> {
        self.runtime
            .call(
                &["exec", "--", container, "sh", "-c", MEMORY],
                INSPECT_TIMEOUT,
            )
            .filter(ContainerAnswer::success)
            .and_then(|answer| memory_in(&answer.stdout))
    }

    pub(in super::super) fn limit_memory(&self, container: &str, mb: u32) -> bool {
        let limit = format!("{mb}m");
        let update = ["update", "--memory", &limit, "--memory-swap", &limit, "--"];
        self.runtime
            .call(&[&update[..], &[container]].concat(), UPDATE_TIMEOUT)
            .is_some_and(|answer| answer.success())
    }

    /// Shares it in the background until either is gone.
    pub(super) fn share_memory(self: &Arc<Self>) -> std::io::Result<()> {
        let container = Arc::downgrade(self);
        std::thread::Builder::new()
            .name("run-memory-share".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(SHARED_EVERY);
                    let Some(container) = container.upgrade() else {
                        return;
                    };
                    let Some(beside) = &container.docker else {
                        return;
                    };
                    if container.is_closed() || !container.has_docker() {
                        return;
                    }
                    container.share_memory_once(beside);
                }
            })
            .map(|_| ())
    }

    /// False when the engine did not do it.
    pub(in super::super) fn share_memory_once(&self, beside: &Beside) -> bool {
        let _one_at_a_time = lock(&beside.sharing);
        let Some(docker) = self.look_at_docker(beside) else {
            return false;
        };
        let Some(job) = self.memory_of(&self.name) else {
            return false;
        };
        let total_mb = self.allowed_mb();
        let Some((had_total_mb, had_mb, lean)) = lock(&beside.state)
            .share
            .as_ref()
            .map(|share| (share.total_mb, share.docker_mb, share.lean))
        else {
            return false;
        };
        let docker_mb = docker_share(total_mb, job.used_mb, docker, lean);
        if total_mb == had_total_mb && docker_mb.abs_diff(had_mb) < WORTH_MB {
            return true;
        }
        let job_mb = total_mb - docker_mb;
        let mut parts = [
            (
                self.name.as_str(),
                job_mb,
                had_total_mb.saturating_sub(had_mb),
            ),
            (beside.name.as_str(), docker_mb, had_mb),
        ];
        // First the one that gives, so that both are never more than all.
        parts.sort_by_key(|(_, mb, had)| mb > had);
        let done = parts
            .iter()
            .all(|(name, mb, _)| self.limit_memory(name, *mb));
        if done && let Some(share) = &mut lock(&beside.state).share {
            share.total_mb = total_mb;
            share.docker_mb = docker_mb;
        }
        done
    }

    /// A command of the job was killed for memory: it wants more of it.
    pub(in super::super) fn wants_more_than_docker(&self) {
        if let Some(beside) = &self.docker
            && let Some(share) = &mut lock(&beside.state).share
        {
            share.lean = Lean::ToJob;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_parts_are_the_whole_and_neither_is_below_what_it_uses() {
        for total in [512, 1_024, 4_096, 16_384] {
            for job in [0, total / 8, total / 2, total] {
                for docker in [0, total / 8, total / 2] {
                    for lean in [Lean::None, Lean::ToDocker, Lean::ToJob] {
                        let share = docker_share(total, job, docker, lean);
                        assert!(share >= total.min(1_024) / 4 && share < total);
                        if job + docker + LEAST_MB <= total {
                            assert!(share >= docker && total - share >= job);
                        }
                    }
                }
            }
        }
        assert_eq!(docker_share(4_096, 0, 0, Lean::None), 2_048);
        assert_eq!(docker_share(4_096, 96, 2_000, Lean::ToJob), 2_250);
        assert_eq!(docker_share(4_096, 96, 0, Lean::ToDocker), 3_500);
    }

    #[test]
    fn what_the_kernel_says_is_read_without_the_cache() {
        let read = |text: &str| memory_in(text.as_bytes());
        assert_eq!(
            read("209715200 104857600 3\n"),
            Some(Memory {
                used_mb: 100,
                kills: 3
            })
        );
        assert_eq!(read(" 0 0\n"), None);
        assert_eq!(read("sh: error"), None);
    }
}
