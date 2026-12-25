//! What runs use, asked of the engine and never of what runs inside. One call
//! answers for all of them, and none is made while there is no container.
//!
//! Everything here only looks: a missing or odd answer leaves a gap in the
//! measures and changes nothing else.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use termloop_domain::may_not_be_public;
use termloop_observability::{ContainerCommandRecord, ContainerPoint};

use super::own_docker::job_of;
use super::{ContainerAnswer, ContainerRuntime, INSPECT_TIMEOUT, RunContainer, lock};

const STATS_TIMEOUT: Duration = Duration::from_secs(15);
const MINUTE_MS: u64 = 60 * 1_000;
/// Of what one command printed, its end.
pub(super) const COMMAND_OUTPUT_END_MAX_BYTES: usize = 4 * 1_024;
pub(super) const COMMAND_TEXT_MAX_BYTES: usize = 1_024;
/// More than one run can have: its own and those an admin configured.
const COMMANDS_MAX: usize = 120;

/// What is known of one command's memory.
pub(super) struct CommandMemory {
    pub(super) waited: Duration,
    pub(super) expected_mb: u32,
    pub(super) was_killed: bool,
    pub(super) peak_mb: Option<u32>,
}

/// What one run used so far.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct RunMeasure {
    pub(crate) samples: u32,
    /// Of the run's own container, without file cache that can be taken back.
    pub(crate) memory_peak_mb: u32,
    /// Of all containers of the engine together, also those of others.
    pub(crate) engine_used_peak_mb: u64,
    pub(crate) cpu_peak_percent: u32,
    pub(crate) cpu_percent_sum: u64,
    /// `None` while the engine was not asked, or did not say.
    pub(crate) killed_for_memory: Option<bool>,
    pub(crate) disk_peak_mb: Option<u64>,
    /// One of its commands was killed and would get the memory to itself now.
    pub(crate) to_try_alone: bool,
    pub(crate) commands: Vec<ContainerCommandRecord>,
    /// How long commands waited for memory, together.
    pub(crate) waited_ms: u64,
    /// Since when one does right now.
    pub(crate) waiting_since_epoch_ms: Option<u64>,
}

impl RunMeasure {
    /// The most any of its commands was expected to need.
    pub(crate) fn expected_mb(&self) -> u32 {
        let expected = self.commands.iter().map(|command| command.expected_mb);
        expected.max().unwrap_or_default()
    }

    pub(crate) fn cpu_average_percent(&self) -> Option<u32> {
        let average = self.cpu_percent_sum.checked_div(self.samples.into())?;
        u32::try_from(average).ok()
    }
}

#[derive(Default)]
struct Watched {
    /// Its own container, and its proxy when there is one. Empty once they
    /// are gone.
    containers: Vec<String>,
    measure: RunMeasure,
}

#[derive(Default)]
struct Watch {
    runs: HashMap<String, Watched>,
    /// Something ran at the last look.
    is_used: bool,
    /// The highest of the minute that is not over.
    worst: Option<ContainerPoint>,
}

/// Shared by every copy of the engine's access.
#[derive(Default)]
pub(super) struct Measures(Mutex<Watch>);

impl Measures {
    fn watch(&self) -> MutexGuard<'_, Watch> {
        lock(&self.0)
    }

    pub(super) fn begin(&self, run_id: &str, containers: Vec<String>) {
        self.watch()
            .runs
            .entry(run_id.to_owned())
            .or_default()
            .containers = containers;
    }

    fn note(&self, run_id: &str, note: impl FnOnce(&mut RunMeasure)) {
        if let Some(watched) = self.watch().runs.get_mut(run_id) {
            note(&mut watched.measure);
        }
    }
}

/// One row of the engine's answer.
struct Usage {
    memory_mb: u32,
    cpu_percent: u32,
}

