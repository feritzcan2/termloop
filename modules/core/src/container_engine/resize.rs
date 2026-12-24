//! Lets an admin give Docker Desktop more memory from here: Docker stops, one
//! value of its settings changes, and it starts again. What the engine then
//! says it has decides whether that worked; if not, the old value comes back.
//!
//! Every step is written down before it is taken, so a server that stopped in
//! the middle ends the change when it is back. Nearly all of this blocks:
//! none of it may be called under the core lock.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use termloop_domain::PlaybookDecisionActor;

use super::{computer_memory_mb, sizing};
use crate::runtime::playbook_evaluation::run_container::images::{EngineKind, EngineMachine};
use crate::{ContainerRuntime, ContainerRuntimeState};

mod settings;

const FILE: &str = "container-engine-resize.v1.json";
const FILE_MAX_BYTES: usize = 256 * 1024;
const HISTORY_MAX: usize = 20;
/// As the contract bounds it.
const CHOICE_MIN_MB: u32 = 1_024;
const OTHERS_SHOWN_MAX: usize = 200;
const RUNS_MAY_TAKE_MS: u64 = 30 * 60 * 1_000;
const ENGINE_MAY_TAKE: Duration = Duration::from_secs(180);
const ENGINE_ASKED_EVERY: Duration = Duration::from_secs(3);
/// A virtual machine shows up to this part less than it was given.
const LOST_PART: u32 = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ResizeProblem {
    NotDockerDesktop,
    SystemUnsupported,
    DockerTooOld,
    SettingsUnreadable,
    EngineNotAnswering,
    ComputerTooSmall,
}

/// What can be chosen, as of the last look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResizeRange {
    problem: Option<ResizeProblem>,
    pub(crate) current_mb: Option<u32>,
    maximum_mb: Option<u32>,
    previous_mb: Option<u32>,
}

