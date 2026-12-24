//! The container engine as admins and the Docker setup agent see it: what
//! runs used, whether the engine is big enough, and what it should have. It
//! only looks and advises. Losing its files costs nothing but the history.
//!
//! Every call of [`ContainerEngineWatch`] blocks and none may be made under
//! the core lock.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::{Value, json};
use termloop_domain::{RunNetwork, may_not_be_public};
use termloop_observability::{
    CONTAINER_HISTORY_KEPT_MS, ContainerCommandRecord, ContainerHistory, ContainerPoint,
    ContainerRunRecord,
};

use crate::companion_integrations::steward::bounded_excerpt;
use crate::runtime::playbook_evaluation::run_container::images::EngineMachine;
use crate::runtime::playbook_evaluation::run_container::measures::RunMeasure;
use crate::runtime::playbook_evaluation::run_container::proxy::PROXY_MEMORY_MB;
use crate::runtime::playbook_evaluation::workspace::run_record::EndedContainerRun;
use crate::{ContainerRuntime, ContainerRuntimeState, CoreRuntime, ServerHealthSpan};

pub(crate) mod capacity;
pub(crate) mod for_agent;
pub(crate) mod limits;
pub(crate) mod resize;
pub(crate) use resize::desktop_disk_folder;
pub(crate) mod sizing;

use sizing::{Basis, Need, Reason};

const DIRECTORY: &str = "container-history.v1";
const WARNING_MAX_BYTES: usize = 1_024;
/// Of those an earlier server kept.
const LEARNED_COMMANDS_MAX: usize = 2_000;
const REPORT_RUNS_MAX: usize = 50;
const DAY_MS: u64 = 24 * 60 * 60 * 1_000;

/// A Project whose run environment is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EngineProject {
    pub(crate) project_id: String,
    pub(crate) limit_mb: u32,
    /// Of the proxy its runs have.
    pub(crate) proxy_mb: u32,
    /// What a heavy command of it needs.
    pub(crate) expected_mb: u32,
    /// The highest recent peak, and of how many runs.
    pub(crate) measured: Option<(u32, usize)>,
}

impl EngineProject {
    /// What one run needs. One that reaches its limit needs more than it has.
    pub(crate) fn need(&self, reaches_limit: bool) -> Need {
        let mut reasons = Vec::new();
        if let Some((peak, count)) = self.measured {
            reasons.push(Reason::peak(peak, count));
        }
        reasons.push(Reason::mb("runLimit", self.limit_mb));
        if self.proxy_mb > 0 {
            reasons.push(Reason::mb("proxy", self.proxy_mb));
        }
        Need {
            basis: if self.measured.is_some() || reaches_limit {
                Basis::Measured
            } else {
                Basis::RunLimit
            },
            per_run_mb: if reaches_limit {
                sizing::higher_limit(self.limit_mb).saturating_add(self.proxy_mb)
            } else {
                self.expected_mb.saturating_add(self.proxy_mb)
            },
            reasons,
        }
    }
}

/// What core knows at one moment. A copy, so nothing is read or rendered
/// under the core lock.
#[derive(Default)]
pub struct ContainerEngineView {
    /// Core cannot say it without asking the engine, so the server adds it.
    pub runtime: Option<ContainerRuntimeState>,
    pub(crate) machine: Option<EngineMachine>,
    pub(crate) computer_memory_mb: Option<u32>,
    /// As many jobs work at once.
    pub(crate) jobs_at_once: u32,
    pub(crate) projects: Vec<EngineProject>,
    pub(crate) at_work: Vec<(ContainerRunRecord, RunMeasure)>,
    /// Every Project there is.
    pub(crate) project_ids: HashSet<String>,
}

pub(crate) fn computer_memory_mb() -> Option<u32> {
    u32::try_from(termloop_platform::total_memory_bytes()? >> 20).ok()
}

impl ContainerEngineView {
    /// Every Project there is.
    pub fn project_ids(&self) -> &HashSet<String> {
        &self.project_ids
    }

    /// The Projects whose commands wait for memory now, and since when.
    pub(crate) fn waiting(&self) -> impl Iterator<Item = (&str, u64)> {
        self.at_work.iter().filter_map(|(run, measure)| {
            Some((run.project_id.as_str(), measure.waiting_since_epoch_ms?))
        })
    }

    pub fn engine_memory_mb(&self) -> Option<u32> {
        self.machine.map(|machine| machine.memory_mb)
    }
}