/// `name TAB used / limit TAB percent%`. `None` for a container that is just
/// starting or ending, whose values are dashes, and for anything else odd.
fn usage(line: &str) -> Option<(&str, Usage)> {
    let mut parts = line.split('\t');
    let name = parts.next()?.trim();
    let used = parts.next()?.split('/').next()?.trim();
    let cpu = parts
        .next()?
        .trim()
        .strip_suffix('%')?
        .parse::<f64>()
        .ok()?;
    let unit = used.find(|character: char| character.is_ascii_alphabetic())?;
    let (number, unit) = used.split_at(unit);
    let scale = match unit {
        "B" => 1.0,
        "kB" | "KB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        "TB" => 1e12,
        "KiB" => 1_024.0,
        "MiB" => 1_048_576.0,
        "GiB" => 1_073_741_824.0,
        "TiB" => 1_099_511_627_776.0,
        _ => return None,
    };
    let bytes = number.trim().parse::<f64>().ok()? * scale;
    (bytes.is_finite() && bytes >= 0.0 && cpu.is_finite() && cpu >= 0.0).then(|| {
        let usage = Usage {
            memory_mb: (bytes / 1_048_576.0).ceil() as u32,
            cpu_percent: cpu.round() as u32,
        };
        (name, usage)
    })
}

impl ContainerRuntime {
    /// Measures every container that runs. For a call every few seconds, which
    /// may block for as long. Returns what to keep of the memory over time: one
    /// point a minute, and a zero around each stretch of work.
    pub fn sample_runs(&self, engine_memory_mb: Option<u32>, now: u64) -> Vec<ContainerPoint> {
        let point = |at_epoch_ms, memory_used_mb, run_count| ContainerPoint {
            at_epoch_ms,
            memory_used_mb,
            run_count,
            engine_memory_mb,
        };
        {
            let mut watch = self.measures.watch();
            if watch.runs.values().all(|run| run.containers.is_empty()) {
                let last = watch.worst.take();
                if !std::mem::take(&mut watch.is_used) {
                    return Vec::new();
                }
                return last.into_iter().chain([point(now, 0, 0)]).collect();
            }
        }
        // It lists every container of the engine; naming them would make it
        // refuse all when one just ended. Others' are left out below.
        let Some(answer) = self
            .call(
                &[
                    "stats",
                    "--no-stream",
                    "--format",
                    "{{.Name}}\t{{.MemUsage}}\t{{.CPUPerc}}",
                ],
                STATS_TIMEOUT,
            )
            .filter(ContainerAnswer::success)
        else {
            return Vec::new();
        };
        let text = String::from_utf8_lossy(&answer.stdout);
        let mut used = text.lines().filter_map(usage).collect::<HashMap<_, _>>();
        self.join_dockers(&mut used);
        let by_container = used
            .iter()
            .map(|(name, usage)| ((*name).to_owned(), usage.memory_mb));
        // Before the measures are locked: a command that begins to wait takes
        // these two locks the other way round.
        self.gate.note_use(by_container.collect());
        let mut watch = self.measures.watch();
        let all_mb = used.values().map(|usage| u64::from(usage.memory_mb)).sum();
        let (mut memory_mb, mut runs) = (0, 0);
        for run in watch.runs.values_mut() {
            memory_mb += run
                .containers
                .iter()
                .filter_map(|name| used.get(name.as_str()))
                .map(|usage| u64::from(usage.memory_mb))
                .sum::<u64>();
            if let Some(own) = run
                .containers
                .first()
                .and_then(|name| used.get(name.as_str()))
            {
                runs += 1;
                let measure = &mut run.measure;
                measure.samples += 1;
                measure.memory_peak_mb = measure.memory_peak_mb.max(own.memory_mb);
                measure.engine_used_peak_mb = measure.engine_used_peak_mb.max(all_mb);
                measure.cpu_peak_percent = measure.cpu_peak_percent.max(own.cpu_percent);
                measure.cpu_percent_sum += u64::from(own.cpu_percent);
            }
        }
        if runs == 0 {
            return Vec::new();
        }
        let mut points = Vec::new();
        if !std::mem::replace(&mut watch.is_used, true) {
            points.push(point(now.saturating_sub(1), 0, 0));
        }
        let new = point(now, memory_mb, runs);
        match watch.worst {
            Some(worst) if worst.at_epoch_ms / MINUTE_MS != now / MINUTE_MS => {
                points.push(worst);
                watch.worst = Some(new);
            }
            Some(worst) if worst.memory_used_mb >= memory_mb => {}
            _ => watch.worst = Some(new),
        }
        points
    }

