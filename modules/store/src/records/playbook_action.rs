use termloop_domain::{
    AgentWorkRecord, PLAYBOOK_ACTION_RUNS_PER_PROJECT_MAX, PastAgentRun, PlaybookActionPullRequest,
    PlaybookActionPullRequestState, PlaybookActionReason, PlaybookActionRun, PlaybookActionState,
    PlaybookAgentPullRequest, PlaybookStepActionKind,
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
                        && !awaits_its_pull_request(known)
                })
                .min_by_key(|(_, known)| known.created_at_epoch_ms)
                .map(|(index, _)| index);
            let Some(oldest) = oldest else { continue };
            let past = next.playbook_action_runs.remove(oldest);
            next.pending_runs.past_run(PastAgentRun::Action(past));
        }
        next.playbook_action_runs.push(run);
    }
}

/// Changes may wait for that pull request, so its run is still needed.
fn awaits_its_pull_request(run: &PlaybookActionRun) -> bool {
    run.pull_request
        .as_ref()
        .is_some_and(|opened| opened.state == PlaybookActionPullRequestState::Open)
}

impl Store {
    /// Adds the trial of an action a person started, which follows no answer.
    pub fn add_playbook_action_trial(
        &mut self,
        _authority: &CoreWriteAuthority,
        run: PlaybookActionRun,
    ) -> Result<(), StoreError> {
        if !run.trial || !run.is_valid() || run.state != PlaybookActionState::Waiting {
            return Err(StoreError::ConstraintViolation);
        }
        let previous = self.state.clone();
        let id = run.id.clone();
        add_runs(&mut self.state, vec![run]);
        if !self
            .state
            .playbook_action_runs
            .iter()
            .any(|run| run.id == id)
        {
            self.state = previous;
            return Err(StoreError::ConstraintViolation);
        }
        self.commit_or_restore(previous).map(|_| ())
    }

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
        // Work that opens a pull request has a record of its own, which says
        // how far it got.
        let running = |run: &PlaybookActionRun| {
            run.state == PlaybookActionState::Running && run.kind == PlaybookStepActionKind::Agent
        };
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
    /// asked for it. `asked_at` says when, for one that counts as a new one.
    pub fn repeat_playbook_action_run(
        &mut self,
        _authority: &CoreWriteAuthority,
        project_id: &str,
        run_id: &str,
        asked_at: Option<u64>,
    ) -> Result<(), StoreError> {
        let previous = self.state.clone();
        let current = self
            .state
            .playbook_action_runs
            .iter_mut()
            .find(|run| run.id == run_id && run.project_id == project_id)
            .ok_or(StoreError::NotFound)?;
        let again = current.run_again().ok_or(StoreError::ConstraintViolation)?;
        *current = PlaybookActionRun {
            created_at_epoch_ms: asked_at.unwrap_or(again.created_at_epoch_ms),
            ..again
        };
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

    /// Records a pull request the agent of a run opened, whatever became of
    /// the run meanwhile: it is there, and has to be recognised later.
    pub fn note_agent_pull_request(
        &mut self,
        _authority: &CoreWriteAuthority,
        run_id: &str,
        opened: PlaybookAgentPullRequest,
    ) -> Result<(), StoreError> {
        let previous = self.state.clone();
        let run = self
            .state
            .playbook_action_runs
            .iter_mut()
            .find(|run| run.id == run_id)
            .ok_or(StoreError::NotFound)?;
        if run
            .opened
            .iter()
            .any(|known| known.is(&opened.repository, opened.number))
        {
            return Ok(());
        }
        run.opened.push(opened);
        if !run.is_valid() {
            self.state = previous;
            return Err(StoreError::ConstraintViolation);
        }
        self.commit_or_restore(previous).map(|_| ())
    }

    /// Records that `run` starts together with the work it asks for. Both are
    /// one commit, so a daemon that stops here never starts it twice.
    pub fn start_playbook_pull_request(
        &mut self,
        _authority: &CoreWriteAuthority,
        run: PlaybookActionRun,
        work: AgentWorkRecord,
    ) -> Result<(), StoreError> {
        let current = self
            .state
            .playbook_action_runs
            .iter()
            .position(|current| current.id == run.id)
            .ok_or(StoreError::NotFound)?;
        let known = &self.state.playbook_action_runs[current];
        if !run.is_valid()
            || known.state != PlaybookActionState::Waiting
            || run.state != PlaybookActionState::Running
            || !known.may_become(&run)
            || run.work.as_ref().is_none_or(|asked| asked.id != work.id)
            || work.project_id != run.project_id
            || work
                .origin
                .as_ref()
                .is_none_or(|origin| origin.action_run_id != run.id)
        {
            return Err(StoreError::ConstraintViolation);
        }
        let previous = self.state.clone();
        if !super::agent_work::push_queued(&mut self.state, work) {
            return Err(StoreError::ConstraintViolation);
        }
        self.state.playbook_action_runs[current] = run;
        self.commit_or_restore(previous).map(|_| ())
    }

    /// Records where a pull request opened for a workflow stands now, on
    /// every run that names it. Whether that changed anything.
    pub fn follow_playbook_pull_request(
        &mut self,
        _authority: &CoreWriteAuthority,
        now: PlaybookActionPullRequest,
    ) -> Result<bool, StoreError> {
        let previous = self.state.clone();
        let mut changed = false;
        for run in &mut self.state.playbook_action_runs {
            if let Some(next) = run.with_pull_request(now.clone()) {
                if !next.is_valid() {
                    self.state = previous;
                    return Err(StoreError::ConstraintViolation);
                }
                *run = next;
                changed = true;
            }
        }
        if changed {
            self.commit_or_restore(previous)?;
        }
        Ok(changed)
    }
}
