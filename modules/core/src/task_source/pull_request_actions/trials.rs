//! An admin's "Try this action": one action of a step is carried out for a
//! change that need not stand there.
//!
//! The run is started and followed like any other, by the same agent with the
//! same instructions, tools, and recipient. Only its mark tells it apart: the
//! change does not wait for it, and the action still happens once the step is
//! really answered.

use serde::Deserialize;
use serde_json::{Value, json};
use termloop_domain::{PlaybookStepProgress, TaskStatus};

use super::*;
use crate::CoreError;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TryAction {
    project_id: String,
    task_id: String,
    milestone_id: String,
    answer: PlaybookStepAnswer,
    kind: PlaybookStepActionKind,
    expected_revision: Option<u64>,
}

impl CoreRuntime {
    pub(crate) fn try_playbook_action(&mut self, params: Value) -> Result<Value, CoreError> {
        let params: TryAction = serde_json::from_value(params)
            .map_err(|_| CoreError::InvalidParams("action to try".into()))?;
        if params
            .expected_revision
            .is_some_and(|revision| revision != self.store.revision())
        {
            return Err(CoreError::RevisionConflict);
        }
        if !self.store.tasks().iter().any(|task| {
            task.id == params.task_id
                && task.project_id == params.project_id
                && task.status == TaskStatus::Open
                && task.archived_at_epoch_ms.is_none()
        }) {
            return Err(CoreError::NotFound);
        }
        let step = self
            .store
            .playbook_for_project(&params.project_id)
            .and_then(|playbook| {
                playbook
                    .milestones
                    .iter()
                    .find(|step| step.id == params.milestone_id)
            })
            .ok_or(CoreError::NotFound)?;
        let action = match params.answer {
            PlaybookStepAnswer::Yes => &step.on_yes_actions,
            PlaybookStepAnswer::No => &step.on_no_actions,
        }
        .iter()
        .find(|action| action.kind() == params.kind)
        .ok_or(CoreError::NotFound)?;
        let head = self
            .pull_request_task_head_oid(&params.task_id)
            .filter(|head| valid_commit_oid(head))
            .ok_or_else(|| {
                CoreError::InvalidParams(
                    "an action is tried with a pull request whose commit is known".into(),
                )
            })?;
        self.require_change_is_on(&params.task_id)?;
        if self.store.playbook_action_runs().iter().any(|run| {
            run.trial
                && !run.state.is_over()
                && run.milestone_id == step.id
                && run.project_id == params.project_id
                && run.answer == params.answer
                && run.kind == params.kind
        }) {
            return Err(CoreError::InvalidParams(
                "this action is being tried right now".into(),
            ));
        }
        // Its agent goes on from the answer when there is one.
        let answered_by_agent = self
            .store
            .playbook_step_progress()
            .iter()
            .find(|answer| answer.task_id == params.task_id && answer.milestone_id == step.id)
            .is_some_and(given_by_agent);
        let run = PlaybookActionRun {
            entry: self.step_entry(&params.project_id, &params.task_id, &step.id),
            created_at_epoch_ms: termloop_platform::current_epoch_ms(),
            answered_by_agent,
            waits: false,
            trial: true,
            ..asked_run(
                &params.project_id,
                &params.task_id,
                step,
                params.answer,
                action,
                head,
            )
        };
        self.store
            .add_playbook_action_trial(&self.write_authority, run)
            .map_err(store_error)?;
        Ok(json!({ "stateRevision": self.store.revision() }))
    }
}

pub(super) fn given_by_agent(answer: &PlaybookStepProgress) -> bool {
    answer.evaluator == PlaybookStepEvaluator::Routine && answer.hand_decision.is_none()
}
