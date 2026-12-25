//! Trials a person starts for a change they chose.
//!
//! Which run it is, is known from the start. One the change waits for is the
//! step's ordinary check and counts; every other one, and every action, is
//! only shown. The way kept so far stays until a helper has proven another.

use super::*;

const NEVER_BEGAN: &str = "It stopped before its agent began. Run the trial again.";
const CALLED_OFF: &str = "It was called off before it came to an end.";
const MOVED_ON: &str = "The change moved on before the agent could run. Run the trial again.";

/// A trial nothing more comes of.
fn failed(mut trial: PlaybookStepTrial, said: String, now: u64) -> PlaybookStepTrial {
    trial.missing = Some(said);
    trial.technical = false;
    trial.repeats = false;
    trial.since_epoch_ms = now;
    trial.settle(State::Failed);
    trial
}

impl CoreRuntime {
    /// One at a time for each of a step's agents, its helper included.
    pub(crate) fn require_no_trial_at_work(
        step: &PlaybookMilestone,
        action: Option<PlaybookStepTrialAction>,
    ) -> Result<(), CoreError> {
        let is_at_work = |trial: &PlaybookStepTrial| trial.action == action && trial.is_at_work();
        if step.trials.iter().any(is_at_work) {
            return Err(CoreError::InvalidParams(
                "a trial of this is at work right now".into(),
            ));
        }
        Ok(())
    }

    pub(super) fn task_is_open(&self, task_id: &str) -> bool {
        self.store.tasks().iter().any(|task| {
            task.id == task_id
                && task.status == termloop_domain::TaskStatus::Open
                && task.archived_at_epoch_ms.is_none()
        })
    }

    /// Makes this run the trial of one of the step's agents.
    pub(crate) fn begin_trial_by_hand(
        &mut self,
        project_id: &str,
        milestone_id: &str,
        action: Option<PlaybookStepTrialAction>,
        run_id: &str,
        task_id: &str,
        only_shown: bool,
    ) -> Result<(), CoreError> {
        let step = self
            .step_of(project_id, milestone_id)
            .ok_or(CoreError::NotFound)?;
        Self::require_no_trial_at_work(step, action)?;
        let now = termloop_platform::current_epoch_ms();
        let opened = self.opened_trial(step, action, now)?;
        let was_off = step
            .trials
            .iter()
            .any(|trial| trial.action == action && trial.state == State::Off);
        let trial = PlaybookStepTrial {
            state: State::Running,
            by_hand: true,
            only_shown,
            stays_off: was_off,
            runs: vec![run_id.to_owned()],
            task_id: Some(task_id.to_owned()),
            ..opened
        };
        self.put_step_trial(project_id, milestone_id, trial)
    }

    /// A trial that did not begin. What was learnt before stays, unless it was
    /// for another question.
    pub(super) fn opened_trial(
        &self,
        step: &PlaybookMilestone,
        action: Option<PlaybookStepTrialAction>,
        now: u64,
    ) -> Result<PlaybookStepTrial, CoreError> {
        let (_, asked_for) = self
            .trials_wanted(step)
            .into_iter()
            .find(|(wanted, _)| *wanted == action)
            .ok_or_else(|| {
                CoreError::InvalidParams("no agent does this, so it has no trial".into())
            })?;
        let known = step
            .trials
            .iter()
            .find(|trial| trial.action == action)
            .filter(|known| known.asked_for == asked_for || known.state == State::Off);
        Ok(PlaybookStepTrial {
            way: known.and_then(|known| known.way.clone()),
            usage: known.map(|known| known.usage).unwrap_or_default(),
            ..PlaybookStepTrial::open(action, asked_for, now)
        })
    }

    /// Puts it in the place of the one its agent had.
    pub(super) fn put_step_trial(
        &mut self,
        project_id: &str,
        milestone_id: &str,
        trial: PlaybookStepTrial,
    ) -> Result<(), CoreError> {
        let mut trials = self
            .step_of(project_id, milestone_id)
            .ok_or(CoreError::NotFound)?
            .trials
            .clone();
        match trials.iter_mut().find(|known| known.action == trial.action) {
            Some(known) => *known = trial,
            None => trials.push(trial),
        }
        let steps = vec![(milestone_id.to_owned(), trials)];
        self.store
            .keep_step_trials(&self.write_authority, project_id, steps)
            .map_err(store_error)
    }

    /// Its run was called off, or is gone.
    pub(super) fn after_a_run_called_off(
        &self,
        project_id: &str,
        step: &PlaybookMilestone,
        mut trial: PlaybookStepTrial,
        said: Option<&str>,
        now: u64,
    ) -> PlaybookStepTrial {
        if trial.only_shown || trial.action.is_some() {
            return failed(trial, sentence(said.unwrap_or_default(), CALLED_OFF), now);
        }
        // The step asks for this change again by itself.
        trial.runs.pop();
        trial.repeats = true;
        self.with_its_repeat(project_id, step, trial, now)
    }

    /// Its check has no record: it starts, waits, or never will.
    pub(super) fn before_its_record(
        &self,
        project_id: &str,
        step: &PlaybookMilestone,
        trial: PlaybookStepTrial,
        now: u64,
    ) -> PlaybookStepTrial {
        let run_id = trial.runs.last().map(String::as_str).unwrap_or_default();
        if self.step_check_is_claimed(&step.routine_id, run_id) {
            return trial;
        }
        if let Some(said) = self.step_trial_failure(run_id) {
            let said = said.to_owned();
            return failed(trial, said, now);
        }
        let never = Some(NEVER_BEGAN);
        self.after_a_run_called_off(project_id, step, trial, never, now)
    }

    /// Whether the step asks for this change now, and not only after a wait.
    fn step_check_is_coming(&self, step: &PlaybookMilestone, task_id: &str, now: u64) -> bool {
        self.step_run_now_covers(&step.routine_id, task_id)
            || self
                .current_step_checks(&step.routine_id)
                .iter()
                .any(|check| self.claimed_step_task_id(check).as_deref() == Some(task_id))
            || !self.store.playbook_step_progress().iter().any(|answer| {
                answer.task_id == task_id
                    && answer.milestone_id == step.id
                    && answer.next_attempt_at_epoch_ms > Some(now)
            })
    }

    /// Why the check it waits for will not come, once that is known.
    pub(super) fn without_its_repeat(
        &self,
        step: &PlaybookMilestone,
        trial: &PlaybookStepTrial,
        now: u64,
    ) -> Option<PlaybookStepTrial> {
        let task_id = trial.task_id.as_deref()?;
        let error = self.store.playbook_step_progress().iter().find(|answer| {
            answer.task_id == task_id
                && answer.milestone_id == step.id
                && answer.technical_error.is_some()
                && answer.decided_at_epoch_ms >= trial.since_epoch_ms
        });
        let said = match error {
            Some(answer) => sentence(&answer.evidence, NEVER_BEGAN),
            None if self
                .askable_step_assignment(&step.routine_id, task_id)
                .is_none() =>
            {
                MOVED_ON.to_owned()
            }
            None if !self.step_check_is_coming(step, task_id, now) => NEVER_BEGAN.to_owned(),
            None => return None,
        };
        Some(failed(trial.clone(), said, now))
    }
}
