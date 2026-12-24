//! The conversation in which an admin asks for a change to a Project's
//! workflow. An agent answers one message at a time and may propose one
//! change; only an admin's click applies it. Everything the agent wrote is
//! untrusted text: it read the repository.

use serde::{Deserialize, Serialize};

use crate::{ChangeHistoryFailure, PlaybookDecisionActor, ResumeRef};

/// Kept per Project, the newest.
pub const WORKFLOW_ASSISTANT_MESSAGES_MAX: usize = 60;
pub const WORKFLOW_ASSISTANT_REQUEST_MAX_BYTES: usize = 4 * 1_024;
pub const WORKFLOW_ASSISTANT_REPLY_MAX_BYTES: usize = 8 * 1_024;
pub const WORKFLOW_PROPOSAL_MAX_BYTES: usize = 256 * 1_024;
pub const WORKFLOW_PROPOSAL_TITLE_MAX_CHARS: usize = 160;
/// How often one turn may correct a proposal the daemon refused.
pub const WORKFLOW_ASSISTANT_CORRECTIONS_MAX: u8 = 2;
/// Turns of all Projects that run at once. The others wait.
pub const WORKFLOW_ASSISTANT_RUNNING_MAX: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum WorkflowAssistantAuthor {
    Admin { actor: PlaybookDecisionActor },
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowAssistantMessage {
    pub id: String,
    pub author: WorkflowAssistantAuthor,
    pub text: String,
    pub sent_at_epoch_ms: u64,
    /// What the admin asked about: a step, or a Team agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<WorkflowAssistantSubject>,
    /// The proposal that came with the answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkflowAssistantSubjectKind {
    Step,
    TeamAgent,
    Job,
}

/// Named as it was when the message was sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowAssistantSubject {
    pub kind: WorkflowAssistantSubjectKind,
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkflowAssistantTurnState {
    /// Its agent has not started yet.
    Waiting,
    Working,
    Answered,
    Failed,
    Cancelled,
}

impl WorkflowAssistantTurnState {
    pub fn is_over(self) -> bool {
        !matches!(self, Self::Waiting | Self::Working)
    }
}

/// Why a turn ended without an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkflowAssistantFailure {
    /// No agent on the server can run it.
    AgentUnavailable,
    AgentCouldNotStart,
    /// It never began to work: usually nobody is signed in to its account.
    SignInMissing,
    /// It stopped with an error: usually its sign-in or usage limit.
    AgentStopped,
    /// It ended without saying anything.
    NoAnswer,
    /// Every proposal it made broke a rule; `detail` names the last one.
    ProposalInvalid,
    TimedOut,
    ServerRestarted,
    /// How the repository's changes travel could not be counted, so no agent
    /// was asked; `count_failure` says why.
    ChangesNotCounted,
}

/// The newest turn. It answers the message it names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowAssistantTurn {
    pub id: String,
    pub message_id: String,
    pub state: WorkflowAssistantTurnState,
    /// TermLoop counts how the repository's changes travel before the agent
    /// starts.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub counts_changes: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count_failure: Option<ChangeHistoryFailure>,
    /// The Project its agent's Session belongs to, for a conversation that
    /// belongs to none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ran_under_project_id: Option<String>,
    /// Proposals of this turn the daemon refused.
    #[serde(default)]
    pub corrections: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at_epoch_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<WorkflowAssistantFailure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum WorkflowProposalState {
    /// An admin can apply it.
    Open,
    Applied {
        actor: PlaybookDecisionActor,
    },
    Discarded,
}

/// What a proposal was made against. Applying it needs all of it unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowProposalBase {
    pub playbook_revision: u64,
    pub jobs_revision: u64,
    pub team_agents_revision: u64,
    /// Zero for proposals kept before requests could be built.
    #[serde(default)]
    pub request_flow_revision: u64,
}

/// The newest proposal of the conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowProposal {
    pub id: String,
    pub title: String,
    /// The admin's message it answers, which names the configuration version.
    pub request: String,
    pub base: WorkflowProposalBase,
    pub state: WorkflowProposalState,
    /// The complete change as JSON, checked by the daemon before it is kept.
    pub content: String,
}

/// The provider's own conversation the next message continues. The daemon's
/// alone: no client is ever told of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowAssistantContinuation {
    pub resume_ref: ResumeRef,
    /// The account it is kept in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    /// Of the instructions it began with.
    pub instructions_version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowAssistantConversation {
    pub project_id: String,
    pub revision: u64,
    pub messages: Vec<WorkflowAssistantMessage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<WorkflowAssistantTurn>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal: Option<WorkflowProposal>,
    /// Absent until an agent began, and where its provider cannot continue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuation: Option<WorkflowAssistantContinuation>,
}

/// Plain text of several lines within `max` bytes.
pub fn valid_workflow_assistant_text(text: &str, max: usize) -> bool {
    !text.trim().is_empty()
        && text.len() <= max
        && !text
            .chars()
            .any(|character| character.is_control() && !matches!(character, '\n' | '\t'))
}

fn one_line(value: &str, max_chars: usize) -> bool {
    !value.trim().is_empty()
        && value.chars().count() <= max_chars
        && !value.chars().any(char::is_control)
}

