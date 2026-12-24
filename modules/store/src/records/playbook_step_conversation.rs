use termloop_domain::{PLAYBOOK_STEP_CONVERSATIONS_PER_PROJECT_MAX, PlaybookStepConversation};

use super::super::{CoreWriteAuthority, CurrentState, Store, StoreError};

pub(crate) fn conversations_are_invalid(state: &CurrentState) -> bool {
    let mut places = std::collections::HashSet::new();
    state.playbook_step_conversations.iter().any(|known| {
        !known.is_valid()
            || !places.insert((&known.task_id, &known.milestone_id, &known.team_agent_id))
            || !state.tasks.iter().any(|task| task.id == known.task_id)
    })
}

impl Store {
    pub fn playbook_step_conversations(&self) -> &[PlaybookStepConversation] {
        &self.state.playbook_step_conversations
    }

    /// Replaces what the same agent last knew of the same step for the Task.
    pub fn keep_playbook_step_conversation(
        &mut self,
        _authority: &CoreWriteAuthority,
        next: PlaybookStepConversation,
    ) -> Result<(), StoreError> {
        let has_task = self
            .state
            .tasks
            .iter()
            .any(|task| task.id == next.task_id && task.project_id == next.project_id);
        if !next.is_valid() || !has_task {
            return Err(StoreError::ConstraintViolation);
        }
        let previous = self.state.clone();
        let known = &mut self.state.playbook_step_conversations;
        known.retain(|known| !known.is_same_place(&next));
        let of_project = known
            .iter()
            .filter(|known| known.project_id == next.project_id)
            .count();
        if of_project >= PLAYBOOK_STEP_CONVERSATIONS_PER_PROJECT_MAX
            && let Some((oldest, _)) = known
                .iter()
                .enumerate()
                .filter(|(_, known)| known.project_id == next.project_id)
                .min_by_key(|(_, known)| known.finished_at_epoch_ms)
        {
            known.remove(oldest);
        }
        known.push(next);
        self.commit_or_restore(previous).map(|_| ())
    }
}
