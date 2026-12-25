//! Lets a command start only while the engine has memory for it. Agents think
//! most of the time, so a run holds nothing but what its container uses at
//! rest; its commands are what needs memory.
//!
//! It rather starts one too many than lets an agent wait for nothing: a
//! command counts with what it was itself seen to use before, one that nobody
//! knows with little, and one that runs with what it uses now. When that goes
//! wrong the engine kills one, which then runs again with nothing beside it.
//! What does not fit waits in line, and after a while only for memory that is
//! really in use. Nothing here is ever held under the core lock.

use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::Hash;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use termloop_domain::ProjectRunEnvironment;
use termloop_observability::{ContainerCommandRecord, ContainerRunKind, ContainerRunRecord};

use super::images::EngineMachine;
use super::lock;

pub mod light;

/// Kept free for the engine itself.
pub const ENGINE_RESERVE_MB: u32 = 512;
/// How long later commands may pass one that does not fit, and how long that
/// one waits for more than memory in use.
const MAY_BE_PASSED_FOR: Duration = Duration::from_secs(2 * 60);
/// How often one in line looks whether its run is over.
const LOOK_AGAIN: Duration = Duration::from_secs(1);
/// With fewer measured runs a Project's need is not known.
const MEASURED_RUNS_MIN: usize = 3;
const MEASURED_RUNS_RECENT: usize = 10;
const MEASURED_COMMANDS_RECENT: usize = 5;
const KNOWN_COMMANDS_MAX: usize = 2_000;
const EXPECTED_MIN_MB: u32 = 128;
/// What a command nobody measured has to find free. Agents hardly ever send
/// the same one twice, and most stay far below what their Project may need.
const START_MB: u32 = 512;
/// What a command of a Project may need that nobody looked at yet.
const UNKNOWN_MB: u32 = 2_048;
/// One that was over before anybody looked is a light one.
const TOO_SHORT_TO_SEE: Duration = Duration::from_secs(10);

/// The highest memory something was seen to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Peak {
    mb: u32,
    /// It was killed for memory: it wanted more than this, and nobody knows
    /// how much.
    is_lower_bound: bool,
}

type Peaks<K> = HashMap<K, VecDeque<Peak>>;

struct Running {
    expected_mb: u32,
    seen_mb: Option<u32>,
    now_mb: u32,
    /// Nothing may start beside it.
    is_alone: bool,
    /// Something ran beside it at any time.
    had_company: bool,
    is_background: bool,
}

impl Running {
    fn is_light(&self) -> bool {
        !self.is_alone && self.expected_mb.max(self.seen_mb.unwrap_or(0)) <= EXPECTED_MIN_MB
    }
}

struct Waiting {
    ticket: u64,
    container: String,
    needs_mb: u32,
    /// Starts only when nothing runs.
    wants_all: bool,
    is_background: bool,
    since: Instant,
}

#[derive(Default)]
struct State {
    /// As last known. `None` until the engine said it once.
    machine: Option<EngineMachine>,
    /// What each container of the engine used at the last look.
    used: HashMap<String, u32>,
    /// By container: each runs one command at a time.
    running: HashMap<String, Running>,
    /// The first in line first.
    waiting: VecDeque<Waiting>,
    last_ticket: u64,
    /// By Project and command, the newest last.
    commands: Peaks<(String, String)>,
    /// Of whole runs, by Project and image.
    runs: Peaks<(String, String)>,
    /// The first guess of what a run of a Project needs at most.
    guesses: HashMap<String, u32>,
    /// By Project and command: killed for memory, and not run to its end
    /// since. They run alone.
    alone: HashSet<(String, String)>,
}

#[derive(Default)]
pub(super) struct MemoryGate {
    state: Mutex<State>,
    changed: Condvar,
}

/// What wants to run.
#[derive(Clone, Copy)]
pub(super) struct Wanted<'a> {
    pub(super) environment: &'a ProjectRunEnvironment,
    pub(super) container: &'a str,
    /// Bounded as its record is.
    pub(super) command: &'a str,
    /// Nothing may run beside it.
    pub(super) alone: bool,
    /// Of what the server does by itself. It starts only when nothing else
    /// runs or waits, and later commands act as if it were not there: when
    /// memory ends, the engine ends it first.
    pub(super) is_background: bool,
}

/// What was seen of a command that is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Seen {
    pub(super) peak_mb: Option<u32>,
    pub(super) was_alone: bool,
    pub(super) was_kept_alone: bool,
}

impl Wanted<'_> {
    fn key(&self) -> (String, String) {
        let project_id = self.environment.project_id.clone();
        (project_id, self.command.to_owned())
    }
}

