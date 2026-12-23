use termloop_domain::{
    PLAYBOOK_FIXER_RUNS_PER_PROJECT_MAX, PastAgentRun, PlaybookFixerOutcome, PlaybookFixerRunRecord,
};

use super::super::{CoreWriteAuthority, CurrentState, Store, StoreError};

pub(crate) fn runs_are_invalid(state: &CurrentState) -> bool {
    let mut ids = std::collections::HashSet::new();
    let mut counts = std::collections::HashMap::new();
    state.playbook_fixer_runs.iter().any(|run| {
        let count = counts.entry(&run.project_id).or_insert(0usize);
        *count += 1;
        !run.is_valid()
            || !ids.insert(&run.id)
            || *count > PLAYBOOK_FIXER_RUNS_PER_PROJECT_MAX
            || !state
                .projects
                .iter()
                .any(|project| project.id == run.project_id)
    })
}

impl Store {
    pub fn playbook_fixer_runs(&self) -> &[PlaybookFixerRunRecord] {
        &self.state.playbook_fixer_runs
    }

    /// Records that a run starts, which is when its attempt is spent. One
    /// step gets at most one run per commit and at most `attempts_max` per
    /// Task; both are decided here, where no caller can miss them.
    pub fn start_playbook_fixer_run(
        &mut self,
        _authority: &CoreWriteAuthority,
        run: PlaybookFixerRunRecord,
        attempts_max: u32,
    ) -> Result<(), StoreError> {
        let of_step = |other: &&PlaybookFixerRunRecord| {
            other.task_id == run.task_id && other.milestone_id == run.milestone_id
        };
        let runs = &self.state.playbook_fixer_runs;
        let used = runs.iter().filter(of_step).count();
        if !run.is_valid()
            || run.outcome != PlaybookFixerOutcome::InProgress
            || run.attempt as usize != used + 1
            || run.attempt > attempts_max
            || runs.iter().any(|other| other.id == run.id)
            || runs
                .iter()
                .filter(of_step)
                .any(|other| other.head_commit == run.head_commit)
            || !self
                .state
                .projects
                .iter()
                .any(|project| project.id == run.project_id)
        {
            return Err(StoreError::ConstraintViolation);
        }
        let previous = self.state.clone();
        while self
            .state
            .playbook_fixer_runs
            .iter()
            .filter(|other| other.project_id == run.project_id)
            .count()
            >= PLAYBOOK_FIXER_RUNS_PER_PROJECT_MAX
        {
            // Oldest first, and never one of this step's: they are its count.
            let Some(oldest) = self
                .state
                .playbook_fixer_runs
                .iter()
                .enumerate()
                .filter(|(_, other)| {
                    other.project_id == run.project_id
                        && other.outcome != PlaybookFixerOutcome::InProgress
                        && !(other.task_id == run.task_id && other.milestone_id == run.milestone_id)
                })
                .min_by_key(|(_, other)| other.started_at_epoch_ms)
                .map(|(index, _)| index)
            else {
                self.state = previous;
                return Err(StoreError::ConstraintViolation);
            };
            let past = self.state.playbook_fixer_runs.remove(oldest);
            self.state.pending_runs.past_run(PastAgentRun::Fix(past));
        }
        self.state.playbook_fixer_runs.push(run);
        self.commit_or_restore(previous).map(|_| ())
    }

    /// Records how a run ended, once.
    pub fn finish_playbook_fixer_run(
        &mut self,
        _authority: &CoreWriteAuthority,
        run: PlaybookFixerRunRecord,
    ) -> Result<(), StoreError> {
        let previous = self.state.clone();
        let current = self
            .state
            .playbook_fixer_runs
            .iter_mut()
            .find(|current| current.id == run.id)
            .ok_or(StoreError::NotFound)?;
        if !run.is_valid() || !current.is_finished_by(&run) {
            return Err(StoreError::ConstraintViolation);
        }
        *current = run;
        self.commit_or_restore(previous).map(|_| ())
    }

    /// No run outlives the daemon that started it.
    pub fn interrupt_playbook_fixer_runs_on_restart(
        &mut self,
        _authority: &CoreWriteAuthority,
        now: u64,
    ) -> Result<(), StoreError> {
        let previous = self.state.clone();
        for run in &mut self.state.playbook_fixer_runs {
            if run.outcome == PlaybookFixerOutcome::InProgress {
                run.outcome = PlaybookFixerOutcome::NothingPushed;
                run.finished_at_epoch_ms = Some(now.max(run.started_at_epoch_ms));
                run.reason = Some(
                    "TermLoop restarted before this run ended. A new commit on the pull request may be from it."
                        .into(),
                );
            }
        }
        if self.state.playbook_fixer_runs == previous.playbook_fixer_runs {
            return Ok(());
        }
        self.commit_or_restore(previous).map(|_| ())
    }
}
