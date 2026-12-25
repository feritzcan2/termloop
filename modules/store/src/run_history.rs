//! Agent runs that left the current state, and notes about runs.
//!
//! The current state is one document written whole on every change, so it
//! keeps only the newest runs. A server that people look back on keeps more:
//! each Project has one file here, one JSON line per entry, which only grows
//! by appending until it is large enough to be written anew without what is
//! no longer kept.
//!
//! Nothing is decided from these files, and nothing else depends on them. A
//! run is added here before the state without it is written, so a crash in
//! between leaves it in both, where the current state counts. A file that is
//! missing or damaged costs the runs that cannot be read, never the start of
//! the server or a write of the state.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use termloop_domain::{
    AGENT_RUN_ACTIVITIES_MAX, AgentRunActivity, AgentRunKind, AgentRunNote,
    PAST_AGENT_RUNS_PER_KIND_MAX, PastAgentRun,
};

use super::{CoreWriteAuthority, CurrentState, Store};

const DIRECTORY: &str = "agent-runs.v1";
/// A file is written anew once it is this large, and then twice what it kept.
const COMPACT_AT_BYTES: u64 = 16 * 1_024 * 1_024;
/// A larger file is not one of ours.
const FILE_MAX_BYTES: u64 = 512 * 1_024 * 1_024;

// A line lives only while it is read or written, and nearly all are runs.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "line", rename_all = "camelCase")]
enum Line {
    Run {
        run: PastAgentRun,
    },
    Note {
        id: String,
        note: AgentRunNote,
    },
    /// What an agent said and did in a run that is over.
    Activity {
        kind: AgentRunKind,
        id: String,
        activity: AgentRunActivity,
    },
    /// The Project's checks were deleted: none above this line counts.
    ChecksDeleted,
}

/// What a write of the state has to do here too.
#[derive(Debug, Clone, Default)]
pub(crate) struct Pending {
    lines: Vec<(String, Line)>,
    deleted_projects: Vec<String>,
}

impl Pending {
    /// The run is about to leave the current state.
    pub(crate) fn past_run(&mut self, run: PastAgentRun) {
        self.lines
            .push((run.run().project_id().to_owned(), Line::Run { run }));
    }

    pub(crate) fn note(&mut self, project_id: &str, run_id: &str, note: AgentRunNote) {
        self.lines.push((
            project_id.to_owned(),
            Line::Note {
                id: run_id.to_owned(),
                note,
            },
        ));
    }

    pub(crate) fn checks_deleted(&mut self, project_id: &str) {
        self.lines
            .push((project_id.to_owned(), Line::ChecksDeleted));
    }

    pub(crate) fn project_deleted(&mut self, project_id: &str) {
        self.lines.retain(|(id, _)| id != project_id);
        self.deleted_projects.push(project_id.to_owned());
    }
}

/// Notes the title of a Task about to be deleted on its runs, and keeps those
/// that go with it.
pub(crate) fn keep_runs_of_deleted_task(state: &mut CurrentState, task_id: &str, title: &str) {
    let note = AgentRunNote {
        task_title: Some(title.to_owned()),
        ..AgentRunNote::default()
    };
    for run in &state.playbook_fixer_runs {
        if run.task_id == task_id {
            state
                .pending_runs
                .note(&run.project_id, &run.id, note.clone());
        }
    }
    for run in &state.playbook_action_runs {
        if run.task_id == task_id {
            state
                .pending_runs
                .note(&run.project_id, &run.id, note.clone());
            state
                .pending_runs
                .past_run(PastAgentRun::Action(run.clone()));
        }
    }
}

/// What is known of one Project's runs beside the current state.
#[derive(Debug, Default)]
pub struct ProjectRunHistory {
    runs: HashMap<(AgentRunKind, String), PastAgentRun>,
    notes: HashMap<String, AgentRunNote>,
    activities: HashMap<(AgentRunKind, String), AgentRunActivity>,
}