impl CoreRuntime {
    /// `None` when no Project uses the engine: then there is no reason to ask
    /// it anything.
    pub fn used_run_containers(&self) -> Option<Arc<ContainerRuntime>> {
        let mut projects = self.store.projects().iter();
        projects
            .any(|project| self.environment_for_changes(&project.id).is_ok())
            .then(|| self.run_containers())
            .flatten()
    }

    pub(crate) fn engine_project(&self, project_id: &str) -> Option<EngineProject> {
        let environment = self.environment_for_changes(project_id).ok()?;
        let (expected_mb, measured) = self.command_memory(&environment);
        let has_proxy = environment.network == RunNetwork::AllowList;
        Some(EngineProject {
            limit_mb: environment.memory_mb,
            proxy_mb: if has_proxy { PROXY_MEMORY_MB } else { 0 },
            expected_mb,
            measured,
            project_id: environment.project_id,
        })
    }

    /// Quick: it reads memory only.
    pub fn container_engine_view(&self) -> ContainerEngineView {
        let projects = self
            .store
            .projects()
            .iter()
            .filter_map(|project| self.engine_project(&project.id))
            .collect();
        ContainerEngineView {
            runtime: None,
            machine: self.engine_machine(),
            computer_memory_mb: computer_memory_mb(),
            jobs_at_once: self.run_limits().jobs_at_once,
            projects,
            at_work: self.container_runs_at_work(),
            project_ids: self
                .store
                .projects()
                .iter()
                .map(|project| project.id.clone())
                .collect(),
        }
    }
}

/// What the server keeps of everything that had a container.
pub struct ContainerEngineWatch {
    state_directory: PathBuf,
    known: Mutex<Option<ContainerHistory>>,
}

impl ContainerEngineWatch {
    /// Reads and writes nothing yet.
    pub fn new(state_directory: &Path) -> Self {
        Self {
            state_directory: state_directory.to_owned(),
            known: Mutex::default(),
        }
    }

    fn known(&self) -> MutexGuard<'_, Option<ContainerHistory>> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn with<T>(&self, now: u64, use_it: impl FnOnce(&mut ContainerHistory) -> T) -> T {
        let mut known = self.known();
        let history = known.get_or_insert_with(|| {
            let directory = self.state_directory.join(DIRECTORY);
            // Without it nothing outlives the server, which is no reason to stop.
            let _ = termloop_platform::ensure_private_directory(&directory);
            ContainerHistory::open(&directory, now)
        });
        use_it(history)
    }

    /// The runs of earlier servers, for what new ones are expected to use.
    pub fn runs(&self, now: u64) -> Vec<ContainerRunRecord> {
        self.with(now, |history| history.runs().to_vec())
    }

    /// The same of the last commands.
    pub fn recent_commands(&self, now: u64) -> Vec<ContainerCommandRecord> {
        self.with(now, |history| history.recent_commands(LEARNED_COMMANDS_MAX))
    }

    /// Adds what ended and was measured since the last call, and forgets
    /// Projects that are gone.
    pub fn keep(
        &self,
        ended: Vec<EndedContainerRun>,
        points: Vec<ContainerPoint>,
        projects: &HashSet<String>,
        now: u64,
    ) {
        self.with(now, |history| {
            for run in ended {
                history.add_run(run.record, run.commands, now);
            }
            if !points.is_empty() {
                history.add_points(points, now);
            }
            history.keep_projects(projects, now);
        });
    }

    /// Keeps why the engine failed, without anything of the computer.
    pub fn keep_warning(&self, text: &str, now: u64) {
        let text = if may_not_be_public(text) {
            "The engine's words are left out: they look like they hold a secret.".to_owned()
        } else {
            let state_directory = self.state_directory.to_string_lossy();
            bounded_excerpt(&without_paths(text, &state_directory), WARNING_MAX_BYTES)
        };
        self.with(now, |history| history.add_warning(text, now));
    }

    /// `containerEngine.capacity`.
    pub fn capacity(&self, view: &ContainerEngineView, now: u64) -> Value {
        self.with(now, |history| capacity::of(view, history.runs(), now))
    }

    /// `containerEngine.get`.
    pub fn report(&self, view: &ContainerEngineView, span: ServerHealthSpan, now: u64) -> Value {
        self.with(now, |history| {
            let kept = history
                .runs()
                .iter()
                .rev()
                .filter(|run| view.project_ids.contains(&run.project_id))
                .map(|run| run_row(run, true));
            let runs = view.at_work.iter().map(row_at_work);
            json!({
                "nowEpochMs": now,
                "capacity": capacity::of(view, history.runs(), now),
                "points": points(history, span, now),
                "projects": view.projects.iter().take(500).map(|project| {
                    let need = capacity::need_of(project, view, history.runs(), now);
                    let mut row = json!({
                        "projectId": project.project_id,
                        "limitMb": project.limit_mb,
                        "expectedMb": project.expected_mb,
                        "measuredRunCount": project.measured.map_or(0, |(_, count)| count),
                        "sizing": sizing::sizing(need, view.machine, view.computer_memory_mb, view.jobs_at_once),
                    });
                    if let Some((peak, _)) = project.measured {
                        row["highestPeakMb"] = json!(peak);
                    }
                    row
                }).collect::<Vec<_>>(),
                "runs": runs.chain(kept).take(REPORT_RUNS_MAX).collect::<Vec<_>>(),
            })
        })
    }
}