/// How long a command waits at most, and what then.
#[derive(Clone, Copy)]
pub(super) struct Patience {
    pub(super) lasts: Duration,
    /// Otherwise it starts all the same.
    pub(super) gives_up: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NoRoom {
    /// Its patience is over.
    Busy,
    /// Its run is.
    Over,
}

fn note<K: Eq + Hash>(peaks: &mut Peaks<K>, key: K, peak: Peak, recent: usize) {
    let peaks = peaks.entry(key).or_default();
    if peaks.len() == recent {
        peaks.pop_front();
    }
    peaks.push_back(peak);
}

/// The most that one which ended by itself used.
fn highest_known(peaks: &VecDeque<Peak>) -> Option<u32> {
    let ended = peaks.iter().filter(|peak| !peak.is_lower_bound);
    ended.map(|peak| peak.mb).max()
}

/// Whether one was killed and none since used more than it had by then, which
/// leaves open how much it takes.
fn is_open(peaks: &VecDeque<Peak>) -> bool {
    let known = highest_known(peaks);
    peaks
        .iter()
        .any(|peak| peak.is_lower_bound && known.is_none_or(|known| known <= peak.mb))
}

/// The highest of the recent ones with a margin, or all of the limit when
/// that is open.
fn with_margin(peaks: &VecDeque<Peak>, limit_mb: u32) -> u32 {
    if is_open(peaks) {
        return limit_mb;
    }
    let highest = highest_known(peaks).unwrap_or_default();
    let expected = (u64::from(highest) * 13).div_ceil(10);
    u32::try_from(expected)
        .unwrap_or(limit_mb)
        .max(EXPECTED_MIN_MB)
        .min(limit_mb)
}

impl State {
    fn runs_of(&self, environment: &ProjectRunEnvironment) -> Option<&VecDeque<Peak>> {
        let key = (environment.project_id.clone(), environment.image.clone());
        self.runs.get(&key)
    }

    /// What a command needs of which nothing was seen: half of the guess for
    /// the heaviest, as most never come near it, and never so much that no
    /// two others fit beside it. The limit says nothing: it is all there is.
    fn unknown(&self, environment: &ProjectRunEnvironment) -> u32 {
        let guess = self.guesses.get(&environment.project_id);
        let machine_mb = self.machine.map_or(u32::MAX, |machine| machine.memory_mb);
        guess
            .map_or(UNKNOWN_MB, |guess| guess / 2)
            .min(machine_mb / 4)
            .max(EXPECTED_MIN_MB)
            .min(environment.memory_mb)
    }

    /// What a heavy command of this Project needs.
    fn expected_of_project(&self, environment: &ProjectRunEnvironment) -> u32 {
        let limit_mb = environment.memory_mb;
        self.runs_of(environment)
            .filter(|peaks| peaks.len() >= MEASURED_RUNS_MIN || is_open(peaks))
            .map_or_else(
                || self.unknown(environment),
                |peaks| with_margin(peaks, limit_mb),
            )
    }

    fn expected(&self, wanted: &Wanted) -> u32 {
        let environment = wanted.environment;
        let limit_mb = environment.memory_mb;
        match self.commands.get(&wanted.key()) {
            Some(peaks) => with_margin(peaks, limit_mb),
            None if light::only_reads(wanted.command) => EXPECTED_MIN_MB.min(limit_mb),
            None => START_MB.min(limit_mb),
        }
    }

    /// Whether what `waiting` needs fits beside the running commands and what
    /// every other container uses at rest. Alone it always does: a small
    /// engine would otherwise never run anything.
    fn fits(&self, waiting: &Waiting) -> bool {
        let Some(machine) = self.machine.filter(|_| self.in_the_way().next().is_some()) else {
            return true;
        };
        let only_in_use = waiting.since.elapsed() >= MAY_BE_PASSED_FOR;
        let needs_mb = if only_in_use {
            EXPECTED_MIN_MB
        } else {
            waiting.needs_mb
        };
        let running = self.in_the_way().map(|running| {
            if only_in_use {
                running.now_mb
            } else {
                running.expected_mb.max(running.now_mb)
            }
        });
        let resting = self
            .used
            .iter()
            .filter(|(name, _)| *name != &waiting.container && !self.running.contains_key(*name))
            .map(|(_, mb)| *mb);
        let taken = running
            .chain(resting)
            .chain([needs_mb, ENGINE_RESERVE_MB])
            .map(u64::from)
            .sum::<u64>();
        taken <= u64::from(machine.memory_mb)
    }

    /// What runs and is not the server's own background work.
    fn in_the_way(&self) -> impl Iterator<Item = &Running> {
        let running = self.running.values();
        running.filter(|running| !running.is_background)
    }