impl ProjectRunHistory {
    /// In no order. A run that is still in the current state may be among
    /// them, with an older result.
    pub fn runs(&self) -> impl Iterator<Item = &PastAgentRun> {
        self.runs.values()
    }

    pub fn note(&self, run_id: &str) -> Option<&AgentRunNote> {
        self.notes.get(run_id)
    }

    pub fn activity(&self, kind: AgentRunKind, id: &str) -> Option<&AgentRunActivity> {
        self.activities.get(&(kind, id.to_owned()))
    }

    fn add(&mut self, line: Line) {
        match line {
            Line::Run { run } => {
                self.runs
                    .insert((run.run().kind(), run.run().id().to_owned()), run);
            }
            Line::Note { id, note } => self.notes.entry(id).or_default().update(note),
            Line::Activity { kind, id, activity } => {
                self.activities.insert((kind, id), activity);
            }
            Line::ChecksDeleted => {
                self.runs
                    .retain(|(kind, _), _| *kind != AgentRunKind::Check);
                self.activities
                    .retain(|(kind, _), _| *kind != AgentRunKind::Check);
            }
        }
    }

    /// Leaves out what is more than is kept, the oldest first.
    fn trim(&mut self) {
        while self.activities.len() > AGENT_RUN_ACTIVITIES_MAX {
            let oldest = self
                .activities
                .iter()
                .min_by_key(|(_, activity)| activity.last_at_epoch_ms())
                .map(|(run, _)| run.clone());
            oldest.map(|run| self.activities.remove(&run));
        }
        for kind in [
            AgentRunKind::Check,
            AgentRunKind::Fix,
            AgentRunKind::Action,
            AgentRunKind::Work,
            AgentRunKind::Request,
            AgentRunKind::ContainerHelp,
            AgentRunKind::Setup,
            AgentRunKind::StepHelp,
        ] {
            let mut kept = self
                .runs
                .iter()
                .filter(|((of, _), _)| *of == kind)
                .map(|((_, id), run)| (run.run().at_epoch_ms(), id.clone()))
                .collect::<Vec<_>>();
            if kept.len() > PAST_AGENT_RUNS_PER_KIND_MAX {
                kept.sort_unstable();
                kept.truncate(kept.len() - PAST_AGENT_RUNS_PER_KIND_MAX);
                for (_, id) in kept {
                    self.runs.remove(&(kind, id));
                }
            }
        }
    }
}

pub(crate) struct RunHistory {
    directory: PathBuf,
    /// Only a server keeps more than the current state holds.
    keeps: bool,
    /// Read when somebody looks, and kept up to date from then on.
    read: HashMap<String, ProjectRunHistory>,
    compact_at: HashMap<String, u64>,
}

impl RunHistory {
    pub(crate) fn new(state_directory: &std::path::Path) -> Self {
        Self {
            directory: state_directory.join(DIRECTORY),
            keeps: false,
            read: HashMap::new(),
            compact_at: HashMap::new(),
        }
    }

    fn file(&self, project_id: &str) -> Option<PathBuf> {
        let plain = !project_id.is_empty()
            && project_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
        plain.then(|| self.directory.join(format!("{project_id}.jsonl")))
    }

    fn append(&mut self, project_id: &str, line: Line) {
        let Some(path) = self.file(project_id) else {
            return;
        };
        // A note that is lost costs a name; a run that is lost is gone.
        let durable = !matches!(line, Line::Note { .. });
        if let Ok(bytes) = serde_json::to_vec(&line)
            && termloop_platform::ensure_private_directory(&self.directory).is_ok()
        {
            let _ = termloop_platform::append_private_line(&path, &bytes, durable);
        }
        if let Some(read) = self.read.get_mut(project_id) {
            let trims = matches!(line, Line::Run { .. } | Line::Activity { .. });
            read.add(line);
            if trims {
                read.trim();
            }
        }
    }

    /// Runs before the state is written: a run is here before it leaves there.
    fn before_state_write(&mut self, lines: Vec<(String, Line)>) {
        if self.keeps {
            for (project_id, line) in lines {
                self.append(&project_id, line);
            }
        }
    }

