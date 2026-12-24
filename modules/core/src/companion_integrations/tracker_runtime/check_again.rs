//! An admin's "Try again" for the step a change stands at: "Run now" for one
//! Task, named by the step instead of its Routine.

use serde::Deserialize;

use super::*;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CheckAgain {
    project_id: String,
    task_id: String,
    milestone_id: String,
    expected_revision: Option<u64>,
}

impl CoreRuntime {
    /// Asks the same step again now. A second request before the check starts
    /// changes nothing; one while it runs is refused.
    pub(crate) fn check_playbook_step_again(&mut self, params: Value) -> Result<Value, CoreError> {
        let params: CheckAgain = serde_json::from_value(params)
            .map_err(|_| CoreError::InvalidParams("step to check".into()))?;
        if params
            .expected_revision
            .is_some_and(|revision| revision != self.store.revision())
        {
            return Err(CoreError::RevisionConflict);
        }
        if !self
            .store
            .tasks()
            .iter()
            .any(|task| task.id == params.task_id && task.project_id == params.project_id)
        {
            return Err(CoreError::NotFound);
        }
        let routine_id = self
            .store
            .playbook_for_project(&params.project_id)
            .and_then(|playbook| {
                playbook
                    .milestones
                    .iter()
                    .find(|step| step.id == params.milestone_id)
            })
            .map(|step| step.routine_id.clone())
            .ok_or(CoreError::NotFound)?;
        if self.step_task_is_checked(&routine_id, &params.task_id) {
            return Err(CoreError::InvalidParams(
                "this step is being checked right now".into(),
            ));
        }
        let now = termloop_platform::current_epoch_ms();
        self.run_task_routine_now(&routine_id, &params.task_id, now)?;
        // An earlier answer never stands in for the check a person asked for,
        // and a Routine keeps only one Task to run now, so this one is also
        // brought forward by itself.
        self.forget_answered_steps(std::slice::from_ref(&params.task_id));
        self.nudge_steps_after(&[(routine_id, params.task_id)], now, 0);
        Ok(json!({ "stateRevision": self.store.revision() }))
    }
}
