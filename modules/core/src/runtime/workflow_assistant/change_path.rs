//! Finding out how a Project's changes get from branch to branch. An admin
//! asks for it with one click; the daemon first counts the repository's own
//! history, outside the core lock, and only then the assistant's agent
//! starts, with the counted numbers as data. When they cannot be counted no
//! agent is asked: it would have to guess.

use serde::Deserialize;
use serde_json::{Value, json};
use termloop_domain::{
    ChangeHistory, ChangeHistoryFailure, PlaybookDecisionActor, WorkflowAssistantFailure,
    WorkflowAssistantTurnState,
};

use super::{AGENT_UNAVAILABLE, BUSY};
use crate::task_source::ChangeHistoryCount;
use crate::{CoreError, CoreRuntime, store_error};

/// Repositories counted at the same time. One count is minutes of Git and
/// GitHub at most.
const COUNTING_MAX: usize = 2;
const HOUR_MS: u64 = 60 * 60 * 1_000;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FindParams {
    project_id: String,
}

impl CoreRuntime {
    /// Records an admin's click as their message. Counting starts with the
    /// server's next pass; nothing else ever starts it.
    pub fn find_change_path(
        &mut self,
        params: Value,
        actor: PlaybookDecisionActor,
        now: u64,
    ) -> Result<Value, CoreError> {
        let FindParams { project_id } = serde_json::from_value(params)
            .map_err(|_| CoreError::InvalidParams("projectId".into()))?;
        let conversation = self.assistant_conversation(&project_id)?;
        if conversation.is_busy() {
            return Ok(self.assistant_refusal(&project_id, BUSY, None));
        }
        if self.workflow_assistant_agent(&project_id).is_none() {
            return Ok(self.assistant_refusal(&project_id, AGENT_UNAVAILABLE, None));
        }
        let text = match self.tracked_branches_of(&project_id).last() {
            Some(last) => format!("Find out how changes reach {last}."),
            None => "Find out how changes travel here.".into(),
        };
        self.ask_assistant(conversation, text, actor, None, true, now)?;
        Ok(self.assistant_acceptance(&project_id))
    }

    /// The branches the Project follows, in the order changes travel. Of
    /// several pull-request sources, the one that follows the most.
    pub(super) fn tracked_branches_of(&self, project_id: &str) -> Vec<String> {
        self.store
            .task_source_configurations()
            .iter()
            .filter(|source| source.project_id == project_id)
            .map(|source| &source.tracked_branches)
            .rev()
            .max_by_key(|branches| branches.len())
            .cloned()
            .unwrap_or_default()
    }

    /// The counts whose turn it is, each with its turn. The caller runs them
    /// outside the lock and hands every one back.
    pub fn plan_due_change_counts(&mut self) -> Vec<(String, ChangeHistoryCount)> {
        let mut due = self
            .store
            .workflow_assistant_conversations()
            .iter()
            .filter_map(|conversation| {
                let turn = conversation.turn.as_ref().filter(|turn| {
                    turn.counts_changes
                        && turn.state == WorkflowAssistantTurnState::Waiting
                        && !self.workflow_assistant.counts.contains(&turn.id)
                })?;
                let asked_at = conversation.messages.last()?.sent_at_epoch_ms;
                Some((asked_at, turn.id.clone(), conversation.project_id.clone()))
            })
            .collect::<Vec<_>>();
        due.sort();
        due.truncate(COUNTING_MAX.saturating_sub(self.workflow_assistant.counts.len()));
        due.into_iter()
            .filter_map(|(_, turn_id, project_id)| {
                let count = self
                    .plan_change_history(&project_id, self.tracked_branches_of(&project_id))
                    .ok()?;
                self.workflow_assistant.counts.insert(turn_id.clone());
                Some((turn_id, count))
            })
            .collect()
    }

    /// Keeps what was counted and lets the agent start, or ends the turn. A
    /// turn that was cancelled meanwhile keeps nothing.
    pub fn finish_change_count(
        &mut self,
        turn_id: &str,
        counted: Result<ChangeHistory, ChangeHistoryFailure>,
    ) -> Result<(), CoreError> {
        self.workflow_assistant.counts.remove(turn_id);
        let Some(mut conversation) = self
            .store
            .workflow_assistant_conversations()
            .iter()
            .find(|conversation| {
                conversation.turn.as_ref().is_some_and(|turn| {
                    turn.id == turn_id && turn.state == WorkflowAssistantTurnState::Waiting
                })
            })
            .cloned()
        else {
            return Ok(());
        };
        let Some(turn) = &mut conversation.turn else {
            return Ok(());
        };
        let project_id = conversation.project_id.clone();
        match counted {
            Ok(history) => {
                self.store
                    .put_change_history(&self.write_authority, &project_id, history)
                    .map_err(store_error)?;
                self.forget_change_path_mismatch(&project_id);
                turn.counts_changes = false;
            }
            Err(failure) => {
                turn.state = WorkflowAssistantTurnState::Failed;
                turn.failure = Some(WorkflowAssistantFailure::ChangesNotCounted);
                turn.count_failure = Some(failure);
            }
        }
        self.keep_conversation(conversation)
    }

    /// The counted facts for the agent: numbers and branch names only, with
    /// times a reader can use. `null` when nothing was counted.
    pub(super) fn change_history_reading(&self, project_id: &str, now: u64) -> Value {
        let Some(history) = self
            .store
            .project_change_history(project_id)
            .and_then(|known| known.history.as_ref())
        else {
            return Value::Null;
        };
        let days = |ms: u64| ms / (24 * HOUR_MS);
        let mut hops = json!(history.hops);
        for hop in hops.as_array_mut().into_iter().flatten() {
            for (from, to) in [
                ("medianDelayMs", "medianDelayHours"),
                ("p90DelayMs", "p90DelayHours"),
            ] {
                if let Some(ms) = hop
                    .as_object_mut()
                    .and_then(|hop| hop.remove(from))
                    .and_then(|ms| ms.as_u64())
                {
                    hop[to] = json!(ms.div_ceil(HOUR_MS));
                }
            }
        }
        json!({
            "countedDaysAgo": days(now.saturating_sub(history.counted_at_epoch_ms)),
            "days": days(history.counted_at_epoch_ms - history.since_epoch_ms),
            "truncated": history.truncated,
            "branches": history.branches,
            "hops": hops,
        })
    }

    /// Adds the stored facts and the warning, when there are any.
    pub(super) fn add_change_path_facts(&self, project_id: &str, value: &mut Value) {
        if let Some(history) = self
            .store
            .project_change_history(project_id)
            .and_then(|known| known.history.as_ref())
        {
            value["changeHistory"] = json!(history);
        }
        if let Some(mismatch) = self.change_path_mismatch(project_id) {
            value["changePathMismatch"] = json!(mismatch);
        }
    }
}
