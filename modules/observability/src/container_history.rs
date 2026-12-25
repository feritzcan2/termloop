//! What had a container on a server, for ninety days: runs with what they
//! used, their commands, the engine's warnings, and the memory used over time.
//!
//! Each kind has a file of its own with one entry per line, which grows by
//! appending and is written anew, without the oldest, once it is too large. It
//! decides nothing: a line that cannot be read is left out, and a file that
//! cannot be read starts afresh.

use std::collections::HashSet;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

const DAY_MS: u64 = 24 * 60 * 60 * 1_000;
/// How far back everything is kept.
pub const CONTAINER_HISTORY_KEPT_MS: u64 = 90 * DAY_MS;
const RUNS_MAX_BYTES: usize = 16 * 1_024 * 1_024;
const COMMANDS_MAX_BYTES: usize = 64 * 1_024 * 1_024;
const WARNINGS_MAX_BYTES: usize = 2 * 1_024 * 1_024;
const POINTS_MAX_BYTES: usize = 8 * 1_024 * 1_024;
/// The most points one view has.
const VIEW_POINTS: u64 = 288;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ContainerRunKind {
    Run,
    CacheWarmUp,
    SetUp,
    /// The tracked branch, built for the runs to come.
    BranchBuild,
}

/// Something that had a place for a container. What is not known is absent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContainerRunRecord {
    pub id: String,
    pub kind: ContainerRunKind,
    pub project_id: String,
    /// Where the list of runs has it: its kind there and its id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<(String, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub started_at_epoch_ms: u64,
    pub finished_at_epoch_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    /// The end of what failed, when no command of it says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub image: String,
    pub memory_limit_mb: u32,
    pub cpu_limit: u32,
    pub disk_limit_mb: u32,
    /// The most any of its commands was expected to need.
    pub expected_mb: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_memory_mb: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// How long its commands waited, and what for.
    pub waited: Option<(u64, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_peak_mb: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_peak_percent: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_average_percent: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub killed_for_memory: Option<bool>,
    /// The most that all containers of the engine used together meanwhile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_used_peak_mb: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_peak_mb: Option<u64>,
    pub command_count: u32,
    pub failed_command_count: u32,
}