    fn fits_now(&self, waiting: &Waiting) -> bool {
        if waiting.is_background {
            return self.running.is_empty() && self.waiting.iter().all(|one| one.is_background);
        }
        if waiting.wants_all {
            return self.in_the_way().all(Running::is_light);
        }
        let is_shared = self.in_the_way().all(|running| !running.is_alone);
        (is_shared || waiting.needs_mb <= EXPECTED_MIN_MB) && self.fits(waiting)
    }

    fn may_start(&self, ticket: u64) -> bool {
        // What takes next to nothing keeps nobody waiting by going first.
        let is_light = self.waiting.iter().any(|waiting| {
            waiting.ticket == ticket && !waiting.wants_all && waiting.needs_mb <= EXPECTED_MIN_MB
        });
        for waiting in &self.waiting {
            if waiting.ticket == ticket {
                return self.fits_now(waiting);
            }
            if is_light || waiting.is_background {
                continue;
            }
            // With nothing running the first in line starts right now.
            if self.in_the_way().next().is_none() || waiting.since.elapsed() >= MAY_BE_PASSED_FOR {
                return false;
            }
        }
        false
    }

    fn learn_command(&mut self, project_id: &str, command: &str, peak: Peak) {
        if self.commands.len() >= KNOWN_COMMANDS_MAX {
            self.commands.clear();
        }
        let key = (project_id.to_owned(), command.to_owned());
        note(&mut self.commands, key, peak, MEASURED_COMMANDS_RECENT);
    }
}

impl MemoryGate {
    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// Waits until the command may start. `waits` is told once when it has
    /// to, and `is_over` is asked again and again while it does.
    pub(super) fn enter<'a>(
        &'a self,
        wanted: Wanted<'a>,
        patience: Patience,
        is_over: &dyn Fn() -> bool,
        waits: &dyn Fn(),
    ) -> Result<Pass<'a>, NoRoom> {
        let since = Instant::now();
        let mut state = self.state();
        state.last_ticket += 1;
        let ticket = state.last_ticket;
        let expected_mb = state.expected(&wanted);
        let is_alone =
            !wanted.is_background && (wanted.alone || state.alone.contains(&wanted.key()));
        state.waiting.push_back(Waiting {
            ticket,
            container: wanted.container.to_owned(),
            needs_mb: expected_mb,
            wants_all: is_alone,
            is_background: wanted.is_background,
            since,
        });
        let mut has_told = false;
        let refusal = loop {
            if is_over() {
                break Some(NoRoom::Over);
            }
            if state.may_start(ticket) {
                break None;
            }
            if since.elapsed() >= patience.lasts {
                break patience.gives_up.then_some(NoRoom::Busy);
            }
            if !std::mem::replace(&mut has_told, true) {
                waits();
            }
            state = self
                .changed
                .wait_timeout(state, LOOK_AGAIN)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        };
        state.waiting.retain(|waiting| waiting.ticket != ticket);
        if refusal.is_none() {
            let running = Running {
                expected_mb,
                seen_mb: None,
                now_mb: state.used.get(wanted.container).copied().unwrap_or(0),
                is_alone,
                had_company: !state.running.values().all(Running::is_light),
                is_background: wanted.is_background,
            };
            if !running.is_light() {
                for others in state.running.values_mut() {
                    others.had_company = true;
                }
            }
            state.running.insert(wanted.container.to_owned(), running);
        }
        drop(state);
        // It may have stood in the way of the next one.
        self.changed.notify_all();
        match refusal {
            Some(refusal) => Err(refusal),
            None => Ok(Pass {
                gate: self,
                wanted,
                expected_mb,
                began: Instant::now(),
            }),
        }
    }

    /// Takes what every container uses now.
    pub(super) fn note_use(&self, used: HashMap<String, u32>) {
        let mut state = self.state();
        for (container, running) in &mut state.running {
            if let Some(now) = used.get(container) {
                running.now_mb = *now;
                running.seen_mb = Some(running.seen_mb.unwrap_or(0).max(*now));
            }
        }
        state.used = used;
        drop(state);
        self.changed.notify_all();
    }

    /// Takes what the engine says it has. Without an answer the last one
    /// counts.
    pub(super) fn note_machine(&self, machine: Option<EngineMachine>) {
        let mut state = self.state();
        state.machine = machine.or(state.machine);
        drop(state);
        self.changed.notify_all();
    }

    /// What containers that are none of these used at the last look.
    pub(super) fn used_by_others(&self, jobs: &[&str]) -> u64 {
        let state = self.state();
        let others = state
            .used
            .iter()
            .filter(|(name, _)| !jobs.contains(&name.as_str()));
        others.map(|(_, mb)| u64::from(*mb)).sum()
    }

    /// How much of what is free it should get beside others: most for what
    /// must have the memory to itself, little while its agent thinks.
    pub(super) fn weight_of(&self, container: &str) -> u32 {
        match self.state().running.get(container) {
            Some(running) if running.is_alone => 64,
            Some(_) => 4,
            None => 1,
        }
    }

    pub(super) fn machine(&self) -> Option<EngineMachine> {
        self.state().machine
    }

    /// Takes the first guess of what a run of the Project needs at most.
    pub(super) fn note_guess(&self, project_id: &str, mb: Option<u32>) {
        let guesses = &mut self.state().guesses;
        match mb {
            Some(mb) => guesses.insert(project_id.to_owned(), mb),
            None => guesses.remove(project_id),
        };
    }

    /// Takes what an earlier server kept of commands, the oldest first.
    pub(super) fn learn_commands(&self, commands: &[ContainerCommandRecord]) {
        let mut state = self.state();
        for command in commands.iter().filter(|command| !command.withheld) {
            if let Some(mb) = command.memory_peak_mb {
                let peak = Peak {
                    mb,
                    is_lower_bound: command.killed_for_memory,
                };
                state.learn_command(&command.project_id, &command.command, peak);
            }
        }
    }

    pub(super) fn learn_run(&self, run: &ContainerRunRecord) {
        // One that ran nothing says nothing about those that do, and a setup
        // or warm-up does something else.
        let Some(mb) = run.memory_peak_mb.filter(|_| run.command_count > 0) else {
            return;
        };
        if run.kind != ContainerRunKind::Run {
            return;
        }
        let key = (run.project_id.clone(), run.image.clone());
        let peak = Peak {
            mb,
            is_lower_bound: run.killed_for_memory == Some(true),
        };
        note(&mut self.state().runs, key, peak, MEASURED_RUNS_RECENT);
    }

    pub(super) fn expected_of_project(&self, environment: &ProjectRunEnvironment) -> u32 {
        self.state().expected_of_project(environment)
    }

    /// The highest recent peak of the Project's runs and how many were
    /// measured, once there are enough of them to go by.
    pub(super) fn measured(&self, environment: &ProjectRunEnvironment) -> Option<(u32, usize)> {
        let state = self.state();
        let peaks = state.runs_of(environment)?;
        let is_known = peaks.len() >= MEASURED_RUNS_MIN && !is_open(peaks);
        is_known.then_some((highest_known(peaks)?, peaks.len()))
    }
}

