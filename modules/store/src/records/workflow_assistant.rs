use termloop_domain::{
    WorkflowAssistantConversation, WorkflowAssistantFailure, WorkflowAssistantTurnState,
};

use super::super::{CoreWriteAuthority, CurrentState, Store, StoreError};

/// Every conversation is valid, belongs to an existing Project, and is that
/// Project's only one.
pub(crate) fn conversations_are_invalid(state: &CurrentState) -> bool {
    let conversations = &state.workflow_assistant_conversations;
    conversations.iter().enumerate().any(|(index, known)| {
        !known.is_valid()
            || !state
                .projects
                .iter()
                .any(|project| project.id == known.project_id)
            || conversations[index + 1..]
                .iter()
                .any(|other| other.project_id == known.project_id)
    })
}

impl Store {
    pub fn workflow_assistant_conversations(&self) -> &[WorkflowAssistantConversation] {
        &self.state.workflow_assistant_conversations
    }

    pub fn workflow_assistant_conversation(
        &self,
        project_id: &str,
    ) -> Option<&WorkflowAssistantConversation> {
        self.state
            .workflow_assistant_conversations
            .iter()
            .find(|known| known.project_id == project_id)
    }

    /// Takes the conversation one step further. `next` carries the revision
    /// it was read at; the kept one is one higher.
    pub fn advance_workflow_assistant_conversation(
        &mut self,
        _authority: &CoreWriteAuthority,
        mut next: WorkflowAssistantConversation,
    ) -> Result<(), StoreError> {
        let current = self
            .workflow_assistant_conversation(&next.project_id)
            .map_or(0, |known| known.revision);
        if current != next.revision {
            return Err(StoreError::RevisionConflict);
        }
        next.revision = current
            .checked_add(1)
            .ok_or(StoreError::ConstraintViolation)?;
        if !next.is_valid()
            || !self
                .state
                .projects
                .iter()
                .any(|project| project.id == next.project_id)
        {
            return Err(StoreError::ConstraintViolation);
        }
        let previous = self.state.clone();
        self.state
            .workflow_assistant_conversations
            .retain(|known| known.project_id != next.project_id);
        self.state.workflow_assistant_conversations.push(next);
        self.commit_or_restore(previous).map(|_| ())
    }

    /// No agent outlives the daemon that started it, so its answer is never
    /// going to come. The admin sees why and can ask again.
    pub fn settle_workflow_assistant_on_restart(
        &mut self,
        _authority: &CoreWriteAuthority,
    ) -> Result<(), StoreError> {
        if !self
            .state
            .workflow_assistant_conversations
            .iter()
            .any(WorkflowAssistantConversation::is_busy)
        {
            return Ok(());
        }
        let previous = self.state.clone();
        for conversation in &mut self.state.workflow_assistant_conversations {
            if let Some(turn) = conversation
                .turn
                .as_mut()
                .filter(|turn| !turn.state.is_over())
            {
                turn.state = WorkflowAssistantTurnState::Failed;
                turn.failure = Some(WorkflowAssistantFailure::ServerRestarted);
                conversation.revision = conversation.revision.saturating_add(1);
            }
        }
        self.commit_or_restore(previous).map(|_| ())
    }
}
