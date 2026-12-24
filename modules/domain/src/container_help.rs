//! The server-wide conversation about its container engine. It is a
//! conversation with the workflow assistant's machinery that belongs to no
//! Project, and what its agent may propose is data here: the server's limits
//! for one job, the engine's memory, or a thing an admin can start.

use serde::{Deserialize, Serialize};

use crate::{
    ProjectRunEnvironment, SharedRunLimits, WORKFLOW_ASSISTANT_REPLY_MAX_BYTES,
    WORKFLOW_ASSISTANT_REQUEST_MAX_BYTES, WorkflowAssistantAuthor, WorkflowAssistantConversation,
    WorkflowAssistantFailure, WorkflowAssistantTurnState, valid_workflow_assistant_text,
};

/// Stands where other conversations name their Project. No Project's id looks
/// like it.
pub const CONTAINER_ASSISTANT_CONVERSATION_ID: &str = "server:container-engine";

/// How one message was answered, kept with the runs of the Project its agent
/// ran under.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContainerHelpRecord {
    /// Of its turn.
    pub id: String,
    pub project_id: String,
    pub asked_at_epoch_ms: u64,
    pub started_at_epoch_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at_epoch_ms: Option<u64>,
    /// `Working` until it is over.
    pub state: WorkflowAssistantTurnState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<WorkflowAssistantFailure>,
    pub question: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
}

impl ContainerHelpRecord {
    /// The conversation's newest turn, once an agent started on it.
    pub fn of(conversation: &WorkflowAssistantConversation, now: u64) -> Option<Self> {
        if conversation.project_id != CONTAINER_ASSISTANT_CONVERSATION_ID {
            return None;
        }
        let turn = conversation.turn.as_ref()?;
        let messages = &conversation.messages;
        let asked = messages
            .iter()
            .find(|message| message.id == turn.message_id)?;
        let answer = messages
            .last()
            .filter(|message| message.author == WorkflowAssistantAuthor::Assistant)
            .filter(|_| turn.state == WorkflowAssistantTurnState::Answered);
        Some(Self {
            id: turn.id.clone(),
            project_id: turn.ran_under_project_id.clone()?,
            asked_at_epoch_ms: asked.sent_at_epoch_ms,
            started_at_epoch_ms: turn.started_at_epoch_ms?,
            finished_at_epoch_ms: turn.state.is_over().then_some(now),
            state: turn.state,
            failure: turn.failure,
            question: asked.text.clone(),
            answer: answer.map(|message| message.text.clone()),
        })
    }

    pub fn is_valid(&self) -> bool {
        !self.id.trim().is_empty()
            && !self.project_id.trim().is_empty()
            && self.finished_at_epoch_ms.is_some() == self.state.is_over()
            && self.failure.is_some() == (self.state == WorkflowAssistantTurnState::Failed)
            && valid_workflow_assistant_text(&self.question, WORKFLOW_ASSISTANT_REQUEST_MAX_BYTES)
            && self.answer.as_deref().is_none_or(|answer| {
                valid_workflow_assistant_text(answer, WORKFLOW_ASSISTANT_REPLY_MAX_BYTES)
            })
    }
}

/// The server's limits for one job the agent may propose. Those left out stay
/// as they are.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContainerRunLimits {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_mb: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpus: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_timeout_seconds: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_seconds: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_mb: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jobs_at_once: Option<u32>,
}

impl ContainerRunLimits {
    /// The same numbers as `limits` has them now.
    pub fn now(&self, limits: &SharedRunLimits) -> Self {
        Self {
            memory_mb: self.memory_mb.map(|_| limits.memory_mb),
            cpus: self.cpus.map(|_| limits.cpus),
            command_timeout_seconds: self
                .command_timeout_seconds
                .map(|_| limits.command_timeout_seconds),
            total_seconds: self.total_seconds.map(|_| limits.total_seconds),
            disk_mb: self.disk_mb.map(|_| limits.disk_mb),
            jobs_at_once: self.jobs_at_once.map(|_| limits.jobs_at_once),
        }
    }

    pub fn put_into(&self, limits: &mut SharedRunLimits) {
        let set = |to: &mut u32, value: Option<u32>| *to = value.unwrap_or(*to);
        set(&mut limits.memory_mb, self.memory_mb);
        set(&mut limits.cpus, self.cpus);
        set(
            &mut limits.command_timeout_seconds,
            self.command_timeout_seconds,
        );
        set(&mut limits.total_seconds, self.total_seconds);
        set(&mut limits.disk_mb, self.disk_mb);
        set(&mut limits.jobs_at_once, self.jobs_at_once);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ContainerChangeKind {
    Limits,
    /// Prepare the cache again.
    WarmCache,
    /// Look at the Project again and set it up, with that setup's own button.
    SetUp,
    /// Let the server give the engine this much memory.
    ResizeEngine,
}

/// What a proposal of the agent holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContainerChange {
    pub project_id: String,
    pub kind: ContainerChangeKind,
    /// Exactly for limits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<ContainerRunLimits>,
    /// What the server's limits were when it was made. A proposal from when
    /// each Project had its own has none, and can no longer be applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits_before: Option<SharedRunLimits>,
    /// What it was made against. Applying it needs exactly this still.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<ProjectRunEnvironment>,
    /// Exactly for the engine: what it is to have, and what it was set to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_memory_mb: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_memory_before_mb: Option<u32>,
}
