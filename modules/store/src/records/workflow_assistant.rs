use termloop_domain::{
    CONTAINER_ASSISTANT_CONVERSATION_ID, ContainerHelpRecord, PastAgentRun,
    WorkflowAssistantConversation, WorkflowAssistantFailure, WorkflowAssistantTurnState,
};

use super::super::{CoreWriteAuthority, CurrentState, Store, StoreError};

/// Whether this is a Project, or the one conversation that belongs to none.
fn may_have_a_conversation(state: &CurrentState, id: &str) -> bool {
    id == CONTAINER_ASSISTANT_CONVERSATION_ID
        || state.projects.iter().any(|project| project.id == id)
}

/// Every conversation is valid, belongs to an existing Project or the server,
/// and is the only one there.
pub(crate) fn conversations_are_invalid(state: &CurrentState) -> bool {
    let conversations = &state.workflow_assistant_conversations;
    conversations.iter().enumerate().any(|(index, known)| {
        !known.is_valid()
            || !may_have_a_conversation(state, &known.project_id)
            || conversations[index + 1..]
                .iter()
                .any(|other| other.project_id == known.project_id)
    })
}

/// An ended run goes to the runs of the Project it ran under; the
/// conversation knows only its newest turn.
fn keep_ended_run(
    previous: &CurrentState,
    state: &mut CurrentState,
    next: &WorkflowAssistantConversation,
) {
    let was_over = previous
        .workflow_assistant_conversations
        .iter()
        .find(|known| known.project_id == next.project_id)
        .and_then(|known| known.turn.as_ref())
        .zip(next.turn.as_ref())
        .is_none_or(|(before, now)| before.id != now.id || before.state.is_over());
    let ended = ContainerHelpRecord::of(next, termloop_platform::current_epoch_ms())
        .filter(|run| run.state.is_over() && !was_over)
        .filter(|run| {
            let mut projects = state.projects.iter();
            projects.any(|project| project.id == run.project_id)
        });
    if let Some(ended) = ended {
        state
            .pending_runs
            .past_run(PastAgentRun::ContainerHelp(ended));
    }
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
        if !next.is_valid() || !may_have_a_conversation(&self.state, &next.project_id) {
            return Err(StoreError::ConstraintViolation);
        }
        let previous = self.state.clone();
        self.state
            .workflow_assistant_conversations
            .retain(|known| known.project_id != next.project_id);
        keep_ended_run(&previous, &mut self.state, &next);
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
        let mut conversations = std::mem::take(&mut self.state.workflow_assistant_conversations);
        for conversation in &mut conversations {
            if let Some(turn) = conversation
                .turn
                .as_mut()
                .filter(|turn| !turn.state.is_over())
            {
                turn.state = WorkflowAssistantTurnState::Failed;
                turn.failure = Some(WorkflowAssistantFailure::ServerRestarted);
                conversation.revision = conversation.revision.saturating_add(1);
                keep_ended_run(&previous, &mut self.state, conversation);
            }
        }
        self.state.workflow_assistant_conversations = conversations;
        self.commit_or_restore(previous).map(|_| ())
    }
}
