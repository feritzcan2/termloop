//! What this server made for a run and that is still there although the run is
//! over: processes, checkouts, containers and their networks.
//!
//! Nothing here removes anything. A thing is only claimed once it was over at
//! every look for [`LEFT_BEHIND_AFTER_MS`], so what is just being cleared up
//! is not, and neither is anything this server cannot tell for sure:
//!
//! - A process counts when it was seen below an agent this server started, or
//!   was started with that agent's Session in its environment. Both hold once
//!   it left the agent's process tree. One that did so between two looks and
//!   whose environment the system keeps to itself is not found.
//! - A pooled checkout waits for its next run and is not left behind. One is
//!   when its Project is gone or the pool no longer has that place.
//! - A clone counts when no Project is in it, and a folder of one commit when
//!   it is older than every run that may still make one.
//! - Containers and networks are the ones with this server's own label.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use termloop_platform::RunningProcess;

use crate::EVALUATION_WORKSPACES_PER_PROJECT;
use crate::project::MANAGED_REPOSITORIES_DIRECTORY;
use crate::runtime::playbook_evaluation::run_container::remaining::RunPart;
use crate::runtime::playbook_evaluation::workspace_worktree::{
    EVALUATION_WORKTREES_DIRECTORY, slot_name,
};
use crate::runtime::playbook_fixer::submission::CHECKOUTS_FOLDER;
use crate::runtime::server_activity::{RunLabel, ServerActivity};

pub(super) const LEFT_BEHIND_AFTER_MS: u64 = 10 * 60 * 1_000;
/// How long what is known of an ended run is kept for things found later.
const RUNS_KEPT_MS: u64 = 24 * 60 * 60 * 1_000;
/// Far more than a server has. What is beyond is not followed.
const FOLLOWED_MAX: usize = 5_000;
const NAMES_MAX: usize = 3;
/// How long an agent that ended is known, for processes found only then.
const AGENTS_KEPT_MS: u64 = 60 * 60 * 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum LeftBehindKind {
    Processes,
    Checkout,
    Container,
    Network,
}

