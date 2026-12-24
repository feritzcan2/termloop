//! Whether this server leaks: what it used over the last days, and what its
//! ended runs left behind. It only looks. Nothing here stops, removes or
//! decides anything, and losing its files costs nothing but the history.
//!
//! Every call blocks and none may be made under the core lock.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use termloop_observability::{
    KEPT_MS, ServerMeasure, ServerMeasures, ServerSample, ServerTimeline, TrendState,
};

use crate::runtime::server_activity::{RunLabel, ServerActivity};
use left_behind::{LeftBehind, LeftBehindItem, LeftBehindKind};

mod left_behind;

const DIRECTORY: &str = "server-health.v1";
const SAMPLES_FILE: &str = "samples.jsonl";
const REMEMBERED_FILE: &str = "left-behind.json";
const REMEMBERED_BYTES_MAX: usize = 4 * 1_024 * 1_024;
const SAMPLE_EVERY_MS: u64 = 60 * 1_000;
/// What one walk through a folder may take.
const WALK_ENTRIES_MAX: usize = 3_000_000;
const WALK_TIME_MAX: Duration = Duration::from_secs(90);
/// Things a report lists. A server with more has the same problem as with
/// these.
const ITEMS_MAX: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerHealthSpan {
    Day,
    Week,
}

pub struct ServerHealth {
    state_directory: PathBuf,
    started_at_epoch_ms: u64,
    known: Mutex<Option<Known>>,
}

/// What there is once somebody looked for the first time.
struct Known {
    timeline: ServerTimeline,
    left_behind: LeftBehind,
    /// What of it is on disk.
    saved: Option<Vec<u8>>,
    sampled_minute: Option<u64>,
    /// Waits for the next sample.
    state_directory_bytes: Option<u64>,
    processes_listed: bool,
    containers: ContainerLook,
    looked_at_epoch_ms: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ContainerLook {
    /// No Project has a run environment, so nobody asked.
    NotAsked,
    Listed,
    NoAnswer,
}

impl ServerHealth {
    /// Reads and writes nothing yet.
    pub fn new(state_directory: &Path, started_at_epoch_ms: u64) -> Self {
        Self {
            state_directory: state_directory.to_owned(),
            started_at_epoch_ms,
            known: Mutex::default(),
        }
    }

    fn known(&self) -> MutexGuard<'_, Option<Known>> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.state_directory.join(DIRECTORY).join(name)
    }

    fn open(&self, now: u64) -> Known {
        // Without it nothing outlives the server, which is no reason to stop.
        let _ = termloop_platform::ensure_private_directory(&self.state_directory.join(DIRECTORY));
        let saved = termloop_platform::read_bounded_file_if_present(
            &self.file(REMEMBERED_FILE),
            REMEMBERED_BYTES_MAX,
        )
        .ok()
        .flatten();
        let remembered = saved
            .as_deref()
            .and_then(|bytes| serde_json::from_slice(bytes).ok())
            .unwrap_or_default();
        Known {
            timeline: ServerTimeline::open(&self.file(SAMPLES_FILE), now),
            left_behind: LeftBehind::new(remembered, &termloop_platform::boot_identity()),
            saved,
            sampled_minute: None,
            state_directory_bytes: None,
            processes_listed: false,
            containers: ContainerLook::NotAsked,
            looked_at_epoch_ms: None,
        }
    }