/// One command of a run. What it printed is untrusted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContainerCommandRecord {
    pub run_id: String,
    pub project_id: String,
    pub started_at_epoch_ms: u64,
    pub duration_ms: u64,
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub output_end: String,
    /// Its command or output looked like it held a secret and was not kept.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub withheld: bool,
    /// How long it waited for memory before it started.
    #[serde(default)]
    pub waited_ms: u64,
    #[serde(default)]
    pub expected_mb: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_peak_mb: Option<u32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub killed_for_memory: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContainerWarning {
    pub at_epoch_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContainerPoint {
    pub at_epoch_ms: u64,
    pub memory_used_mb: u64,
    pub run_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_memory_mb: Option<u32>,
}

trait Entry: Serialize + DeserializeOwned {
    fn at(&self) -> u64;
    fn project_id(&self) -> Option<&str> {
        None
    }
}

impl Entry for ContainerRunRecord {
    fn at(&self) -> u64 {
        self.finished_at_epoch_ms
    }
    fn project_id(&self) -> Option<&str> {
        Some(&self.project_id)
    }
}
impl Entry for ContainerCommandRecord {
    fn at(&self) -> u64 {
        self.started_at_epoch_ms
    }
    fn project_id(&self) -> Option<&str> {
        Some(&self.project_id)
    }
}
impl Entry for ContainerWarning {
    fn at(&self) -> u64 {
        self.at_epoch_ms
    }
}
impl Entry for ContainerPoint {
    fn at(&self) -> u64 {
        self.at_epoch_ms
    }
}

/// One file of entries, the oldest first.
struct Journal<T> {
    path: PathBuf,
    max_bytes: usize,
    bytes: usize,
    /// It has something that is no entry, or could not be read.
    damaged: bool,
    entries: PhantomData<T>,
}

impl<T: Entry> Journal<T> {
    fn open(path: PathBuf, max_bytes: usize, now: u64) -> (Self, Vec<T>) {
        let mut journal = Self {
            path,
            max_bytes,
            bytes: 0,
            damaged: false,
            entries: PhantomData,
        };
        let entries = journal.prune(now, |_| true);
        (journal, entries)
    }

    fn read(&mut self) -> Vec<T> {
        match termloop_platform::read_bounded_file_if_present(&self.path, self.max_bytes + 1_024) {
            Ok(None) => {
                self.bytes = 0;
                Vec::new()
            }
            Ok(Some(bytes)) => {
                self.bytes = bytes.len();
                bytes
                    .split(|byte| *byte == b'\n')
                    .filter(|line| !line.is_empty())
                    .filter_map(|line| {
                        let entry = serde_json::from_slice(line).ok();
                        self.damaged |= entry.is_none();
                        entry
                    })
                    .collect()
            }
            Err(_) => {
                self.damaged = true;
                Vec::new()
            }
        }
    }

    /// Drops what is too old or not to be kept, and when the file is full a
    /// quarter of it.
    fn prune(&mut self, now: u64, keep: impl Fn(&T) -> bool) -> Vec<T> {
        let mut entries = self.read();
        let before = entries.len();
        let from = now.saturating_sub(CONTAINER_HISTORY_KEPT_MS);
        entries.retain(|entry| entry.at() >= from && keep(entry));
        let full = self.bytes > self.max_bytes / 4 * 3;
        if full || self.damaged || entries.len() != before {
            self.write_anew(&mut entries);
        }
        entries
    }

    fn write_anew(&mut self, entries: &mut Vec<T>) {
        let lines = entries
            .iter()
            .map(|entry| serde_json::to_vec(entry).unwrap_or_default())
            .collect::<Vec<_>>();
        let mut size = lines.iter().map(|line| line.len() + 1).sum::<usize>();
        let mut left_out = 0;
        while size > self.max_bytes / 2 {
            size -= lines[left_out].len() + 1;
            left_out += 1;
        }
        entries.drain(..left_out);
        let mut bytes = Vec::with_capacity(size);
        for line in &lines[left_out..] {
            bytes.extend(line);
            bytes.push(b'\n');
        }
        if termloop_platform::atomic_replace_private_file(&self.path, &bytes).is_ok() {
            self.bytes = size;
            self.damaged = false;
        }
    }

    /// Whether the file has to be written anew before it can take these.
    fn append(&mut self, entries: &[T]) -> bool {
        for entry in entries {
            let Ok(line) = serde_json::to_vec(entry) else {
                continue;
            };
            if self.damaged || self.bytes + line.len() + 1 > self.max_bytes {
                return true;
            }
            if termloop_platform::append_private_line(&self.path, &line, false).is_ok() {
                self.bytes += line.len() + 1;
            }
        }
        false
    }

    /// Adds `new` to the file and to what the caller holds of it.
    fn add(&mut self, held: &mut Vec<T>, new: Vec<T>, now: u64) {
        let is_full = self.append(&new);
        held.extend(new);
        if is_full {
            self.write_anew(held);
        }
        let from = now.saturating_sub(CONTAINER_HISTORY_KEPT_MS);
        held.retain(|entry| entry.at() >= from);
    }
}

pub struct ContainerHistory {
    runs: Vec<ContainerRunRecord>,
    warnings: Vec<ContainerWarning>,
    points: Vec<ContainerPoint>,
    run_file: Journal<ContainerRunRecord>,
    /// Too large to hold: read when somebody asks.
    command_file: Journal<ContainerCommandRecord>,
    warning_file: Journal<ContainerWarning>,
    point_file: Journal<ContainerPoint>,
    pruned_day: u64,
}

impl ContainerHistory {
    /// Reads what is kept in `directory`, which exists. Blocking, like every
    /// other call. It always succeeds; what cannot be read is not there.
    pub fn open(directory: &Path, now: u64) -> Self {
        let file = |name: &str| directory.join(name);
        let (run_file, runs) = Journal::open(file("runs.jsonl"), RUNS_MAX_BYTES, now);
        let (command_file, _) = Journal::open(file("commands.jsonl"), COMMANDS_MAX_BYTES, now);
        let (warning_file, warnings) =
            Journal::open(file("warnings.jsonl"), WARNINGS_MAX_BYTES, now);
        let (point_file, points) = Journal::open(file("memory.jsonl"), POINTS_MAX_BYTES, now);
        Self {
            runs,
            warnings,
            points,
            run_file,
            command_file,
            warning_file,
            point_file,
            pruned_day: now / DAY_MS,
        }
    }

    /// The oldest first.
    pub fn runs(&self) -> &[ContainerRunRecord] {
        &self.runs
    }

    pub fn warnings(&self) -> &[ContainerWarning] {
        &self.warnings
    }

    pub fn add_run(
        &mut self,
        run: ContainerRunRecord,
        commands: Vec<ContainerCommandRecord>,
        now: u64,
    ) {
        if self.command_file.append(&commands) {
            // The part that did not fit goes in once there is room.
            let mut all = self.command_file.read();
            let start = all.iter().filter(|known| known.run_id == run.id).count();
            all.extend(commands.into_iter().skip(start));
            self.command_file.write_anew(&mut all);
        }
        self.run_file.add(&mut self.runs, vec![run], now);
    }

    pub fn add_warning(&mut self, text: String, now: u64) {
        let warning = ContainerWarning {
            at_epoch_ms: now,
            text,
        };
        self.warning_file
            .add(&mut self.warnings, vec![warning], now);
    }

    pub fn add_points(&mut self, points: Vec<ContainerPoint>, now: u64) {
        self.point_file.add(&mut self.points, points, now);
    }

    /// The commands of one run in the order they ran.
    pub fn commands(&mut self, run_id: &str) -> Vec<ContainerCommandRecord> {
        let mut commands = self.command_file.read();
        commands.retain(|command| command.run_id == run_id);
        commands
    }

    /// The newest `most` of all runs, the oldest first. Reads their file.
    pub fn recent_commands(&mut self, most: usize) -> Vec<ContainerCommandRecord> {
        let mut commands = self.command_file.read();
        commands.split_off(commands.len().saturating_sub(most))
    }

    /// Forgets every other Project, and once a day what is too old. Cheap when
    /// there is nothing to forget.
    pub fn keep_projects(&mut self, projects: &HashSet<String>, now: u64) {
        let is_known = |id: Option<&str>| id.is_none_or(|id| projects.contains(id));
        let day = now / DAY_MS;
        if day == self.pruned_day && self.runs.iter().all(|run| is_known(run.project_id())) {
            return;
        }
        self.pruned_day = day;
        self.runs = self.run_file.prune(now, |run| is_known(run.project_id()));
        self.command_file
            .prune(now, |command| is_known(command.project_id()));
        self.warnings = self.warning_file.prune(now, |_| true);
        self.points = self.point_file.prune(now, |_| true);
    }

    /// The points of the last `span_ms`, each with the highest memory of a few
    /// minutes. A zero between two stretches of work stays.
    pub fn view(&self, span_ms: u64, now: u64) -> Vec<ContainerPoint> {
        let from = now.saturating_sub(span_ms);
        let stretch = (span_ms / VIEW_POINTS).max(1);
        let mut view = Vec::<ContainerPoint>::new();
        for point in self.points.iter().filter(|point| point.at_epoch_ms >= from) {
            match view.last_mut() {
                Some(last)
                    if last.at_epoch_ms / stretch == point.at_epoch_ms / stretch
                        && (last.run_count == 0) == (point.run_count == 0) =>
                {
                    if point.memory_used_mb >= last.memory_used_mb {
                        *last = ContainerPoint {
                            run_count: point.run_count.max(last.run_count),
                            ..*point
                        };
                    }
                }
                _ => view.push(*point),
            }
        }
        // Many short stretches of work can make more than two for each.
        let more = view.len().saturating_sub(500);
        view.drain(..more);
        view
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 200 * DAY_MS;

    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "termloop-container-history-{}",
                termloop_platform::generate_opaque_id()
            ));
            termloop_platform::ensure_private_directory(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn run(id: &str, project: &str, at: u64) -> ContainerRunRecord {
        serde_json::from_value(serde_json::json!({
            "id": id, "kind": "run", "projectId": project,
            "startedAtEpochMs": at - 1, "finishedAtEpochMs": at,
            "image": "node:22", "memoryLimitMb": 4096, "cpuLimit": 2, "diskLimitMb": 20480,
            "expectedMb": 4096, "commandCount": 1, "failedCommandCount": 0,
        }))
        .unwrap()
    }

    fn command(run: &str, project: &str, at: u64, output: &str) -> ContainerCommandRecord {
        ContainerCommandRecord {
            run_id: run.into(),
            project_id: project.into(),
            started_at_epoch_ms: at,
            duration_ms: 5,
            command: "npm test".into(),
            exit_code: Some(0),
            timed_out: false,
            output_end: output.into(),
            withheld: false,
            waited_ms: 0,
            expected_mb: 1_024,
            memory_peak_mb: None,
            killed_for_memory: false,
        }
    }

    fn ids(history: &ContainerHistory) -> Vec<&str> {
        history.runs().iter().map(|run| run.id.as_str()).collect()
    }

    #[test]
    fn it_outlives_the_server_and_forgets_the_old_and_deleted_projects() {
        let folder = Folder::new();
        let mut history = ContainerHistory::open(&folder.0, NOW);
        let old = NOW - CONTAINER_HISTORY_KEPT_MS + DAY_MS / 2;
        history.add_run(run("old", "acme", old), vec![], NOW);
        for (id, project) in [("one", "acme"), ("two", "octo")] {
            let commands = vec![
                command(id, project, NOW, "first"),
                command(id, project, NOW, ""),
            ];
            history.add_run(run(id, project, NOW), commands, NOW);
        }
        history.add_warning("the engine said no".into(), NOW);
        let mut history = ContainerHistory::open(&folder.0, NOW);
        assert_eq!(ids(&history), ["old", "one", "two"]);
        assert_eq!(history.commands("two").len(), 2);
        assert_eq!(history.warnings().len(), 1);

        let both = HashSet::from(["acme".to_owned(), "octo".to_owned()]);
        history.keep_projects(&both, NOW + DAY_MS);
        assert_eq!(ids(&history), ["one", "two"]);
        history.keep_projects(&HashSet::from(["acme".to_owned()]), NOW + DAY_MS);
        assert_eq!(ids(&history), ["one"]);
        assert!(history.commands("two").is_empty());
        let mut history = ContainerHistory::open(&folder.0, NOW + DAY_MS);
        assert_eq!(ids(&history), ["one"]);
        assert_eq!(history.commands("one")[0].output_end, "first");
    }

    #[test]
    fn a_full_file_loses_its_oldest_and_never_grows_over_its_limit() {
        let folder = Folder::new();
        let mut history = ContainerHistory::open(&folder.0, NOW);
        history.command_file.max_bytes = 4_000;
        history.run_file.max_bytes = 4_000;
        let text = "x".repeat(300);
        for index in 0..40 {
            let id = format!("run-{index}");
            let commands = vec![
                command(&id, "acme", NOW, &text),
                command(&id, "acme", NOW, &text),
            ];
            history.add_run(run(&id, "acme", NOW), commands, NOW);
            for name in ["runs.jsonl", "commands.jsonl"] {
                assert!(std::fs::metadata(folder.0.join(name)).unwrap().len() <= 4_000);
            }
            // The newest is always whole.
            assert_eq!(history.commands(&id).len(), 2);
            assert_eq!(history.runs().last().unwrap().id, id);
        }
        assert!(history.commands("run-0").is_empty() && history.runs().len() < 40);
    }

    #[test]
    fn a_broken_file_costs_only_what_cannot_be_read() {
        let folder = Folder::new();
        let mut history = ContainerHistory::open(&folder.0, NOW);
        history.add_run(run("one", "acme", NOW), vec![], NOW);
        let path = folder.0.join("runs.jsonl");
        let mut bytes = std::fs::read(&path).unwrap();
        bytes.extend(b"{\"id\": \"half");
        std::fs::write(&path, bytes).unwrap();
        std::fs::write(folder.0.join("commands.jsonl"), [0xff, 0, b'\n']).unwrap();
        let mut history = ContainerHistory::open(&folder.0, NOW);
        assert_eq!(ids(&history), ["one"]);
        history.add_run(
            run("two", "acme", NOW),
            vec![command("two", "acme", NOW, "fine")],
            NOW,
        );
        let mut history = ContainerHistory::open(&folder.0, NOW);
        assert_eq!(ids(&history), ["one", "two"]);
        assert_eq!(history.commands("two").len(), 1);
    }

    #[test]
    fn a_view_keeps_the_peaks_and_the_pauses() {
        let folder = Folder::new();
        let mut history = ContainerHistory::open(&folder.0, NOW);
        let point = |minutes: u64, used, runs| ContainerPoint {
            at_epoch_ms: NOW - DAY_MS + minutes * 60_000,
            memory_used_mb: used,
            run_count: runs,
            engine_memory_mb: Some(8_192),
        };
        history.add_points(
            vec![
                point(10, 100, 1),
                point(11, 900, 2),
                point(12, 300, 1),
                point(13, 0, 0),
                point(600, 50, 1),
            ],
            NOW,
        );
        let view = history.view(DAY_MS, NOW);
        assert_eq!(
            view.iter()
                .map(|point| (point.memory_used_mb, point.run_count))
                .collect::<Vec<_>>(),
            [(900, 2), (0, 0), (50, 1)]
        );
        assert!(history.view(60_000, NOW).is_empty());
    }
}
