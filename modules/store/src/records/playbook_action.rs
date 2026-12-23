use termloop_domain::{
    PLAYBOOK_ACTION_RUNS_PER_PROJECT_MAX, PlaybookActionReason, PlaybookActionRun,
    PlaybookActionState,
};

use super::super::{CoreWriteAuthority, CurrentState, Store, StoreError};

pub(crate) fn runs_are_invalid(state: &CurrentState) -> bool {
    let mut ids = std::collections::HashSet::new();
    let mut counts = std::collections::HashMap::new();
    state.playbook_action_runs.iter().any(|run| {
        let count = counts.entry(&run.project_id).or_insert(0usize);
        *count += 1;
        !run.is_valid()
            || !ids.insert(&run.id)
            || *count > PLAYBOOK_ACTION_RUNS_PER_PROJECT_MAX
            || !state
                .projects
                .iter()
                .any(|project| project.id == run.project_id)
    })
}

/// Adds what an answer asks for, in the same commit as the answer. An action
/// that is recorded already is not asked for again, and one there is no room
/// for is left out: an action never refuses the answer it follows.
pub(crate) fn add_runs(next: &mut CurrentState, runs: Vec<PlaybookActionRun>) {
    for run in runs {
        if !run.is_valid()
            || run.state != PlaybookActionState::Waiting
            || next
                .playbook_action_runs
                .iter()
                .any(|known| known.id == run.id || known.is_same_action(&run))
        {
            continue;
        }
        let of_project = next
            .playbook_action_runs
            .iter()
            .filter(|known| known.project_id == run.project_id)
            .count();
        if of_project >= PLAYBOOK_ACTION_RUNS_PER_PROJECT_MAX {
            // Never one of this Task: they are what keeps an action single.
            let oldest = next
                .playbook_action_runs
                .iter()
                .enumerate()
                .filter(|(_, known)| {
                    known.project_id == run.project_id
                        && known.task_id != run.task_id
                        && known.state.is_over()
                })
                .min_by_key(|(_, known)| known.created_at_epoch_ms)
                .map(|(index, _)| index);
            let Some(oldest) = oldest else { continue };
            next.playbook_action_runs.remove(oldest);
        }
        next.playbook_action_runs.push(run);
    }
}

impl Store {
    pub fn playbook_action_runs(&self) -> &[PlaybookActionRun] {
        &self.state.playbook_action_runs
    }

    /// No agent outlives the daemon that started it. Whether one that acted
    /// got anything done is not known, so its action is not done again.
    pub fn settle_outside_actions_on_restart(
        &mut self,
        _authority: &CoreWriteAuthority,
        now_epoch_ms: u64,
    ) -> Result<(), StoreError> {
        let running = |run: &PlaybookActionRun| run.state == PlaybookActionState::Running;
        if !self.state.playbook_action_runs.iter().any(running) {
            return Ok(());
        }
        let previous = self.state.clone();
        for run in &mut self.state.playbook_action_runs {
            if running(run) {
                run.state = PlaybookActionState::Unclear;
                run.reason = Some(PlaybookActionReason::ServerStopped);
                run.finished_at_epoch_ms = Some(now_epoch_ms);
            }
        }
        self.commit_or_restore(previous).map(|_| ())
    }

    /// Lets an ended agent action wait to be done once more, because a person
    /// asked for it.
    pub fn repeat_playbook_action_run(
        &mut self,
        _authority: &CoreWriteAuthority,
        project_id: &str,
        run_id: &str,
    ) -> Result<(), StoreError> {
        let previous = self.state.clone();
        let current = self
            .state
            .playbook_action_runs
            .iter_mut()
            .find(|run| run.id == run_id && run.project_id == project_id)
            .ok_or(StoreError::NotFound)?;
        *current = current.run_again().ok_or(StoreError::ConstraintViolation)?;
        self.commit_or_restore(previous).map(|_| ())
    }

    /// Records what became of a waiting action, or that a call which could
    /// carry it out is about to be made.
    pub fn update_playbook_action_run(
        &mut self,
        _authority: &CoreWriteAuthority,
        run: PlaybookActionRun,
    ) -> Result<(), StoreError> {
        let previous = self.state.clone();
        let current = self
            .state
            .playbook_action_runs
            .iter_mut()
            .find(|current| current.id == run.id)
            .ok_or(StoreError::NotFound)?;
        if *current == run {
            return Ok(());
        }
        if !run.is_valid() || !current.may_become(&run) {
            return Err(StoreError::ConstraintViolation);
        }
        *current = run;
        self.commit_or_restore(previous).map(|_| ())
    }
}