    fn delete(&mut self, project_id: &str) {
        self.read.remove(project_id);
        self.compact_at.remove(project_id);
        if let Some(path) = self.file(project_id) {
            let _ = fs::remove_file(path);
        }
    }

    fn read_file(&self, project_id: &str) -> ProjectRunHistory {
        let mut history = ProjectRunHistory::default();
        let Some(path) = self.file(project_id) else {
            return history;
        };
        if !fs::metadata(&path).is_ok_and(|file| file.is_file() && file.len() <= FILE_MAX_BYTES) {
            return history;
        }
        let Ok(bytes) = fs::read(&path) else {
            return history;
        };
        for line in bytes.split(|byte| *byte == b'\n') {
            // One that a crash cut off, or that somebody changed, is left out.
            let Ok(line) = serde_json::from_slice::<Line>(line) else {
                continue;
            };
            if let Line::Run { run } = &line
                && (!run.run().is_valid() || run.run().project_id() != project_id)
            {
                continue;
            }
            history.add(line);
        }
        history.trim();
        history
    }

    fn is_large(&self, project_id: &str) -> bool {
        let at = self
            .compact_at
            .get(project_id)
            .copied()
            .unwrap_or(COMPACT_AT_BYTES);
        self.file(project_id)
            .and_then(|path| fs::metadata(path).ok())
            .is_some_and(|file| file.len() >= at)
    }

    /// Writes the file anew with only what is still kept. Notes stay for the
    /// runs here and those in the current state.
    fn compact(&mut self, project_id: &str, current: &HashSet<&str>) {
        let Some(path) = self.file(project_id) else {
            return;
        };
        let unread = (!self.read.contains_key(project_id)).then(|| self.read_file(project_id));
        let history = match &unread {
            Some(history) => history,
            None => &self.read[project_id],
        };
        let kept = history
            .runs
            .keys()
            .map(|(_, id)| id.as_str())
            .collect::<HashSet<_>>();
        let notes = history
            .notes
            .iter()
            .filter(|(id, _)| kept.contains(id.as_str()) || current.contains(id.as_str()))
            .map(|(id, note)| Line::Note {
                id: id.clone(),
                note: note.clone(),
            });
        let runs = history.runs().map(|run| Line::Run { run: run.clone() });
        let mut bytes = Vec::new();
        let activities = history
            .activities
            .iter()
            .map(|((kind, id), activity)| Line::Activity {
                kind: *kind,
                id: id.clone(),
                activity: activity.clone(),
            });
        for line in notes.chain(runs).chain(activities) {
            if serde_json::to_writer(&mut bytes, &line).is_err() {
                return;
            }
            bytes.push(b'\n');
        }
        let kept_bytes = bytes.len() as u64;
        // A failed one leaves the file as it was, and is not tried at once.
        let _ = termloop_platform::atomic_replace_private_file(&path, &bytes);
        self.compact_at.insert(
            project_id.to_owned(),
            COMPACT_AT_BYTES.max(kept_bytes.saturating_mul(2)),
        );
    }
}

impl CurrentState {
    fn run_ids(&self, project_id: &str) -> HashSet<&str> {
        let checks = self
            .playbook_evaluations
            .iter()
            .filter(|run| run.project_id == project_id)
            .map(|run| run.id.as_str());
        let fixes = self
            .playbook_fixer_runs
            .iter()
            .filter(|run| run.project_id == project_id)
            .map(|run| run.id.as_str());
        let actions = self
            .playbook_action_runs
            .iter()
            .filter(|run| run.project_id == project_id)
            .map(|run| run.id.as_str());
        let work = self
            .agent_work
            .iter()
            .filter(|run| run.project_id == project_id)
            .map(|run| run.id.as_str());
        let turns = self
            .requests
            .iter()
            .filter(|request| request.project_id == project_id)
            .filter_map(|request| Some(request.turn.as_ref()?.id.as_str()));
        let setups = self
            .environment_setups
            .iter()
            .filter(|setup| setup.project_id == project_id)
            .filter_map(|setup| Some(setup.agent_run.as_ref()?.id.as_str()));
        let helps = self
            .step_helps
            .iter()
            .filter(|run| run.project_id == project_id)
            .map(|run| run.id.as_str());
        checks
            .chain(helps)
            .chain(fixes)
            .chain(actions)
            .chain(work)
            .chain(turns)
            .chain(setups)
            .collect()
    }
}

