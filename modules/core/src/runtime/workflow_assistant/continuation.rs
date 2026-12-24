//! One conversation with one agent until an admin clears it. Its process
//! ends with every answer; the next one resumes the provider's conversation.
//! Where that is not possible a message is answered by a fresh agent, as the
//! first one was: at most once, and only after the other one is gone.

use termloop_domain::{
    WorkflowAssistantConversation, WorkflowAssistantFailure, WorkflowAssistantTurnState,
};

use crate::{CoreError, CoreRuntime};

impl CoreRuntime {
    /// The process of an earlier answer still writes the conversation the
    /// next one resumes. It is on its way out: nothing holds its Session.
    pub(super) fn last_assistant_run_is_ending(
        &self,
        conversation: &WorkflowAssistantConversation,
    ) -> bool {
        conversation.continuation.as_ref().is_some_and(|known| {
            self.store.sessions().iter().any(|session| {
                session.lifecycle_state == "running"
                    && session.resume_ref.as_ref() == Some(&known.resume_ref)
            })
        })
    }

    /// The provider may have gone on under another reference; the run's own
    /// Session knows the current one.
    pub(super) fn follow_assistant_conversation(
        &self,
        turn_id: &str,
        conversation: &mut WorkflowAssistantConversation,
    ) {
        let current = self
            .workflow_assistant
            .runs
            .get(turn_id)
            .and_then(|run| {
                self.store
                    .sessions()
                    .iter()
                    .find(|session| session.id == run.session_id)
            })
            .and_then(|session| session.resume_ref.clone());
        if let (Some(known), Some(current)) = (&mut conversation.continuation, current) {
            known.resume_ref = current;
        }
    }

    /// Whether a message waits only for that process to end.
    pub fn waits_for_an_ending_assistant_run(&self) -> bool {
        self.store
            .workflow_assistant_conversations()
            .iter()
            .any(|conversation| {
                conversation
                    .turn
                    .as_ref()
                    .is_some_and(|turn| turn.state == WorkflowAssistantTurnState::Waiting)
                    && self.last_assistant_run_is_ending(conversation)
            })
    }

    /// Ends a turn whose agent is gone, or asks a fresh agent when the gone
    /// one was to continue a conversation. The fresh one continues nothing,
    /// so this happens once.
    pub(super) fn end_unanswered_turn(
        &mut self,
        turn_id: &str,
        project_id: &str,
        failure: WorkflowAssistantFailure,
    ) {
        let continued = self
            .workflow_assistant
            .runs
            .get(turn_id)
            .is_some_and(|run| run.continues);
        // Of these three no process is left that could still answer.
        let starts_over = continued
            && matches!(
                failure,
                WorkflowAssistantFailure::AgentCouldNotStart
                    | WorkflowAssistantFailure::AgentStopped
                    | WorkflowAssistantFailure::NoAnswer
            );
        if starts_over && self.start_assistant_over(turn_id, project_id).is_ok() {
            return;
        }
        self.fail_turn(turn_id, project_id, failure, None);
        // An agent that never began to work left nothing to continue.
        if failure == WorkflowAssistantFailure::SignInMissing
            && let Ok(mut conversation) = self.assistant_conversation(project_id)
            && conversation.continuation.take().is_some()
        {
            let _ = self.keep_conversation(conversation);
        }
    }

    fn start_assistant_over(&mut self, turn_id: &str, project_id: &str) -> Result<(), CoreError> {
        let mut conversation = self.assistant_conversation(project_id)?;
        let turn = conversation
            .turn
            .as_mut()
            .filter(|turn| turn.id == turn_id && !turn.state.is_over())
            .ok_or(CoreError::NotFound)?;
        turn.state = WorkflowAssistantTurnState::Waiting;
        turn.started_at_epoch_ms = None;
        conversation.continuation = None;
        self.keep_conversation(conversation)?;
        self.let_go_of_assistant_run(turn_id);
        Ok(())
    }
}