impl WorkflowAssistantMessage {
    fn is_valid(&self) -> bool {
        let max = match &self.author {
            WorkflowAssistantAuthor::Admin { actor } => {
                if !actor.is_valid() {
                    return false;
                }
                WORKFLOW_ASSISTANT_REQUEST_MAX_BYTES
            }
            WorkflowAssistantAuthor::Assistant => WORKFLOW_ASSISTANT_REPLY_MAX_BYTES,
        };
        one_line(&self.id, 128)
            && valid_workflow_assistant_text(&self.text, max)
            && self
                .subject
                .as_ref()
                .is_none_or(|subject| one_line(&subject.id, 128) && one_line(&subject.name, 256))
            && self
                .proposal_id
                .as_deref()
                .is_none_or(|id| one_line(id, 128))
    }
}

impl WorkflowProposal {
    fn is_valid(&self) -> bool {
        one_line(&self.id, 128)
            && one_line(&self.title, WORKFLOW_PROPOSAL_TITLE_MAX_CHARS)
            && valid_workflow_assistant_text(&self.request, WORKFLOW_ASSISTANT_REQUEST_MAX_BYTES)
            && !self.content.is_empty()
            && self.content.len() <= WORKFLOW_PROPOSAL_MAX_BYTES
            && match &self.state {
                WorkflowProposalState::Applied { actor } => actor.is_valid(),
                _ => true,
            }
    }
}

impl WorkflowAssistantConversation {
    pub fn new(project_id: String) -> Self {
        Self {
            project_id,
            revision: 0,
            messages: Vec::new(),
            turn: None,
            proposal: None,
            continuation: None,
        }
    }

    /// Whether an agent works on an answer or is about to.
    pub fn is_busy(&self) -> bool {
        self.turn.as_ref().is_some_and(|turn| !turn.state.is_over())
    }

    /// Adds a message; the oldest make room.
    pub fn say(&mut self, message: WorkflowAssistantMessage) {
        self.messages.push(message);
        let excess = self
            .messages
            .len()
            .saturating_sub(WORKFLOW_ASSISTANT_MESSAGES_MAX);
        self.messages.drain(..excess);
    }

    pub fn is_valid(&self) -> bool {
        !self.project_id.trim().is_empty()
            && self.messages.len() <= WORKFLOW_ASSISTANT_MESSAGES_MAX
            && self.messages.iter().enumerate().all(|(index, message)| {
                message.is_valid()
                    && !self.messages[..index]
                        .iter()
                        .any(|earlier| earlier.id == message.id)
            })
            && self.turn.as_ref().is_none_or(|turn| {
                one_line(&turn.id, 128)
                    && one_line(&turn.message_id, 128)
                    && turn
                        .ran_under_project_id
                        .as_deref()
                        .is_none_or(|id| one_line(id, 256))
                    && turn.corrections <= WORKFLOW_ASSISTANT_CORRECTIONS_MAX
                    && turn.failure.is_some() == (turn.state == WorkflowAssistantTurnState::Failed)
                    && turn.count_failure.is_some()
                        == (turn.failure == Some(WorkflowAssistantFailure::ChangesNotCounted))
                    && turn
                        .detail
                        .as_deref()
                        .is_none_or(|detail| one_line(detail, 1_000))
            })
            && self
                .proposal
                .as_ref()
                .is_none_or(WorkflowProposal::is_valid)
            && self.continuation.as_ref().is_none_or(|known| {
                known.resume_ref.validate()
                    && known
                        .account_id
                        .as_deref()
                        .is_none_or(|id| one_line(id, 128))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(id: usize, text: &str) -> WorkflowAssistantMessage {
        WorkflowAssistantMessage {
            id: format!("message-{id}"),
            author: WorkflowAssistantAuthor::Assistant,
            text: text.into(),
            sent_at_epoch_ms: 1,
            subject: None,
            proposal_id: None,
        }
    }

    #[test]
    fn a_conversation_keeps_its_newest_messages_only() {
        let mut conversation = WorkflowAssistantConversation::new("project-1".into());
        for index in 0..WORKFLOW_ASSISTANT_MESSAGES_MAX + 3 {
            conversation.say(message(index, "Hello\nthere"));
        }
        assert_eq!(conversation.messages.len(), WORKFLOW_ASSISTANT_MESSAGES_MAX);
        assert_eq!(conversation.messages[0].id, "message-3");
        assert!(conversation.is_valid());
        conversation.messages.push(message(
            0,
            &"x".repeat(WORKFLOW_ASSISTANT_REPLY_MAX_BYTES + 1),
        ));
        conversation.messages.remove(0);
        assert!(!conversation.is_valid());
    }

    #[test]
    fn only_a_failed_turn_names_a_failure() {
        let mut conversation = WorkflowAssistantConversation::new("project-1".into());
        conversation.turn = Some(WorkflowAssistantTurn {
            id: "turn-1".into(),
            message_id: "message-1".into(),
            state: WorkflowAssistantTurnState::Working,
            counts_changes: false,
            count_failure: None,
            ran_under_project_id: None,
            corrections: 0,
            started_at_epoch_ms: Some(1),
            failure: None,
            detail: None,
        });
        assert!(conversation.is_valid() && conversation.is_busy());
        conversation.turn.as_mut().unwrap().state = WorkflowAssistantTurnState::Failed;
        assert!(!conversation.is_valid() && !conversation.is_busy());
        conversation.turn.as_mut().unwrap().failure =
            Some(WorkflowAssistantFailure::ServerRestarted);
        assert!(conversation.is_valid());
    }
}