    /// A run and its own Docker are one job, also for what they use.
    fn join_dockers(&self, used: &mut HashMap<&str, Usage>) {
        let dockers = used
            .keys()
            .filter_map(|name| Some((*name, job_of(name)?)))
            .filter(|(_, job)| self.is_own_name(job) && used.contains_key(job))
            .collect::<Vec<_>>();
        for (docker, job) in dockers {
            if let Some(docker) = used.remove(docker)
                && let Some(job) = used.get_mut(job)
            {
                job.memory_mb = job.memory_mb.saturating_add(docker.memory_mb);
                job.cpu_percent = job.cpu_percent.saturating_add(docker.cpu_percent);
            }
        }
    }

    /// What this run used so far, while it has its place.
    pub(crate) fn measured(&self, run_id: &str) -> Option<RunMeasure> {
        let watch = self.measures.watch();
        watch.runs.get(run_id).map(|run| run.measure.clone())
    }

    /// Whether a command of it was killed since the last time this was asked
    /// that would get the memory to itself now. The caller begins again, so
    /// what was lost then does not count.
    pub(crate) fn take_to_try_alone(&self, run_id: &str) -> bool {
        let mut watch = self.measures.watch();
        let run = watch.runs.get_mut(run_id);
        run.is_some_and(|run| {
            let is_so = std::mem::take(&mut run.measure.to_try_alone);
            if is_so {
                run.measure.killed_for_memory = None;
            }
            is_so
        })
    }

    /// The same once the run is over. It is forgotten here.
    pub(crate) fn take_measured(&self, run_id: &str) -> Option<RunMeasure> {
        self.measures
            .watch()
            .runs
            .remove(run_id)
            .map(|run| run.measure)
    }
}

impl RunContainer {
    /// Notes one command and the end of what it printed, unless that looks
    /// like it holds a secret.
    pub(super) fn note_command(
        &self,
        (command, text): (&str, &str),
        began: (u64, Instant),
        exit_code: Option<i32>,
        output: &str,
        memory: CommandMemory,
    ) {
        let withheld = may_not_be_public(command) || may_not_be_public(output);
        let mut start = output.len().saturating_sub(COMMAND_OUTPUT_END_MAX_BYTES);
        while !output.is_char_boundary(start) {
            start += 1;
        }
        let record = ContainerCommandRecord {
            run_id: self.run_id.clone(),
            project_id: self.environment.project_id.clone(),
            started_at_epoch_ms: began.0,
            duration_ms: began.1.elapsed().as_millis() as u64,
            command: if withheld {
                String::new()
            } else {
                text.to_owned()
            },
            exit_code,
            timed_out: exit_code.is_none(),
            output_end: if withheld {
                String::new()
            } else {
                output[start..].to_owned()
            },
            withheld,
            waited_ms: memory.waited.as_millis() as u64,
            expected_mb: memory.expected_mb,
            memory_peak_mb: memory.peak_mb,
            killed_for_memory: memory.was_killed,
        };
        self.runtime.measures.note(&self.run_id, |measure| {
            measure.waited_ms += record.waited_ms;
            if measure.commands.len() < COMMANDS_MAX {
                measure.commands.push(record);
            }
        });
    }

    pub(super) fn note_waiting(&self, waits: bool) {
        let since = waits.then(termloop_platform::current_epoch_ms);
        let note = |measure: &mut RunMeasure| measure.waiting_since_epoch_ms = since;
        self.runtime.measures.note(&self.run_id, note);
    }

    /// One that gave up leaves no record, only its wait.
    pub(super) fn note_waited(&self, waited: Duration) {
        self.runtime.measures.note(&self.run_id, |measure| {
            measure.waited_ms += waited.as_millis() as u64;
        });
    }