    /// Looks at the agents' processes, and takes a sample when a new minute
    /// began. For a call every few seconds: a process is only known as an
    /// agent's when it was seen below it.
    pub fn look(&self, activity: &ServerActivity, now: u64) {
        let running = termloop_platform::running_processes();
        let mut known = self.known();
        let known = known.get_or_insert_with(|| self.open(now));
        known.processes_listed = running.is_some();
        if let Some(running) = &running {
            known.left_behind.look_at_processes(
                activity,
                running,
                |id| termloop_platform::process_environment_value(id, "TERMLOOP_SESSION_ID"),
                now,
            );
        }
        let minute = now / SAMPLE_EVERY_MS;
        if known.sampled_minute == Some(minute) {
            return;
        }
        known.sampled_minute = Some(minute);
        let agents = running.as_deref().map(|running| {
            known
                .left_behind
                .measure(running, termloop_platform::process_memory_bytes)
        });
        let mut measures = ServerMeasures::default();
        for (measure, value) in [
            (
                ServerMeasure::ServerMemory,
                termloop_platform::process_memory_bytes(std::process::id()),
            ),
            (ServerMeasure::AgentMemory, agents.map(|(bytes, _)| bytes)),
            (
                ServerMeasure::AgentProcesses,
                agents.map(|(_, count)| count),
            ),
            (
                ServerMeasure::OpenFiles,
                termloop_platform::own_open_file_count(),
            ),
            (
                ServerMeasure::StateDirectory,
                known.state_directory_bytes.take(),
            ),
            (
                ServerMeasure::DiskFree,
                termloop_platform::free_disk_bytes(&self.state_directory),
            ),
            (
                ServerMeasure::MemoryFree,
                termloop_platform::available_memory_bytes(),
            ),
        ] {
            measures.set(measure, value);
        }
        known.timeline.add(ServerSample {
            at_epoch_ms: now,
            server_started_at_epoch_ms: self.started_at_epoch_ms,
            measures,
        });
        self.save(known);
    }

    /// Only when it changed. A failure is made up for by the next minute.
    fn save(&self, known: &mut Known) {
        let Ok(bytes) = serde_json::to_vec(known.left_behind.remembered()) else {
            return;
        };
        if known.saved.as_ref() != Some(&bytes)
            && termloop_platform::atomic_replace_private_file(&self.file(REMEMBERED_FILE), &bytes)
                .is_ok()
        {
            known.saved = Some(bytes);
        }
    }

    /// Looks for checkouts nobody needs, and asks the container engine when a
    /// Project has a run environment. It may take a minute, so it holds
    /// nobody up: neither a sample nor a report waits for it.
    pub fn look_at_checkouts_and_containers(&self, activity: &ServerActivity, now: u64) {
        let checkouts = left_behind::unneeded_checkouts(&self.state_directory, activity);
        let parts = activity
            .containers
            .as_ref()
            .map(|containers| containers.remaining_run_parts());
        let unmeasured = {
            let mut known = self.known();
            let known = known.get_or_insert_with(|| self.open(now));
            known
                .left_behind
                .look_at_things(&[LeftBehindKind::Checkout], checkouts, now);
            known.containers = match parts {
                None => ContainerLook::NotAsked,
                Some(None) => ContainerLook::NoAnswer,
                Some(Some(parts)) => {
                    known.left_behind.look_at_things(
                        &[LeftBehindKind::Container, LeftBehindKind::Network],
                        left_behind::ended_run_parts(activity, parts),
                        now,
                    );
                    ContainerLook::Listed
                }
            };
            known.looked_at_epoch_ms = Some(now);
            known.left_behind.unmeasured_checkouts(now)
        };
        for name in unmeasured {
            let bytes = walk(&self.state_directory.join(&name));
            if let Some(known) = self.known().as_mut() {
                known.left_behind.checkout_measured(name, bytes);
            }
        }
    }

    /// Measures the state directory, for the next sample. It may take more
    /// than a minute on a slow disk and holds nobody up either.
    pub fn measure_state_directory(&self, now: u64) {
        let bytes = walk(&self.state_directory);
        self.known()
            .get_or_insert_with(|| self.open(now))
            .state_directory_bytes = bytes;
    }

