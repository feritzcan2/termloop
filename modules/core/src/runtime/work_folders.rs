//! What the work folders of each Project are used for at one moment, and how
//! many runs wait for one. A copy, so nothing is looked at under the core
//! lock.

use std::collections::HashMap;

use termloop_domain::AgentRunKind;

use super::playbook_evaluation::workspace::{EvaluationWorkspacePool, NO_FREE_WORKSPACE};
use super::server_activity::{RunLabel, title};
use crate::CoreRuntime;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectWorkFolders {
    pub project_id: String,
    pub busy: Vec<BusyWorkFolder>,
    /// Runs that would start now if a place were free.
    pub waiting: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BusyWorkFolder {
    pub since_epoch_ms: u64,
    /// Names its run only once that is in the list of runs.
    pub run: RunLabel,
    /// The title of the step. Untrusted.
    pub step: Option<String>,
    /// It fills the Project's dependency cache instead of a run.
    pub warm_up: bool,
}

impl CoreRuntime {
    /// Every Project, whether or not it ever used one. Quick: it reads memory
    /// only.
    pub fn work_folders(&self) -> Vec<ProjectWorkFolders> {
        let mut busy = HashMap::<&str, Vec<_>>::new();
        for (project_id, slot, used_for) in self.workspaces_in_use() {
            busy.entry(project_id).or_default().push((slot, used_for));
        }
        let mut waiting = HashMap::<&str, usize>::new();
        let work = self
            .agent_work
            .waiting_for_a_workspace()
            .filter_map(|id| self.store.agent_work().iter().find(|work| work.id == id))
            .map(|work| work.project_id.as_str());
        for project_id in self
            .evaluations_waiting_for(NO_FREE_WORKSPACE)
            .chain(self.fixers_waiting_for(NO_FREE_WORKSPACE))
            .chain(work)
        {
            *waiting.entry(project_id).or_default() += 1;
        }
        self.store
            .projects()
            .iter()
            .map(|project| {
                let mut used = busy.remove(project.id.as_str()).unwrap_or_default();
                // It takes no place of theirs.
                used.retain(|(slot, _)| !EvaluationWorkspacePool::is_background_slot(*slot));
                used.sort_unstable_by_key(|(slot, _)| *slot);
                ProjectWorkFolders {
                    project_id: project.id.clone(),
                    busy: used
                        .into_iter()
                        .map(|(_, used_for)| BusyWorkFolder {
                            since_epoch_ms: used_for.since_epoch_ms,
                            run: self.listed_run(used_for.run.clone()),
                            step: used_for.step.as_deref().map(title),
                            warm_up: used_for.warm_up,
                        })
                        .collect(),
                    waiting: waiting.get(project.id.as_str()).copied().unwrap_or(0),
                }
            })
            .collect()
    }

    /// A check or a fix is recorded when its agent starts, which is after its
    /// workspace was prepared.
    fn listed_run(&self, mut run: RunLabel) -> RunLabel {
        let id = run.id.as_deref().unwrap_or_default();
        let listed = match run.kind {
            Some(AgentRunKind::Check) => {
                let mut checks = self.store.playbook_evaluations().iter();
                checks.any(|check| check.id == id)
            }
            Some(AgentRunKind::Fix) => {
                let mut fixes = self.store.playbook_fixer_runs().iter();
                fixes.any(|fix| fix.id == id)
            }
            _ => true,
        };
        if !listed {
            run.id = None;
        }
        run
    }
}

#[cfg(test)]
mod tests;