impl ResizeRange {
    fn none(problem: ResizeProblem) -> Self {
        Self {
            problem: Some(problem),
            current_mb: None,
            maximum_mb: None,
            previous_mb: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn possible(current_mb: u32, maximum_mb: u32) -> Self {
        Self {
            problem: None,
            current_mb: Some(current_mb),
            maximum_mb: Some(maximum_mb),
            previous_mb: None,
        }
    }

    pub(crate) fn is_possible(&self) -> bool {
        self.problem.is_none()
    }

    /// Only upwards and within what the computer can give, or back.
    pub(crate) fn allows(&self, memory_mb: u32) -> bool {
        let is_more = self.current_mb.is_some_and(|now| memory_mb > now)
            && self.maximum_mb.is_some_and(|most| memory_mb <= most);
        self.is_possible() && (is_more || self.previous_mb == Some(memory_mb))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResizeRefusal {
    NotPossible,
    AlreadyWorking,
    OutOfRange,
    /// These run too, and other ones than the admin agreed to stop.
    OtherContainers(Vec<String>),
    NotRunning,
    TooLate,
}

impl ResizeRefusal {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotPossible => "notPossible",
            Self::AlreadyWorking => "alreadyWorking",
            Self::OutOfRange => "outOfRange",
            Self::OtherContainers(_) => "otherContainers",
            Self::NotRunning => "notRunning",
            Self::TooLate => "tooLate",
        }
    }

    pub fn other_containers(&self) -> Option<Value> {
        let Self::OtherContainers(names) = self else {
            return None;
        };
        let shown = &names[..names.len().min(OTHERS_SHOWN_MAX)];
        Some(json!({ "count": names.len(), "names": shown }))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum ChangeState {
    Working,
    Succeeded,
    Cancelled,
    TakenBack,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Step {
    WaitingForRuns,
    Stopping,
    Starting,
    Checking,
    TakingBack,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Failure {
    RunsDidNotEnd,
    OtherContainers,
    SettingsUnreadable,
    DockerDidNotStop,
    DockerDidNotStart,
    WrongMemory,
    ServerRestarted,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Change {
    id: String,
    state: ChangeState,
    step: Step,
    from_mb: u32,
    to_mb: u32,
    /// What the settings held: nothing when it was left to Docker.
    #[serde(default)]
    set_before_mb: Option<u32>,
    /// What the engine said it had.
    engine_had_mb: u32,
    /// Running containers of others the admin agreed to stop.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    others: Vec<String>,
    #[serde(default)]
    failure: Option<Failure>,
    requested_by: PlaybookDecisionActor,
    started_at_epoch_ms: u64,
    #[serde(default)]
    finished_at_epoch_ms: Option<u64>,
}

impl Change {
    fn waits_until(&self) -> u64 {
        self.started_at_epoch_ms.saturating_add(RUNS_MAY_TAKE_MS)
    }

    /// Whether an engine with this memory is the one that was asked for.
    fn is_what_was_wanted(&self, engine_mb: u32) -> bool {
        let moved = if self.to_mb > self.from_mb {
            engine_mb > self.engine_had_mb
        } else {
            engine_mb < self.engine_had_mb
        };
        moved && engine_mb <= self.to_mb && engine_mb >= self.to_mb - self.to_mb / LOST_PART
    }

    fn row(&self) -> Value {
        let mut row = json!({
            "id": self.id,
            "state": self.state,
            "fromMb": self.from_mb,
            "toMb": self.to_mb,
            "requestedBy": self.requested_by,
            "startedAtEpochMs": self.started_at_epoch_ms,
        });
        if self.state == ChangeState::Working {
            row["step"] = json!(self.step);
        } else if let Some(failure) = self.failure {
            row["failure"] = json!(failure);
        }
        if let Some(at) = self.finished_at_epoch_ms {
            row["finishedAtEpochMs"] = json!(at);
        }
        row
    }
}

/// What outlives the server. The change is in it exactly until it is over.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Journal {
    #[serde(default)]
    change: Option<Change>,
    /// The newest first.
    #[serde(default)]
    history: Vec<Change>,
}

struct State {
    journal: Journal,
    range: ResizeRange,
    runs_left: usize,
}

/// What to do while runs are at work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BeforeStop {
    Wait,
    GoOn,
    /// Called off, or given up.
    Over,
}

pub struct EngineResize {
    path: PathBuf,
    settings: Option<PathBuf>,
    computer_memory_mb: Option<u32>,
    engine_may_take: Duration,
    engine_asked_every: Duration,
    state: Mutex<State>,
    /// Whether the engine answered when it was last asked and no change of
    /// ours had stopped it.
    runtime: Mutex<ContainerRuntimeState>,
}

/// Where Docker Desktop on this computer keeps the disk of its machine.
pub(crate) fn desktop_disk_folder() -> Option<PathBuf> {
    settings::disk_folder(&termloop_platform::docker_desktop_settings_file()?)
}

impl EngineResize {
    /// Reads what an earlier server left.
    pub fn open(state_directory: &Path) -> Self {
        let settings = termloop_platform::docker_desktop_settings_file();
        Self::with_settings(state_directory, settings)
    }

    fn with_settings(state_directory: &Path, settings: Option<PathBuf>) -> Self {
        let path = state_directory.join(FILE);
        let journal = termloop_platform::read_bounded_file_if_present(&path, FILE_MAX_BYTES)
            .ok()
            .flatten()
            .and_then(|bytes| serde_json::from_slice::<Journal>(&bytes).ok())
            .unwrap_or_default();
        let resize = Self {
            path,
            settings,
            computer_memory_mb: computer_memory_mb(),
            engine_may_take: ENGINE_MAY_TAKE,
            engine_asked_every: ENGINE_ASKED_EVERY,
            state: Mutex::new(State {
                journal,
                range: ResizeRange::none(ResizeProblem::EngineNotAnswering),
                runs_left: 0,
            }),
            runtime: Mutex::new(ContainerRuntimeState::Available),
        };
        // Docker was not touched yet, and whoever asked may be gone.
        let change = resize.change();
        if let Some(change) = change.filter(|change| change.step == Step::WaitingForRuns) {
            let failure = Some(Failure::ServerRestarted);
            resize.end(&change.id, ChangeState::Cancelled, failure);
        }
        resize
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change(&self) -> Option<Change> {
        self.state().journal.change.clone()
    }

    /// Whether a change is under way. While it is, no container starts.
    pub fn is_working(&self) -> bool {
        self.state().journal.change.is_some()
    }

    /// Whether the engine can be used, without the time in which a change of
    /// ours stops it: that is no fault anybody has to mend. Blocking.
    pub fn runtime_state(&self, containers: &ContainerRuntime) -> ContainerRuntimeState {
        let is_ours = || {
            let change = self.change();
            change.is_some_and(|change| change.step != Step::WaitingForRuns)
        };
        // It may have begun while the engine was asked.
        let answered = (!is_ours())
            .then(|| containers.availability())
            .filter(|_| !is_ours());
        let mut known = self.runtime.lock().unwrap_or_else(PoisonError::into_inner);
        *known = answered.unwrap_or(*known);
        *known
    }

    pub fn range(&self) -> ResizeRange {
        self.state().range
    }

    fn save(&self, journal: &Journal) -> bool {
        serde_json::to_vec(journal).is_ok_and(|bytes| {
            termloop_platform::atomic_replace_private_snapshot(&self.path, &bytes).is_ok()
        })
    }

    /// Writes down what comes next. A failure to do so loses only what a
    /// server that stops right now would need.
    fn go_to(&self, step: Step, failure: Option<Failure>) {
        let mut state = self.state();
        if let Some(change) = &mut state.journal.change {
            change.step = step;
            change.failure = failure;
            self.save(&state.journal);
        }
    }

    fn end(&self, change_id: &str, how: ChangeState, failure: Option<Failure>) {
        self.end_in(&mut self.state(), change_id, how, failure);
    }

    /// Does nothing when another change, or none, is under way by now.
    fn end_in(
        &self,
        state: &mut State,
        change_id: &str,
        how: ChangeState,
        failure: Option<Failure>,
    ) {
        let journal = &mut state.journal;
        let Some(change) = journal.change.take_if(|change| change.id == change_id) else {
            return;
        };
        journal.history.insert(
            0,
            Change {
                state: how,
                failure,
                others: vec![],
                finished_at_epoch_ms: Some(termloop_platform::current_epoch_ms()),
                ..change
            },
        );
        journal.history.truncate(HISTORY_MAX);
        // Unsaved it is ended once more by the next server, which finds
        // nothing left to do.
        self.save(journal);
    }

    /// Finds out whether and how far it can be changed now.
    pub fn look(&self, containers: &ContainerRuntime, machine: Option<EngineMachine>) {
        // Meanwhile Docker is down, which says nothing.
        if self.is_working() {
            return;
        }
        let range = self.range_now(containers, machine);
        self.state().range = range;
    }

    fn range_now(
        &self,
        containers: &ContainerRuntime,
        machine: Option<EngineMachine>,
    ) -> ResizeRange {
        let Some(machine) = machine else {
            return ResizeRange::none(ResizeProblem::EngineNotAnswering);
        };
        if machine.kind != EngineKind::DockerDesktop {
            return ResizeRange::none(ResizeProblem::NotDockerDesktop);
        }
        let Some(file) = &self.settings else {
            return ResizeRange::none(ResizeProblem::SystemUnsupported);
        };
        if !containers.desktop_has_commands() {
            return ResizeRange::none(ResizeProblem::DockerTooOld);
        }
        let computer_mb = self.computer_memory_mb;
        let set_to = settings::read(file)
            .and_then(|settings| settings.memory_mb.or(computer_mb.map(|mb| mb / 2)));
        let Some(current_mb) = set_to else {
            return ResizeRange::none(ResizeProblem::SettingsUnreadable);
        };
        let maximum_mb = computer_mb.map(sizing::most_for_engine);
        let state = self.state();
        let mut over = state.journal.history.iter();
        let previous_mb = over
            .find(|change| change.state == ChangeState::Succeeded)
            .filter(|change| change.to_mb == current_mb && change.from_mb >= CHOICE_MIN_MB)
            .map(|change| change.from_mb);
        let has_choice = previous_mb.is_some() || maximum_mb.is_some_and(|most| most > current_mb);
        ResizeRange {
            problem: (!has_choice).then_some(ResizeProblem::ComputerTooSmall),
            current_mb: Some(current_mb),
            maximum_mb,
            previous_mb,
        }
    }

    /// Accepts a change and names it. The caller then carries it out. `confirmed` are
    /// the containers of others the admin was shown and agreed to stop.
    pub fn request(
        &self,
        containers: &ContainerRuntime,
        memory_mb: u32,
        mut confirmed: Vec<String>,
        actor: PlaybookDecisionActor,
    ) -> Result<String, ResizeRefusal> {
        if self.is_working() {
            return Err(ResizeRefusal::AlreadyWorking);
        }
        let machine = containers.machine();
        self.look(containers, machine);
        let range = self.range();
        let (Some(machine), Some(from_mb), true) = (machine, range.current_mb, range.is_possible())
        else {
            return Err(ResizeRefusal::NotPossible);
        };
        if !range.allows(memory_mb) {
            return Err(ResizeRefusal::OutOfRange);
        }
        let set_before_mb = self
            .settings
            .as_deref()
            .and_then(settings::read)
            .ok_or(ResizeRefusal::NotPossible)?
            .memory_mb;
        let others = containers
            .other_running_containers()
            .ok_or(ResizeRefusal::NotPossible)?;
        confirmed.sort();
        confirmed.dedup();
        if others != confirmed {
            return Err(ResizeRefusal::OtherContainers(others));
        }
        let mut state = self.state();
        // Another one may have been accepted while this one was looked at.
        if state.journal.change.is_some() {
            return Err(ResizeRefusal::AlreadyWorking);
        }
        let id = termloop_platform::generate_opaque_id();
        state.runs_left = 0;
        state.journal.change = Some(Change {
            id: id.clone(),
            state: ChangeState::Working,
            step: Step::WaitingForRuns,
            from_mb,
            to_mb: memory_mb,
            set_before_mb,
            engine_had_mb: machine.memory_mb,
            others,
            failure: None,
            requested_by: actor,
            started_at_epoch_ms: termloop_platform::current_epoch_ms(),
            finished_at_epoch_ms: None,
        });
        if !self.save(&state.journal) {
            state.journal.change = None;
            return Err(ResizeRefusal::NotPossible);
        }
        Ok(id)
    }

    /// Calls it off, which works until Docker is stopped.
    pub fn cancel(&self, change_id: &str) -> Result<(), ResizeRefusal> {
        let mut state = self.state();
        let change = state.journal.change.as_mut();
        let change = change
            .filter(|change| change.id == change_id)
            .ok_or(ResizeRefusal::NotRunning)?;
        if change.step != Step::WaitingForRuns {
            return Err(ResizeRefusal::TooLate);
        }
        self.end_in(&mut state, change_id, ChangeState::Cancelled, None);
        Ok(())
    }

    /// Asked again and again with how many runs are still at work.
    pub fn before_stop(&self, change_id: &str, at_work: usize, now: u64) -> BeforeStop {
        let mut state = self.state();
        let change = state.journal.change.as_ref();
        let Some(change) = change.filter(|change| change.id == change_id) else {
            return BeforeStop::Over;
        };
        if at_work == 0 {
            return BeforeStop::GoOn;
        }
        let is_late = now >= change.waits_until();
        state.runs_left = at_work;
        if is_late {
            let failure = Some(Failure::RunsDidNotEnd);
            self.end_in(&mut state, change_id, ChangeState::Cancelled, failure);
            return BeforeStop::Over;
        }
        BeforeStop::Wait
    }

    /// Does it, once nothing of this server is at work. `told` is called
    /// after every step. Takes minutes.
    pub fn carry_out(&self, change_id: &str, containers: &ContainerRuntime, told: &dyn Fn()) {
        let change = self.change().filter(|change| change.id == change_id);
        let (Some(change), Some(file)) = (change, &self.settings) else {
            return;
        };
        let refusal = match containers.other_running_containers() {
            None => Some(Failure::DockerDidNotStop),
            // Those that ended meanwhile are no reason to ask again.
            Some(others) if others.iter().any(|name| !change.others.contains(name)) => {
                Some(Failure::OtherContainers)
            }
            Some(_) => {
                let is_as_before = settings::read(file)
                    .is_some_and(|settings| settings.memory_mb == change.set_before_mb);
                (!is_as_before).then_some(Failure::SettingsUnreadable)
            }
        };
        if let Some(refusal) = refusal {
            return self.end(change_id, ChangeState::Cancelled, Some(refusal));
        }
        if !self.stop_for(change_id) {
            return;
        }
        told();
        let failure = self.give(containers, &change, file, told);
        match failure {
            None => self.end(change_id, ChangeState::Succeeded, None),
            Some(failure) => self.take_back(containers, &change, file, failure, told),
        }
    }

    /// From here on it cannot be called off. `false` when it was, or when the
    /// step cannot be written down: a server that stops would leave Docker as
    /// it is.
    fn stop_for(&self, change_id: &str) -> bool {
        let mut state = self.state();
        let change = state.journal.change.as_mut();
        let Some(change) = change.filter(|change| change.id == change_id) else {
            return false;
        };
        change.step = Step::Stopping;
        let is_saved = self.save(&state.journal);
        if !is_saved {
            let failure = Some(Failure::SettingsUnreadable);
            self.end_in(&mut state, change_id, ChangeState::Cancelled, failure);
        }
        is_saved
    }

    fn give(
        &self,
        containers: &ContainerRuntime,
        change: &Change,
        file: &Path,
        told: &dyn Fn(),
    ) -> Option<Failure> {
        if !containers.stop_desktop() {
            return Some(Failure::DockerDidNotStop);
        }
        self.go_to(Step::Starting, None);
        told();
        if !settings::write(file, Some(change.to_mb)) {
            return Some(Failure::SettingsUnreadable);
        }
        // What the engine says decides, whatever this command answers.
        containers.start_desktop();
        self.go_to(Step::Checking, None);
        told();
        match self.engine_memory(containers) {
            None => Some(Failure::DockerDidNotStart),
            Some(mb) if change.is_what_was_wanted(mb) => None,
            Some(_) => Some(Failure::WrongMemory),
        }
    }

    fn take_back(
        &self,
        containers: &ContainerRuntime,
        change: &Change,
        file: &Path,
        failure: Failure,
        told: &dyn Fn(),
    ) {
        self.go_to(Step::TakingBack, Some(failure));
        told();
        // It may be down already.
        containers.stop_desktop();
        let is_back = settings::write(file, change.set_before_mb);
        containers.start_desktop();
        let answers = self.engine_memory(containers).is_some();
        let how = if is_back && answers {
            ChangeState::TakenBack
        } else {
            ChangeState::Failed
        };
        self.end(&change.id, how, Some(failure));
    }

    fn engine_memory(&self, containers: &ContainerRuntime) -> Option<u32> {
        let asked_since = Instant::now();
        let memory_mb = loop {
            if let Some(machine) = containers.machine() {
                break Some(machine.memory_mb);
            }
            if asked_since.elapsed() >= self.engine_may_take {
                break None;
            }
            std::thread::sleep(self.engine_asked_every);
        };
        containers.forget_availability();
        memory_mb
    }

    /// Ends what an earlier server was in the middle of. Takes minutes.
    pub fn recover(&self, containers: Option<&ContainerRuntime>, told: &dyn Fn()) {
        let Some(change) = self.change() else {
            return;
        };
        let failure = change.failure.unwrap_or(Failure::ServerRestarted);
        let (Some(containers), Some(file)) = (containers, &self.settings) else {
            return self.end(&change.id, ChangeState::Failed, Some(failure));
        };
        let engine_mb = containers.machine().map(|machine| machine.memory_mb);
        let set_to = settings::read(file).map(|settings| settings.memory_mb);
        if set_to == Some(Some(change.to_mb))
            && change.failure.is_none()
            && engine_mb.is_some_and(|mb| change.is_what_was_wanted(mb))
        {
            return self.end(&change.id, ChangeState::Succeeded, None);
        }
        // Docker runs, and nothing was changed yet or all of it is undone.
        let is_untouched = change.step == Step::Stopping || change.step == Step::TakingBack;
        if is_untouched && engine_mb.is_some() && set_to == Some(change.set_before_mb) {
            return self.end(&change.id, ChangeState::TakenBack, Some(failure));
        }
        self.take_back(containers, &change, file, failure, told);
    }

    /// `containerEngineResizeDto`. Quick.
    pub fn value(&self) -> Value {
        let state = self.state();
        let range = state.range;
        let mut value = json!({
            "possible": range.is_possible(),
            "history": state.journal.history.iter().map(Change::row).collect::<Vec<_>>(),
        });
        let mut set = |name: &str, known: Option<Value>| {
            if let Some(known) = known {
                value[name] = known;
            }
        };
        set("problem", range.problem.map(|problem| json!(problem)));
        set("currentMb", range.current_mb.map(|mb| json!(mb)));
        set("maximumMb", range.maximum_mb.map(|mb| json!(mb)));
        set("previousMb", range.previous_mb.map(|mb| json!(mb)));
        if let Some(change) = &state.journal.change {
            let mut row = change.row();
            if change.step == Step::WaitingForRuns {
                row["runsLeft"] = json!(state.runs_left);
                row["waitsUntilEpochMs"] = json!(change.waits_until());
                row["canCancel"] = json!(true);
            }
            set("change", Some(row));
        }
        value
    }
}

#[cfg(test)]
pub(crate) mod tests;
