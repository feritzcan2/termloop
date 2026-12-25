//! The disk budget of a run whose files are in volumes of the engine. Engines
//! rarely cap a volume, so the daemon measures it: every few seconds while the
//! run lasts and after each command, before its result is returned. This is a
//! watchdog and no quota: a run can be over for as long as one round takes,
//! and a file that is deleted but still open is not seen.

use std::sync::Arc;
use std::time::Duration;

use super::cache_layer::{CHANGED_FILES, MEASURE_LAYERED};
use super::own_docker::docker_name;
use super::{RunCommandRefusal, RunContainer, lock};

/// The pause between two rounds.
const MEASURE_INTERVAL: Duration = Duration::from_secs(5);
const MEASURE_TIMEOUT: Duration = Duration::from_secs(30);
/// A round that got no answer is asked again: the end of a command that ran
/// out of time also kills what measures at that moment.
pub(super) const MEASURE_ATTEMPTS: usize = 3;
const MEASURE_PAUSE: Duration = Duration::from_millis(200);

/// Kilobytes in use below each argument, one line each. A folder its owner
/// closed is opened first, so it cannot hide what is in it.
pub(super) const MEASURE: &str = r#"find "$@" -type d ! -perm -500 -exec chmod u+rwx {} \; 2>/dev/null; du -sk -- "$@" 2>/dev/null; exit 0"#;

/// What is measured, and what it may hold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DiskBudget {
    pub(super) folders: Vec<&'static str>,
    pub(super) limit_kb: u64,
    script: &'static str,
}

impl DiskBudget {
    /// With a layer over the shared cache, what the run changed in it counts
    /// and the cache itself does not.
    pub(super) fn new(
        mut folders: Vec<&'static str>,
        layered: bool,
        root_is_writable: bool,
        limit_mb: u32,
    ) -> Option<Self> {
        if layered {
            folders.push(CHANGED_FILES);
        }
        (root_is_writable || !folders.is_empty()).then(|| Self {
            folders,
            limit_kb: u64::from(limit_mb) * 1_024,
            script: if layered { MEASURE_LAYERED } else { MEASURE },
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
                Some(used) if used <= budget.limit_kb => return Ok(()),
                Some(_) => return Err(self.end_over_disk_budget()),
                None => {}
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

    pub(super) fn used_kb(&self, budget: &DiskBudget) -> Option<u64> {
        let mut used = self.used_in_folders_kb(budget)?;
        if self.installs_programs {
            used += self.written_kb(&self.name)?;
        }
        if self.has_docker() {
            // It may end by itself, and then holds nothing that grows.
            used += self.written_kb(&docker_name(&self.name)).unwrap_or(0);
        }
        self.note_disk(used);
        Some(used)
    }

    fn used_in_folders_kb(&self, budget: &DiskBudget) -> Option<u64> {
        // Without an argument the folder it stands in would be measured.
        if budget.folders.is_empty() {
            return Some(0);
        }
        let mut arguments = vec!["exec"];
        if self.installs_programs {
            // What root closed must not hide what is in it.
            arguments.extend(["--user", "0:0"]);
        }
        arguments.extend(["--", &self.name, "sh", "-c", budget.script, "termloop"]);
        arguments.extend(&budget.folders);
        let answer = self.runtime.call(&arguments, MEASURE_TIMEOUT)?;
        if !answer.success() {
            return None;
        }
        let sizes = String::from_utf8(answer.stdout)
            .ok()?
            .lines()
            .map(|line| line.split_whitespace().next()?.parse::<u64>().ok())
            .collect::<Option<Vec<_>>>()?;
        (sizes.len() == budget.folders.len()).then(|| sizes.iter().sum::<u64>())
    }

    /// What it holds beyond its image and its volumes.
    fn written_kb(&self, container: &str) -> Option<u64> {
        let format = "{{.SizeRw}}";
        let ask = ["container", "inspect", "--size", "--format", format, "--"];
        let answer = self
            .runtime
            .call(&[&ask[..], &[container]].concat(), MEASURE_TIMEOUT)
            .filter(|answer| answer.success())?;
        let bytes = String::from_utf8(answer.stdout).ok()?;
        Some(bytes.trim().parse::<u64>().ok()? / 1_024)
    }

    /// Whether the run was ended for its disk use.
    pub(crate) fn is_over_disk_budget(&self) -> bool {
        lock(&self.state).over_disk_budget
    }
}