fn points(history: &ContainerHistory, span: ServerHealthSpan, now: u64) -> Value {
    let span_ms = match span {
        ServerHealthSpan::Day => DAY_MS,
        ServerHealthSpan::Week => 7 * DAY_MS,
    };
    json!(history.view(span_ms.min(CONTAINER_HISTORY_KEPT_MS), now))
}

/// The same of one that is at work.
fn row_at_work((run, measure): &(ContainerRunRecord, RunMeasure)) -> Value {
    let mut row = run_row(run, false);
    if let Some(since) = measure.waiting_since_epoch_ms {
        row["waitingSinceEpochMs"] = json!(since);
    }
    row
}

/// One row for clients and the agent. What is not known is absent.
fn run_row(run: &ContainerRunRecord, is_over: bool) -> Value {
    let mut row = json!({
        "id": run.id,
        "kind": run.kind,
        "projectId": run.project_id,
        "startedAtEpochMs": run.started_at_epoch_ms,
        "memoryLimitMb": run.memory_limit_mb,
        "cpuLimit": run.cpu_limit,
        "diskLimitMb": run.disk_limit_mb,
        "expectedMb": run.expected_mb,
        "commandCount": run.command_count,
        "failedCommandCount": run.failed_command_count,
    });
    let mut set = |name: &str, value: Option<Value>| {
        if let Some(value) = value {
            row[name] = value;
        }
    };
    set("image", (!run.image.is_empty()).then(|| json!(run.image)));
    set(
        "run",
        run.run
            .as_ref()
            .map(|(kind, id)| json!({"kind": kind, "id": id})),
    );
    let title = run.title.as_ref().filter(|title| !title.is_empty());
    set("title", title.map(|title| json!(title)));
    set(
        "finishedAtEpochMs",
        is_over.then(|| json!(run.finished_at_epoch_ms)),
    );
    set(
        "outcome",
        run.outcome.as_ref().map(|outcome| json!(outcome)),
    );
    set("memoryPeakMb", run.memory_peak_mb.map(|mb| json!(mb)));
    set("cpuPeakPercent", run.cpu_peak_percent.map(|cpu| json!(cpu)));
    set(
        "cpuAveragePercent",
        run.cpu_average_percent.map(|cpu| json!(cpu)),
    );
    set(
        "killedForMemory",
        run.killed_for_memory.map(|killed| json!(killed)),
    );
    set("diskPeakMb", run.disk_peak_mb.map(|mb| json!(mb)));
    set("engineMemoryMb", run.engine_memory_mb.map(|mb| json!(mb)));
    if let Some((ms, reason)) = &run.waited {
        set("waitedMs", Some(json!(ms)));
        set("waitReason", Some(json!(reason)));
    }
    row
}

/// `text` with every absolute path but those below `state_directory` left
/// out, and that one shortened to a word.
fn without_paths(text: &str, state_directory: &str) -> String {
    let text = text.replace(state_directory, "(state folder)");
    let mut kept = String::with_capacity(text.len());
    let mut rest = text.as_str();
    let is_word =
        |character: char| !character.is_whitespace() && !"\"'`,;()[]{}<>|=".contains(character);
    while let Some(start) = rest.find(is_word) {
        kept.push_str(&rest[..start]);
        rest = &rest[start..];
        let end = rest
            .find(|character| !is_word(character))
            .unwrap_or(rest.len());
        let word = &rest[..end];
        let drive = word.as_bytes().get(1) == Some(&b':') && word.contains('\\');
        let below_state = kept.ends_with("(state folder)");
        if (word.starts_with('/') && word.len() > 1 && !below_state)
            || word.contains(":/") && !word.contains("://")
            || drive
        {
            kept.push_str("(path)");
        } else {
            kept.push_str(word);
        }
        rest = &rest[end..];
    }
    kept.push_str(rest);
    kept
}

#[cfg(test)]
mod tests;