    pub(super) fn note_disk(&self, used_kb: u64) {
        let used = used_kb.div_ceil(1_024);
        self.runtime.measures.note(&self.run_id, |measure| {
            measure.disk_peak_mb = Some(measure.disk_peak_mb.unwrap_or(0).max(used));
        });
    }

    /// Asks, before the container goes, whether anything in it was killed for
    /// want of memory: the engine forgets it with the container.
    pub(super) fn note_killed(&self) {
        {
            let mut state = lock(&self.state);
            if std::mem::replace(&mut state.asked_if_killed, true) || state.knows_of_kill {
                return;
            }
        }
        let Some(killed) = self.was_ever_killed() else {
            return;
        };
        self.runtime.measures.note(&self.run_id, |measure| {
            measure.killed_for_memory = Some(killed || measure.killed_for_memory == Some(true));
        });
    }

    /// Whether anything in it was killed for want of memory so far. `None`
    /// when the engine does not say.
    pub(super) fn was_ever_killed(&self) -> Option<bool> {
        let format = "{{.State.OOMKilled}}";
        let ask = ["inspect", "--type", "container", "--format", format, "--"];
        let answer = self
            .runtime
            .call(&[&ask[..], &[&self.name]].concat(), INSPECT_TIMEOUT)
            .filter(ContainerAnswer::success)?;
        match answer.stdout.trim_ascii() {
            b"true" => Some(true),
            b"false" => Some(false),
            _ => None,
        }
    }

    /// Counts a command that was killed for memory until the same one runs to
    /// its end: then the run lost nothing.
    pub(super) fn note_kill(&self, text: &str, was_killed: bool) {
        let mut state = lock(&self.state);
        if !state.knows_of_kill {
            return;
        }
        if was_killed {
            state.killed.insert(text.to_owned());
        } else {
            state.killed.remove(text);
        }
        let killed = !state.killed.is_empty();
        drop(state);
        self.runtime.measures.note(&self.run_id, |measure| {
            measure.killed_for_memory = Some(killed);
        });
    }

    /// Something in its own Docker was. Nobody can tell whether a later try
    /// made up for it, so it stays counted.
    pub(super) fn note_kill_in_docker(&self) {
        lock(&self.state).killed.insert(String::new());
        self.runtime.measures.note(&self.run_id, |measure| {
            measure.killed_for_memory = Some(true);
        });
    }

    pub(super) fn note_to_try_alone(&self) {
        let note = |measure: &mut RunMeasure| measure.to_try_alone = true;
        self.runtime.measures.note(&self.run_id, note);
    }

    /// Its containers are gone, so nothing of it is measured any more.
    pub(super) fn note_gone(&self) {
        if let Some(watched) = self.runtime.measures.watch().runs.get_mut(&self.run_id)
            && watched.containers.first() == Some(&self.name)
        {
            watched.containers.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_engines_print_and_nothing_odd() {
        let read = |line| usage(line).map(|(_, usage)| (usage.memory_mb, usage.cpu_percent));
        assert_eq!(read("a\t1.5GiB / 7.7GiB\t153.40%"), Some((1_536, 153)));
        assert_eq!(read("a\t512KiB / 2GiB\t0.00%"), Some((1, 0)));
        // Podman counts in thousands.
        assert_eq!(read("a\t104.9MB / 2.147GB\t3.7%"), Some((101, 4)));
        assert_eq!(read("a\t0B / 0B\t0.00%"), Some((0, 0)));
        for odd in [
            "",
            "a",
            "a\t-- / --\t--",
            "a\t12 / 13\t1%",
            "a\t1.5XiB / 2GiB\t1%",
            "a\tNaNMiB / 2GiB\t1%",
            "a\t-5MiB / 2GiB\t1%",
            "a\t5MiB / 2GiB\tinf%",
        ] {
            assert_eq!(read(odd), None, "{odd}");
        }
    }
}