/// What is known across restarts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct Remembered {
    boot: String,
    processes: Vec<FollowedProcess>,
    agents: BTreeMap<String, FollowedAgent>,
    /// By kind and name.
    things: BTreeMap<String, Thing>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FollowedProcess {
    id: u32,
    started: u64,
    agent: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FollowedAgent {
    label: RunLabel,
    over_since: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Thing {
    kind: LeftBehindKind,
    name: String,
    label: RunLabel,
    over_since: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LeftBehindItem {
    pub(super) kind: LeftBehindKind,
    /// The program, the folder below the state directory, or what the engine
    /// calls it.
    pub(super) name: String,
    /// Processes only.
    pub(super) count: Option<usize>,
    pub(super) bytes: Option<u64>,
    pub(super) since_epoch_ms: u64,
    pub(super) label: RunLabel,
}

/// The processes of one agent, as they were last measured.
#[derive(Default)]
struct Measured {
    count: usize,
    bytes: u64,
    names: Vec<String>,
}

#[derive(Default)]
pub(super) struct LeftBehind {
    remembered: Remembered,
    /// Processes that belong to no agent, by id with their start, so each is
    /// asked for its Session once.
    strangers: HashMap<u32, u64>,
    /// Runs seen at work, with when they last were.
    runs: HashMap<String, (RunLabel, u64)>,
    measured: HashMap<String, Measured>,
    /// The size of a checkout, once measured.
    sizes: HashMap<String, Option<u64>>,
}

/// Something found whose run is over as far as one look can tell.
pub(super) struct Found {
    pub(super) kind: LeftBehindKind,
    pub(super) name: String,
    pub(super) run_id: Option<String>,
    pub(super) project_id: Option<String>,
}

impl LeftBehind {
    /// Goes on with what an earlier server knew. Its agents are all gone, and
    /// after a restart of the machine so are its processes.
    pub(super) fn new(mut remembered: Remembered, boot: &str) -> Self {
        if remembered.boot != boot {
            remembered.processes.clear();
            remembered.agents.clear();
        }
        remembered.boot = boot.to_owned();
        Self {
            remembered,
            ..Self::default()
        }
    }

    pub(super) fn remembered(&self) -> &Remembered {
        &self.remembered
    }

    /// Follows every process below the agents at work, and below those
    /// followed already. `session_of` says for which Session a process was
    /// started.
    pub(super) fn look_at_processes(
        &mut self,
        activity: &ServerActivity,
        running: &[RunningProcess],
        session_of: impl Fn(u32) -> Option<String>,
        now: u64,
    ) {
        for (run_id, label) in &activity.runs {
            self.runs.insert(run_id.clone(), (label.clone(), now));
        }
        self.runs
            .retain(|_, (_, last)| now.saturating_sub(*last) < RUNS_KEPT_MS);

        let by_id = running
            .iter()
            .map(|process| (process.process_id, process))
            .collect::<HashMap<_, _>>();
        let mut children = HashMap::<u32, Vec<u32>>::new();
        for process in running {
            children
                .entry(process.parent_id)
                .or_default()
                .push(process.process_id);
        }
        let known = &mut self.remembered;
        known.processes.retain(|process| {
            by_id
                .get(&process.id)
                .is_some_and(|running| running.started == process.started)
        });
        let mut followed = known
            .processes
            .iter()
            .map(|process| process.id)
            .collect::<HashSet<_>>();
        // Those of an agent come first: what is below it is its own.
        let mut waiting = known
            .processes
            .iter()
            .map(|process| (process.id, process.agent.clone()))
            .collect::<Vec<_>>();
        for agent in &activity.agents {
            let Some(root) = agent.root_process.and_then(|id| by_id.get(&id)) else {
                continue;
            };
            if followed.insert(root.process_id) {
                known.processes.push(FollowedProcess {
                    id: root.process_id,
                    started: root.started,
                    agent: agent.key.clone(),
                });
                waiting.push((root.process_id, agent.key.clone()));
            }
        }
        self.strangers.retain(|id, started| {
            by_id
                .get(id)
                .is_some_and(|running| running.started == *started)
        });
        let agents = known
            .agents
            .keys()
            .chain(activity.agents.iter().map(|agent| &agent.key));
        // The newest start of a Session, should it have more than one.
        let agents = agents
            .filter_map(|key| Some((key.split_once(':')?.0, key)))
            .collect::<HashMap<_, _>>();
        // What is directly below a followed one is found without asking.
        for process in running {
            if followed.contains(&process.process_id)
                || followed.contains(&process.parent_id)
                || self.strangers.contains_key(&process.process_id)
            {
                continue;
            }
            let agent = session_of(process.process_id)
                .and_then(|session| agents.get(session.as_str()).copied());
            let Some(agent) = agent.filter(|_| known.processes.len() < FOLLOWED_MAX) else {
                self.strangers.insert(process.process_id, process.started);
                continue;
            };
            followed.insert(process.process_id);
            known.processes.push(FollowedProcess {
                id: process.process_id,
                started: process.started,
                agent: agent.clone(),
            });
            waiting.push((process.process_id, agent.clone()));
        }
        while let Some((parent, agent)) = waiting.pop() {
            for child in children.get(&parent).into_iter().flatten() {
                if known.processes.len() >= FOLLOWED_MAX || !followed.insert(*child) {
                    continue;
                }
                known.processes.push(FollowedProcess {
                    id: *child,
                    started: by_id[child].started,
                    agent: agent.clone(),
                });
                waiting.push((*child, agent.clone()));
            }
        }

        for agent in &activity.agents {
            let entry = known
                .agents
                .entry(agent.key.clone())
                .or_insert_with(|| FollowedAgent {
                    label: agent.label.clone(),
                    over_since: None,
                });
            if agent.at_work {
                entry.label = agent.label.clone();
                entry.over_since = None;
            } else {
                entry.over_since.get_or_insert(now);
            }
        }
        let listed = activity
            .agents
            .iter()
            .map(|agent| agent.key.as_str())
            .collect::<HashSet<_>>();
        let with_processes = known
            .processes
            .iter()
            .map(|process| process.agent.as_str())
            .collect::<HashSet<_>>();
        known.agents.retain(|key, agent| {
            if listed.contains(key.as_str()) {
                return true;
            }
            let since = *agent.over_since.get_or_insert(now);
            with_processes.contains(key.as_str()) || now.saturating_sub(since) < AGENTS_KEPT_MS
        });
    }

    /// The memory and number of all followed processes, which is every agent's
    /// and what they left. `memory_of` is asked once for each.
    pub(super) fn measure(
        &mut self,
        running: &[RunningProcess],
        memory_of: impl Fn(u32) -> Option<u64>,
    ) -> (u64, u64) {
        let names = running
            .iter()
            .map(|process| (process.process_id, process.name.as_str()))
            .collect::<HashMap<_, _>>();
        let mut found = HashMap::<&str, Vec<(u64, &str)>>::new();
        for process in &self.remembered.processes {
            // One that just ended uses nothing.
            if let Some(bytes) = memory_of(process.id) {
                let name = names.get(&process.id).copied().unwrap_or_default();
                found.entry(&process.agent).or_default().push((bytes, name));
            }
        }
        let mut measured = HashMap::new();
        for (agent, mut processes) in found {
            processes.sort_unstable_by(|one, other| other.cmp(one));
            let mut names = Vec::<String>::new();
            for (_, name) in &processes {
                if names.len() < NAMES_MAX && !names.iter().any(|known| known == name) {
                    names.push((*name).to_owned());
                }
            }
            measured.insert(
                agent.to_owned(),
                Measured {
                    count: processes.len(),
                    bytes: processes.iter().map(|(bytes, _)| bytes).sum(),
                    names,
                },
            );
        }
        self.measured = measured;
        let all = self.measured.values();
        (
            all.clone().map(|agent| agent.bytes).sum(),
            all.map(|agent| agent.count as u64).sum(),
        )
    }

    /// Takes one look at things of `kinds`: `found` is everything of them that
    /// is over. What was over before and is not among it is forgotten.
    pub(super) fn look_at_things(&mut self, kinds: &[LeftBehindKind], found: Vec<Found>, now: u64) {
        let mut before = std::mem::take(&mut self.remembered.things);
        let mut things = BTreeMap::new();
        for found in found {
            let key = format!("{:?}:{}", found.kind, found.name);
            let run = found.run_id.as_ref().and_then(|id| self.runs.get(id));
            let thing = before.remove(&key).unwrap_or_else(|| Thing {
                kind: found.kind,
                name: found.name,
                label: run.map_or_else(
                    || RunLabel {
                        project_id: found.project_id,
                        ..RunLabel::default()
                    },
                    |(label, _)| label.clone(),
                ),
                over_since: run.map_or(now, |(_, last)| *last),
            });
            things.insert(key, thing);
        }
        before.retain(|_, thing| !kinds.contains(&thing.kind));
        things.append(&mut before);
        self.sizes.retain(|name, _| {
            things.contains_key(&format!("{:?}:{name}", LeftBehindKind::Checkout))
        });
        self.remembered.things = things;
    }

    /// The claimed checkouts that were not measured yet.
    pub(super) fn unmeasured_checkouts(&self, now: u64) -> Vec<String> {
        self.remembered
            .things
            .values()
            .filter(|thing| {
                thing.kind == LeftBehindKind::Checkout
                    && is_claimed(thing.over_since, now)
                    && !self.sizes.contains_key(&thing.name)
            })
            .map(|thing| thing.name.clone())
            .collect()
    }

    pub(super) fn checkout_measured(&mut self, name: String, bytes: Option<u64>) {
        self.sizes.insert(name, bytes);
    }

    /// What is claimed now, the oldest first.
    pub(super) fn items(&self, now: u64) -> Vec<LeftBehindItem> {
        let processes = self.remembered.agents.iter().filter_map(|(key, agent)| {
            let since = agent.over_since.filter(|since| is_claimed(*since, now))?;
            let measured = self.measured.get(key)?;
            Some(LeftBehindItem {
                kind: LeftBehindKind::Processes,
                name: measured.names.join(", "),
                count: Some(measured.count),
                bytes: Some(measured.bytes),
                since_epoch_ms: since,
                label: agent.label.clone(),
            })
        });
        let things = self
            .remembered
            .things
            .values()
            .filter(|thing| is_claimed(thing.over_since, now))
            .map(|thing| LeftBehindItem {
                kind: thing.kind,
                name: thing.name.clone(),
                count: None,
                bytes: self.sizes.get(&thing.name).copied().flatten(),
                since_epoch_ms: thing.over_since,
                label: thing.label.clone(),
            });
        let mut items = processes.chain(things).collect::<Vec<_>>();
        items.sort_by(|one, other| {
            (one.since_epoch_ms, &one.name).cmp(&(other.since_epoch_ms, &other.name))
        });
        items
    }
}

fn is_claimed(over_since: u64, now: u64) -> bool {
    now.saturating_sub(over_since) >= LEFT_BEHIND_AFTER_MS
}

/// The containers and networks whose run is over.
pub(super) fn ended_run_parts(activity: &ServerActivity, parts: Vec<RunPart>) -> Vec<Found> {
    parts
        .into_iter()
        .filter(|part| match &part.run_id {
            Some(run_id) => !activity.runs.contains_key(run_id),
            // Any run at work could be the one it is of.
            None => activity.runs.is_empty(),
        })
        .map(|part| Found {
            kind: if part.is_network {
                LeftBehindKind::Network
            } else {
                LeftBehindKind::Container
            },
            name: part.name,
            run_id: part.run_id,
            project_id: None,
        })
        .collect()
}

/// The checkouts below the state directory that nothing needs. Blocking.
pub(super) fn unneeded_checkouts(state_directory: &Path, activity: &ServerActivity) -> Vec<Found> {
    // Without any Project the state itself may be what is missing.
    if activity.projects.is_empty() {
        return vec![];
    }
    let mut found = Vec::new();
    let mut add = |name: String, project_id: Option<String>| {
        found.push(Found {
            kind: LeftBehindKind::Checkout,
            name,
            run_id: None,
            project_id,
        });
    };
    let in_use = |project_id: &str| {
        activity
            .runs
            .values()
            .any(|run| run.project_id.as_deref() == Some(project_id))
    };
    for project_id in folders_in(&state_directory.join(EVALUATION_WORKTREES_DIRECTORY)) {
        let pool = format!("{EVALUATION_WORKTREES_DIRECTORY}/{project_id}");
        if in_use(&project_id) {
            continue;
        }
        if !activity.projects.iter().any(|(id, _)| *id == project_id) {
            add(pool, None);
            continue;
        }
        let pooled = (0..EVALUATION_WORKSPACES_PER_PROJECT)
            .map(slot_name)
            .collect::<Vec<_>>();
        for checkout in folders_in(&state_directory.join(&pool)) {
            if !pooled.contains(&checkout) {
                add(format!("{pool}/{checkout}"), Some(project_id.clone()));
            }
        }
    }

    let clones = state_directory.join(MANAGED_REPOSITORIES_DIRECTORY);
    for owner in folders_in(&clones) {
        for name in folders_in(&clones.join(&owner)) {
            let clone = clones.join(&owner).join(&name);
            // The Project has the folder as the system spells it.
            let Ok(spelled) = termloop_platform::canonical_existing_directory_path(&clone) else {
                continue;
            };
            if !activity
                .projects
                .iter()
                .any(|(_, folder)| folder.starts_with(&spelled) || folder.starts_with(&clone))
            {
                add(
                    format!("{MANAGED_REPOSITORIES_DIRECTORY}/{owner}/{name}"),
                    None,
                );
            }
        }
    }

    let commits = state_directory.join(CHECKOUTS_FOLDER);
    for folder in folders_in(&commits) {
        let changed = commits
            .join(&folder)
            .metadata()
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|changed| changed.duration_since(std::time::UNIX_EPOCH).ok())
            .and_then(|changed| u64::try_from(changed.as_millis()).ok());
        let older = match (changed, activity.oldest_change_run_at) {
            (Some(changed), Some(oldest)) => changed < oldest,
            (Some(_), None) => true,
            (None, _) => false,
        };
        if older {
            add(format!("{CHECKOUTS_FOLDER}/{folder}"), None);
        }
    }
    found
}

/// Real folders only, and none that is hidden: those are work in progress.
fn folders_in(directory: &Path) -> Vec<String> {
    let mut folders = std::fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !name.starts_with('.'))
        .collect::<Vec<_>>();
    folders.sort_unstable();
    folders
}

#[cfg(test)]
mod tests;