/// The right to run one command. What it holds is free when it is dropped.
pub(super) struct Pass<'a> {
    gate: &'a MemoryGate,
    wanted: Wanted<'a>,
    pub(super) expected_mb: u32,
    began: Instant,
}

impl Pass<'_> {
    pub(super) fn is_light(&self) -> bool {
        let state = self.gate.state();
        let running = state.running.get(self.wanted.container);
        running.is_some_and(Running::is_light)
    }

    /// The command is over: learns from it, and says what was seen of it.
    pub(super) fn end(self, was_killed: bool) -> Seen {
        let mut state = self.gate.state();
        let running = state.running.get(self.wanted.container);
        let seen = Seen {
            peak_mb: running.and_then(|running| running.seen_mb),
            was_alone: running.is_some_and(|running| !running.had_company),
            was_kept_alone: running.is_some_and(|running| running.is_alone),
        };
        // Killed to make room for a run, it says nothing about runs.
        if was_killed && self.wanted.is_background {
            return seen;
        }
        let key = self.wanted.key();
        if !was_killed {
            state.alone.remove(&key);
        } else {
            if state.alone.len() >= KNOWN_COMMANDS_MAX {
                state.alone.clear();
            }
            state.alone.insert(key);
        }
        let was_short = !was_killed && self.began.elapsed() < TOO_SHORT_TO_SEE;
        // One that was killed unseen wanted more than was expected of it.
        let known = seen.peak_mb.or(if was_killed {
            Some(self.expected_mb)
        } else {
            was_short.then_some(0)
        });
        if let Some(mb) = known {
            let peak = Peak {
                mb,
                is_lower_bound: was_killed,
            };
            let project_id = &self.wanted.environment.project_id;
            state.learn_command(project_id, self.wanted.command, peak);
        }
        seen
    }
}

impl Drop for Pass<'_> {
    fn drop(&mut self) {
        self.gate.state().running.remove(self.wanted.container);
        self.gate.changed.notify_all();
    }
}

#[cfg(test)]
mod tests;
