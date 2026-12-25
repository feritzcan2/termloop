use termloop_domain::{PastAgentRun, PlaybookStepTrial, StepHelpRecord, StepHelpState};

use super::super::{CoreWriteAuthority, CurrentState, Store, StoreError};

pub(crate) fn helps_are_invalid(state: &CurrentState) -> bool {
    state.step_helps.iter().enumerate().any(|(index, help)| {
        !help.is_valid()
            || !state
                .projects
                .iter()
                .any(|project| project.id == help.project_id)
            || state.step_helps[..index]
                .iter()
                .any(|earlier| earlier.project_id == help.project_id)
    })
}

impl Store {
    /// The newest helper's run of each Project that had one.
    pub fn step_helps(&self) -> &[StepHelpRecord] {
        &self.state.step_helps
    }

    /// Replaces what is known of the trials of these steps of the active
    /// pipeline. The document stays at its revision: no person changed it.
    pub fn keep_step_trials(
        &mut self,
        _authority: &CoreWriteAuthority,
        project_id: &str,
        steps: Vec<(String, Vec<PlaybookStepTrial>)>,
    ) -> Result<(), StoreError> {
        let previous = self.state.clone();
        self.replace_trials(project_id, steps)
            .inspect_err(|_| self.state = previous.clone())?;
        self.commit_or_restore(previous).map(|_| ())
    }

    fn replace_trials(
        &mut self,
        project_id: &str,
        steps: Vec<(String, Vec<PlaybookStepTrial>)>,
    ) -> Result<(), StoreError> {
        let playbook = self
            .state
            .playbook_configurations
            .iter_mut()
            .find(|playbook| playbook.project_id == project_id)
            .ok_or(StoreError::NotFound)?;
        for (milestone_id, trials) in steps {
            let step = playbook
                .milestones
                .iter_mut()
                .find(|step| step.id == milestone_id)
                .ok_or(StoreError::NotFound)?;
            step.trials = trials;
            if !step.is_valid() {
                return Err(StoreError::ConstraintViolation);
            }
        }
        Ok(())
    }

    /// Records a helper's run, and in the same commit what it means for the
    /// step's trials. The run it replaces goes to the history.
    pub fn keep_step_help(
        &mut self,
        _authority: &CoreWriteAuthority,
        help: StepHelpRecord,
        trials: Option<Vec<PlaybookStepTrial>>,
    ) -> Result<(), StoreError> {
        let previous = self.state.clone();
        if let Some(trials) = trials {
            let steps = vec![(help.milestone_id.clone(), trials)];
            self.replace_trials(&help.project_id, steps)
                .inspect_err(|_| self.state = previous.clone())?;
        }
        let known = self
            .state
            .step_helps
            .iter()
            .position(|known| known.project_id == help.project_id);
        if let Some(index) = known {
            let known = self.state.step_helps.remove(index);
            if known.id != help.id {
                self.state
                    .pending_runs
                    .past_run(PastAgentRun::StepHelp(known));
            }
        }
        self.state.step_helps.push(help);
        if helps_are_invalid(&self.state) {
            self.state = previous;
            return Err(StoreError::ConstraintViolation);
        }
        self.commit_or_restore(previous).map(|_| ())
    }

    /// No agent outlives the daemon. The step keeps waiting for its helper,
    /// which then begins anew.
    pub fn interrupt_step_helps_on_restart(
        &mut self,
        _authority: &CoreWriteAuthority,
        now: u64,
    ) -> Result<(), StoreError> {
        let previous = self.state.clone();
        let mut changed = false;
        for help in &mut self.state.step_helps {
            if help.state == StepHelpState::Running {
                help.state = StepHelpState::Interrupted;
                help.finished_at_epoch_ms = Some(now.max(help.started_at_epoch_ms));
                help.detail = Some("The server restarted meanwhile.".into());
                changed = true;
            }
        }
        if !changed {
            return Ok(());
        }
        self.commit_or_restore(previous).map(|_| ())
    }
}