impl Store {
    /// Whether runs that leave the current state are kept beside it. Off
    /// until a server turns it on; turning it off deletes nothing.
    pub fn keep_run_history(&mut self, _authority: &CoreWriteAuthority, keep: bool) {
        self.run_history.keeps = keep;
        // What a Project left here that was deleted while nobody could.
        // Without any Project the state itself may be the one that is missing.
        if keep
            && !self.state.projects.is_empty()
            && let Ok(entries) = fs::read_dir(&self.run_history.directory)
        {
            for path in entries.flatten().map(|entry| entry.path()) {
                let of_project = path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .is_some_and(|stem| self.state.projects.iter().any(|known| known.id == stem));
                if !of_project && path.extension().is_some_and(|kind| kind == "jsonl") {
                    let _ = fs::remove_file(path);
                }
            }
        }
    }

    pub fn keeps_run_history(&self) -> bool {
        self.run_history.keeps
    }

    /// Notes something about a run that its record does not say.
    pub fn note_agent_run(
        &mut self,
        _authority: &CoreWriteAuthority,
        project_id: &str,
        run_id: &str,
        note: AgentRunNote,
    ) {
        if self.run_history.keeps {
            let line = Line::Note {
                id: run_id.to_owned(),
                note,
            };
            self.run_history.append(project_id, line);
            self.compact_large_run_history(project_id);
        }
    }

    /// Keeps what an agent said and did in a run that is over.
    pub fn keep_agent_run_activity(
        &mut self,
        _authority: &CoreWriteAuthority,
        project_id: &str,
        (kind, id): (AgentRunKind, &str),
        activity: AgentRunActivity,
    ) {
        let is_known = self
            .state
            .projects
            .iter()
            .any(|known| known.id == project_id);
        if self.run_history.keeps && is_known {
            let line = Line::Activity {
                kind,
                id: id.to_owned(),
                activity,
            };
            self.run_history.append(project_id, line);
            self.compact_large_run_history(project_id);
        }
    }

    /// Reads what `project_run_history` returns. Later calls cost nothing.
    pub fn read_run_history(&mut self, project_id: &str) {
        if !self.run_history.read.contains_key(project_id) {
            let history = self.run_history.read_file(project_id);
            self.run_history.read.insert(project_id.to_owned(), history);
        }
    }

    /// `None` until it was read.
    pub fn project_run_history(&self, project_id: &str) -> Option<&ProjectRunHistory> {
        self.run_history.read.get(project_id)
    }

    fn compact_large_run_history(&mut self, project_id: &str) {
        if self.run_history.is_large(project_id) {
            self.run_history
                .compact(project_id, &self.state.run_ids(project_id));
        }
    }

    /// Writes the state, and beside it what left the state with this write.
    pub(crate) fn persist(&mut self) -> Result<(), super::StoreError> {
        let Pending {
            lines,
            deleted_projects,
        } = std::mem::take(&mut self.state.pending_runs);
        let grown = lines
            .iter()
            .map(|(project_id, _)| project_id.clone())
            .collect::<HashSet<_>>();
        self.run_history.before_state_write(lines);
        self.state.schema_version = super::schema_version::to_write(&self.state);
        self.persisted_bytes = super::persist_state(&self.path, &self.state, self.persisted_bytes)?;
        for project_id in deleted_projects {
            self.run_history.delete(&project_id);
        }
        if self.run_history.keeps {
            for project_id in grown {
                self.compact_large_run_history(&project_id);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