    /// `serverHealth.get`. What nobody looked at yet is absent.
    pub fn report(&self, span: ServerHealthSpan, now: u64) -> Value {
        let span_ms = match span {
            ServerHealthSpan::Day => KEPT_MS / 7,
            ServerHealthSpan::Week => KEPT_MS,
        };
        let known = self.known();
        let mut report = json!({
            "serverStartedAtEpochMs": self.started_at_epoch_ms,
            "nowEpochMs": now,
            "points": [],
            "restartsAtEpochMs": [],
            "measures": [],
            "leftBehind": { "items": [], "notChecked": [] },
        });
        let Some(known) = known.as_ref() else {
            return report;
        };
        let view = known.timeline.view(span_ms, now);
        report["points"] = view.points.iter().map(point).collect();
        report["restartsAtEpochMs"] = json!(view.restarts);
        report["measures"] = ServerMeasure::ALL
            .into_iter()
            .map(|measure| {
                let trend = known.timeline.trend(measure);
                let mut row = json!({
                    "measure": measure_name(measure),
                    "trend": trend_name(trend.state),
                });
                if let Some((at, value)) = known.timeline.newest(measure) {
                    row["value"] = json!(value);
                    row["atEpochMs"] = json!(at);
                }
                if let Some(since) = trend.since_epoch_ms {
                    row["change"] = json!(trend.change);
                    row["sinceEpochMs"] = json!(since);
                }
                row
            })
            .collect();
        // What an engine that no longer answers listed once is not known now.
        let hidden = |kind| {
            matches!(kind, LeftBehindKind::Container | LeftBehindKind::Network)
                && known.containers != ContainerLook::Listed
        };
        report["leftBehind"]["items"] = known
            .left_behind
            .items(now)
            .iter()
            .filter(|item| !hidden(item.kind))
            .take(ITEMS_MAX)
            .map(item)
            .collect();
        let mut not_checked = Vec::new();
        if known.looked_at_epoch_ms.is_some() {
            if !known.processes_listed {
                not_checked.push("processes");
            }
            if known.containers == ContainerLook::NoAnswer {
                not_checked.push("containers");
            }
        }
        report["leftBehind"]["notChecked"] = json!(not_checked);
        if let Some(at) = known.looked_at_epoch_ms {
            report["leftBehind"]["checkedAtEpochMs"] = json!(at);
        }
        report
    }
}

fn walk(directory: &Path) -> Option<u64> {
    termloop_platform::directory_disk_usage(
        directory,
        WALK_ENTRIES_MAX,
        Instant::now() + WALK_TIME_MAX,
    )
}

fn measure_name(measure: ServerMeasure) -> &'static str {
    match measure {
        ServerMeasure::ServerMemory => "serverMemoryBytes",
        ServerMeasure::AgentMemory => "agentMemoryBytes",
        ServerMeasure::AgentProcesses => "agentProcessCount",
        ServerMeasure::OpenFiles => "openFileCount",
        ServerMeasure::StateDirectory => "stateDirectoryBytes",
        ServerMeasure::DiskFree => "diskFreeBytes",
        ServerMeasure::MemoryFree => "memoryFreeBytes",
    }
}

fn trend_name(state: TrendState) -> &'static str {
    match state {
        TrendState::NotEnoughHistory => "notEnoughHistory",
        TrendState::Steady => "steady",
        TrendState::Changed => "changed",
        TrendState::Rising => "rising",
        TrendState::Falling => "falling",
    }
}

fn point(sample: &ServerSample) -> Value {
    let mut point = json!({ "atEpochMs": sample.at_epoch_ms });
    for measure in ServerMeasure::ALL {
        if let Some(value) = sample.measures.get(measure) {
            point[measure_name(measure)] = json!(value);
        }
    }
    point
}

fn item(item: &LeftBehindItem) -> Value {
    let mut row = json!({
        "kind": item.kind,
        "name": item.name,
        "sinceEpochMs": item.since_epoch_ms,
    });
    if let Some(count) = item.count {
        row["count"] = json!(count);
    }
    if let Some(bytes) = item.bytes {
        row["bytes"] = json!(bytes);
    }
    let RunLabel {
        project_id,
        kind,
        id,
        title,
    } = &item.label;
    if let Some(title) = title {
        row["title"] = json!(title);
    }
    if let Some(project_id) = project_id {
        row["projectId"] = json!(project_id);
        if let (Some(kind), Some(id)) = (kind, id) {
            row["run"] = json!({ "kind": kind, "id": id });
        }
    }
    row
}

#[cfg(test)]
mod tests;
