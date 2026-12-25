//! The disk budget of a run whose files are in volumes of the engine. Engines
//! rarely cap a volume, so the daemon measures it: every few seconds while the
//! run lasts and after each command, before its result is returned. This is a
//! watchdog and no quota: a run can be over for as long as one round takes,
//! and a file that is deleted but still open is not seen.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::cache_layer::{CHANGED_FILES, MEASURE_LAYERED, MEASURE_ON_TREE};
use super::kept_tree;
use super::own_docker::docker_name;
use super::{ContainerAnswer, RunCommandRefusal, RunContainer, lock};

/// The pause between two rounds.
const MEASURE_INTERVAL: Duration = Duration::from_secs(5);
const MEASURE_TIMEOUT: Duration = Duration::from_secs(30);
/// A round that got no answer is asked again: the end of a command that ran
/// out of time also kills what measures at that moment.
pub(super) const MEASURE_ATTEMPTS: usize = 3;
const MEASURE_PAUSE: Duration = Duration::from_millis(200);
/// How long a run may go on while the engine is too slow to measure it, as one
/// short of memory is.
const UNMEASURED_FOR: Duration = Duration::from_secs(2 * 60);

/// Kilobytes in use below each argument, one line each. A folder its owner
/// closed is opened first, so it cannot hide what is in it.
pub(super) const MEASURE: &str = r#"find "$@" -type d ! -perm -500 -exec chmod u+rwx {} \; 2>/dev/null; du -sk -- "$@" 2>/dev/null; exit 0"#;

/// Why there is no size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Unmeasured {
    /// The engine did not answer in time.
    Late,
    /// What came is no size.
    Odd,
}

fn in_time(answer: Option<ContainerAnswer>) -> Result<ContainerAnswer, Unmeasured> {
    match answer {
        Some(answer) if answer.success() => Ok(answer),
        Some(ContainerAnswer { code: None, .. }) => Err(Unmeasured::Late),
        _ => Err(Unmeasured::Odd),
    }
}

/// What is measured, and what it may hold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DiskBudget {
    pub(super) folders: Vec<&'static str>,
    pub(super) limit_kb: u64,
    script: &'static str,
}

impl DiskBudget {
    /// With a layer over the shared cache or a kept tree, what the run changed
    /// in it counts and what lies below does not.
    pub(super) fn new(
        mut folders: Vec<&'static str>,
        layered: bool,
        on_tree: bool,
        root_is_writable: bool,
        limit_mb: u32,
    ) -> Option<Self> {
        if layered {
            folders.push(CHANGED_FILES);
        }
        if on_tree {
            for folder in folders.iter_mut().filter(|folder| **folder == "/workspace") {
                *folder = kept_tree::CHANGED_FILES;
            }
        }
        (root_is_writable || !folders.is_empty()).then(|| Self {
            folders,
            limit_kb: u64::from(limit_mb) * 1_024,
            script: match (on_tree, layered) {
                (true, _) => MEASURE_ON_TREE,
                (false, true) => MEASURE_LAYERED,
                (false, false) => MEASURE,
            },
        })
    }
}

impl RunContainer {
    /// Measures in the background until the run is over.
    pub(super) fn watch_disk(self: &Arc<Self>) -> std::io::Result<()> {
        if self.disk.is_none() {
            return Ok(());
        }
        let container = Arc::downgrade(self);
        std::thread::Builder::new()
            .name("run-disk-watch".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(MEASURE_INTERVAL);
                    let Some(container) = container.upgrade() else {
                        return;
                    };
                    if container.is_closed() || container.keep_disk_budget().is_err() {
                        return;
                    }
                }
            })
            .map(|_| ())
    }

    /// Measures once. A run over its budget, or one that no longer lets
    /// itself be measured, is ended here: its container goes with every
    /// process in it, and its volumes with it.
    pub(super) fn keep_disk_budget(&self) -> Result<(), RunCommandRefusal> {
        let Some(budget) = &self.disk else {
            return Ok(());
        };
        for attempt in 0..MEASURE_ATTEMPTS {
            if attempt > 0 {
                std::thread::sleep(MEASURE_PAUSE);
            }
            if self.is_closed() {
                return Err(self.refusal());
            }
            if lock(&self.state).becomes_an_image {
                return Ok(());
            }
            match self.used_kb(budget) {
                Ok(used) if used <= budget.limit_kb => {
                    lock(&self.state).unmeasured_since = None;
                    return Ok(());
                }
                Ok(_) => return Err(self.end_over_disk_budget()),
                // The next round asks again.
                Err(Unmeasured::Late) => {
                    let now = Instant::now();
                    let since = *lock(&self.state).unmeasured_since.get_or_insert(now);
                    if since.elapsed() < UNMEASURED_FOR {
                        return Ok(());
                    }
                    break;
                }
                Err(Unmeasured::Odd) => {}
            }
        }
        if lock(&self.state).becomes_an_image {
            return Ok(());
        }
        if self.is_running() {
            return Err(self.end_over_disk_budget());
        }
        self.close_and_remove();
        Err(self.refusal())
    }

    pub(super) fn end_over_disk_budget(&self) -> RunCommandRefusal {
        {
            let mut state = lock(&self.state);
            // One already closed ended for another reason.
            state.over_disk_budget |= !state.closed;
            state.closed = true;
        }
        self.remove();
        self.refusal()
    }

    pub(super) fn used_kb(&self, budget: &DiskBudget) -> Result<u64, Unmeasured> {
        let mut used = self.used_in_folders_kb(budget)?;
        if self.installs_programs {
            used += self.written_kb(&self.name)?;
        }
        if self.has_docker() {
            // It may end by itself, and then holds nothing that grows.
            used += self.written_kb(&docker_name(&self.name)).unwrap_or(0);
        }
        self.note_disk(used);
        Ok(used)
    }

    fn used_in_folders_kb(&self, budget: &DiskBudget) -> Result<u64, Unmeasured> {
        // Without an argument the folder it stands in would be measured.
        if budget.folders.is_empty() {
            return Ok(0);
        }
        let mut arguments = vec!["exec"];
        if self.installs_programs {
            // What root closed must not hide what is in it.
            arguments.extend(["--user", "0:0"]);
        }
        arguments.extend(["--", &self.name, "sh", "-c", budget.script, "termloop"]);
        arguments.extend(&budget.folders);
        let answer = in_time(self.runtime.call(&arguments, MEASURE_TIMEOUT))?;
        let sizes = String::from_utf8_lossy(&answer.stdout)
            .lines()
            .map(|line| line.split_whitespace().next()?.parse::<u64>().ok())
            .collect::<Option<Vec<_>>>()
            .filter(|sizes| sizes.len() == budget.folders.len());
        sizes.map(|sizes| sizes.iter().sum()).ok_or(Unmeasured::Odd)
    }

    /// What it holds beyond its image and its volumes.
    fn written_kb(&self, container: &str) -> Result<u64, Unmeasured> {
        let format = "{{.SizeRw}}";
        let ask = ["container", "inspect", "--size", "--format", format, "--"];
        let ask = [&ask[..], &[container]].concat();
        let answer = in_time(self.runtime.call(&ask, MEASURE_TIMEOUT))?;
        let bytes = String::from_utf8_lossy(&answer.stdout);
        let bytes = bytes.trim().parse::<u64>();
        bytes.map(|bytes| bytes / 1_024).or(Err(Unmeasured::Odd))
    }

    /// Whether the run was ended for its disk use.
    pub fn is_over_disk_budget(&self) -> bool {
        lock(&self.state).over_disk_budget
    }
}
