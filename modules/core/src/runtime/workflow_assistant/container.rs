//! The server's own conversation: an admin asks about the container engine,
//! and an agent answers from what the server measured and kept. It uses the
//! workflow assistant's conversation, turns, and limits; what differs is what
//! its agent reads and what it may propose.

use serde::Deserialize;
use serde_json::{Value, json};
use termloop_domain::{
    AgentLaunchSelection, AgentRunNote, CONTAINER_ASSISTANT_CONVERSATION_ID, ContainerChange,
    ContainerChangeKind, ContainerRunLimits, PlaybookDecisionActor, TEAM_AGENT_PR_REVIEWER_ID,
    TEAM_AGENT_PRODUCT_OWNER_ID, WORKFLOW_PROPOSAL_TITLE_MAX_CHARS, WorkflowAssistantAuthor,
    WorkflowProposal, WorkflowProposalBase, WorkflowProposalState,
};

use super::{BUSY, INVALID, MOVED_ON, NOT_OPEN, READ_PERMISSION, messages_value, open_proposal};
use crate::container_engine::for_agent::ContainerFacts;
use crate::container_engine::resize::{ResizeRange, ResizeRefusal};
use crate::runtime::playbook_evaluation::cache_warm_up::CacheWarmUpPlan;
use crate::runtime::playbook_fixer::submission::one_line;
use crate::session_launch::workflow_assistant::{
    CONTAINER_ASSISTANT_NAME, CONTAINER_ASSISTANT_PROVIDER,
};
use crate::{CoreError, CoreRuntime, store_error};

mod limit_reached;

const CONVERSATION: &str = CONTAINER_ASSISTANT_CONVERSATION_ID;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AnswerDraft {
    reply: String,
    #[serde(default)]
    proposal: Option<ProposalDraft>,
}

/// Nothing but these can be proposed: a field for anything else is refused.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProposalDraft {
    title: String,
    project_id: String,
    kind: ContainerChangeKind,
    #[serde(default)]
    limits: Option<ContainerRunLimits>,
    #[serde(default)]
    engine_memory_mb: Option<u32>,
}

fn change_of(proposal: &WorkflowProposal) -> Option<ContainerChange> {
    serde_json::from_str(&proposal.content).ok()
}

impl CoreRuntime {
    pub fn get_container_assistant(&self) -> Value {
        json!({ "assistant": self.container_assistant_value() })
    }

    /// `containerAssistant.send`, `cancel`, `discard`, and `clear`: what the
    /// workflow assistant's do, for this conversation.
    pub fn change_container_assistant(
        &mut self,
        method: &str,
        mut params: Value,
        actor: PlaybookDecisionActor,
        now: u64,
    ) -> Result<Value, CoreError> {
        params["projectId"] = json!(CONVERSATION);
        match method {
            "containerAssistant.send" => self.send_to_workflow_assistant(params, actor, now),
            "containerAssistant.cancel" => self.cancel_workflow_assistant(params),
            "containerAssistant.discard" => self.discard_workflow_proposal(params),
            "containerAssistant.clear" => self.clear_workflow_assistant(params),
            _ => Err(CoreError::MethodNotFound),
        }
    }

    /// The one way a proposal takes effect: an admin's own request. A cache
    /// that is to be prepared is returned for the server to do it.
    pub fn apply_container_proposal(
        &mut self,
        proposal_id: &str,
        actor: PlaybookDecisionActor,
    ) -> Result<(Value, Option<CacheWarmUpPlan>), CoreError> {
        let mut conversation = self.assistant_conversation(CONVERSATION)?;
        let refused = |core: &Self, refusal, detail| {
            Ok((core.assistant_refusal(CONVERSATION, refusal, detail), None))
        };
        // The agent may be replacing this proposal right now.
        if conversation.is_busy() {
            return refused(self, BUSY, None);
        }
        let Some(proposal) = open_proposal(&mut conversation, proposal_id) else {
            return refused(self, NOT_OPEN, None);
        };
        let Some(change) = change_of(proposal) else {
            return refused(self, INVALID, None);
        };
        if self.has_moved_on(&change) {
            return refused(self, MOVED_ON, None);
        }
        proposal.state = WorkflowProposalState::Applied { actor };
        match change.kind {
            ContainerChangeKind::Limits => {
                let transaction = self
                    .store
                    .begin_transaction(&self.write_authority)
                    .map_err(store_error)?;
                let applied = self
                    .set_limits(&change)
                    .and_then(|()| self.keep_conversation(conversation));
                if let Err(error) = applied {
                    self.store
                        .roll_back_transaction(&self.write_authority, transaction);
                    let reason = super::proposal::reason(&error);
                    return refused(self, INVALID, Some(&reason));
                }
                self.store
                    .commit_transaction(&self.write_authority, transaction)
                    .map_err(store_error)?;
                Ok((self.assistant_acceptance(CONVERSATION), None))
            }
            ContainerChangeKind::WarmCache => {
                // Kept first: a warm-up that began always has its record.
                self.keep_conversation(conversation)?;
                let begun = self.begin_cache_warm_up(&json!({ "projectId": change.project_id }));
                match begun {
                    Ok(Ok(plan)) => Ok((self.assistant_acceptance(CONVERSATION), Some(plan))),
                    Ok(Err(reason)) => {
                        self.open_proposal_again()?;
                        refused(self, INVALID, Some(reason))
                    }
                    Err(error) => {
                        self.open_proposal_again()?;
                        Err(error)
                    }
                }
            }
            // The admin goes on with that setup's own proposal and button.
            ContainerChangeKind::SetUp => {
                self.keep_conversation(conversation)?;
                let mut answer = self.assistant_acceptance(CONVERSATION);
                answer["setUpProjectId"] = json!(change.project_id);
                Ok((answer, None))
            }
            // Already under way: see `engine_proposal`.
            ContainerChangeKind::ResizeEngine => {
                self.keep_conversation(conversation)?;
                Ok((self.assistant_acceptance(CONVERSATION), None))
            }
        }
    }

    /// The memory this proposal would give the engine, when it is one that can
    /// be applied. It is changed without the core lock, and only then
    /// `apply_container_proposal` marks it as applied.
    pub fn engine_proposal(&mut self, proposal_id: &str) -> Result<Option<u32>, CoreError> {
        let mut conversation = self.assistant_conversation(CONVERSATION)?;
        if conversation.is_busy() {
            return Ok(None);
        }
        Ok(open_proposal(&mut conversation, proposal_id)
            .and_then(|proposal| change_of(proposal))
            .filter(|change| !self.has_moved_on(change))
            .and_then(|change| change.engine_memory_mb))
    }

    /// The proposal stays open: the engine is not changed for this reason.
    pub fn refuse_engine_proposal(&self, refusal: &ResizeRefusal) -> Value {
        let Some(others) = refusal.other_containers() else {
            return self.assistant_refusal(CONVERSATION, INVALID, Some(refusal.code()));
        };
        let mut answer = self.assistant_refusal(CONVERSATION, refusal.code(), None);
        answer["otherContainers"] = others;
        answer
    }

    fn open_proposal_again(&mut self) -> Result<(), CoreError> {
        let mut conversation = self.assistant_conversation(CONVERSATION)?;
        if let Some(proposal) = &mut conversation.proposal {
            proposal.state = WorkflowProposalState::Open;
        }
        self.keep_conversation(conversation)
    }

    fn set_limits(&mut self, change: &ContainerChange) -> Result<(), CoreError> {
        let mut limits = change.limits_before.ok_or(CoreError::NotFound)?;
        change.limits.unwrap_or_default().put_into(&mut limits);
        self.save_run_limits(limits)
    }

    /// Whether what the proposal was made against is something else now.
    fn has_moved_on(&self, change: &ContainerChange) -> bool {
        if change.kind == ContainerChangeKind::Limits {
            return change.limits_before != Some(self.run_limits());
        }
        if change.kind == ContainerChangeKind::ResizeEngine {
            let range = self.engine_resize();
            return range.and_then(|range| range.current_mb) != change.engine_memory_before_mb;
        }
        !self.project_exists(&change.project_id)
            || self.saved_run_environment(&change.project_id) != change.environment.as_ref()
    }

    /// The Project whose Session answers: one that uses the engine, if any.
    pub(super) fn container_assistant_project(&self) -> Option<String> {
        let projects = self.store.projects();
        projects
            .iter()
            .find(|project| self.enabled_run_environment(&project.id).is_ok())
            .or_else(|| projects.first())
            .map(|project| project.id.clone())
    }

    /// The built-in agents' own choice of model, as long as it runs on the
    /// provider that needs no shell.
    pub(super) fn container_assistant_agent(&self) -> Option<(String, AgentLaunchSelection)> {
        self.container_assistant_project()?;
        [TEAM_AGENT_PRODUCT_OWNER_ID, TEAM_AGENT_PR_REVIEWER_ID]
            .into_iter()
            .filter_map(|id| self.launchable_team_agent(id).ok())
            .find(|(agent, _)| agent.provider == CONTAINER_ASSISTANT_PROVIDER)
            .map(|(agent, selection)| {
                let selection = AgentLaunchSelection {
                    permission: READ_PERMISSION.into(),
                    ..selection
                };
                (agent.provider, selection)
            })
    }

    pub(super) fn note_container_help(
        &mut self,
        project_id: &str,
        turn_id: &str,
        agent_id: &str,
        selection: &AgentLaunchSelection,
    ) {
        let note = AgentRunNote {
            agent_name: Some(CONTAINER_ASSISTANT_NAME.into()),
            provider: Some(agent_id.into()),
            model: Some(selection.model.clone()),
            ..AgentRunNote::default()
        };
        self.note_agent_run(project_id, turn_id, None, None, note);
    }

    pub(super) fn container_assistant_value(&self) -> Value {
        let Some(conversation) = self.store.workflow_assistant_conversation(CONVERSATION) else {
            return json!({ "messages": [] });
        };
        let mut value = json!({ "messages": messages_value(conversation) });
        if let Some(turn) = &conversation.turn {
            value["turn"] = self.turn_value(turn);
        }
        let proposal = conversation.proposal.as_ref();
        if let Some((proposal, change)) =
            proposal.and_then(|proposal| Some((proposal, change_of(proposal)?)))
        {
            value["proposal"] = self.container_proposal_value(proposal, &change);
        }
        value
    }

    fn container_proposal_value(
        &self,
        proposal: &WorkflowProposal,
        change: &ContainerChange,
    ) -> Value {
        let is_open = proposal.state == WorkflowProposalState::Open;
        let mut value = json!({
            "id": proposal.id,
            "title": proposal.title,
            "kind": change.kind,
            "projectId": change.project_id,
            "state": match proposal.state {
                WorkflowProposalState::Open => "open",
                WorkflowProposalState::Applied { .. } => "applied",
                WorkflowProposalState::Discarded => "discarded",
            },
            "stale": is_open && self.has_moved_on(change),
        });
        if let Some(limits) = change.limits {
            value["limits"] = json!(limits);
            if let Some(before) = &change.limits_before {
                value["before"] = json!(limits.now(before));
            }
        }
        if let Some(memory_mb) = change.engine_memory_mb {
            value["engineMemoryMb"] = json!(memory_mb);
            value["engineMemoryBeforeMb"] = json!(change.engine_memory_before_mb);
        }
        value
    }

    /// The answer of this conversation's agent, or what is wrong with it.
    pub(super) fn checked_container_answer(
        &self,
        answer: Value,
    ) -> Result<(String, Option<WorkflowProposal>), String> {
        let answer: AnswerDraft =
            serde_json::from_value(answer).map_err(|error| error.to_string())?;
        let reply = super::plain_reply(&answer.reply)?;
        let Some(draft) = answer.proposal else {
            return Ok((reply, None));
        };
        let title = one_line(draft.title.trim(), WORKFLOW_PROPOSAL_TITLE_MAX_CHARS);
        if title.is_empty() {
            return Err("proposal.title: say in a few words what it does".into());
        }
        let change = self.checked_change(draft)?;
        let content = serde_json::to_string(&change).map_err(|error| error.to_string())?;
        let proposal = WorkflowProposal {
            id: termloop_platform::generate_opaque_id(),
            title,
            request: self.answered_message(CONVERSATION)?,
            // What it was made against is in its content.
            base: WorkflowProposalBase {
                playbook_revision: 0,
                jobs_revision: 0,
                team_agents_revision: 0,
                request_flow_revision: 0,
            },
            state: WorkflowProposalState::Open,
            content,
        };
        Ok((reply, Some(proposal)))
    }

    fn checked_change(&self, draft: ProposalDraft) -> Result<ContainerChange, String> {
        let id = draft.project_id;
        if !self.project_exists(&id) {
            return Err("proposal.projectId: no Project has this id".into());
        }
        let is_for_engine = draft.kind == ContainerChangeKind::ResizeEngine;
        if is_for_engine != draft.engine_memory_mb.is_some() {
            return Err("proposal.engineMemoryMb: exactly for the kind resizeEngine".into());
        }
        if is_for_engine && draft.limits.is_none() {
            return self.checked_resize(id, draft.engine_memory_mb);
        }
        if let (ContainerChangeKind::Limits, Some(limits)) = (draft.kind, draft.limits) {
            return self.checked_limits(id, limits);
        }
        let environment = self.saved_run_environment(&id).cloned();
        match (draft.kind, &draft.limits, &environment) {
            (ContainerChangeKind::Limits, None, _) => {
                return Err("proposal.limits: name the numbers that change".into());
            }
            (_, Some(_), _) if draft.kind != ContainerChangeKind::Limits => {
                return Err("proposal.limits: only for the kind limits".into());
            }
            (ContainerChangeKind::WarmCache, None, environment)
                if !environment
                    .as_ref()
                    .is_some_and(|environment| environment.enabled && environment.has_cache()) =>
            {
                return Err("proposal: this Project has no cache that can be prepared".into());
            }
            _ => {}
        }
        Ok(ContainerChange {
            project_id: id,
            kind: draft.kind,
            limits: None,
            limits_before: None,
            environment,
            engine_memory_mb: None,
            engine_memory_before_mb: None,
        })
    }

    /// The server's numbers, for every Project's jobs.
    pub(super) fn checked_limits(
        &self,
        project_id: String,
        limits: ContainerRunLimits,
    ) -> Result<ContainerChange, String> {
        let before = self.run_limits();
        if limits.now(&before) == limits {
            return Err("proposal.limits: these numbers are what the server has now".into());
        }
        let mut wanted = before;
        limits.put_into(&mut wanted);
        if let Some(problem) = self.run_limits_problem(&wanted) {
            return Err(format!("proposal.limits: {problem}"));
        }
        Ok(ContainerChange {
            project_id,
            kind: ContainerChangeKind::Limits,
            limits: Some(limits),
            limits_before: Some(before),
            environment: None,
            engine_memory_mb: None,
            engine_memory_before_mb: None,
        })
    }

    fn checked_resize(
        &self,
        project_id: String,
        memory_mb: Option<u32>,
    ) -> Result<ContainerChange, String> {
        let range = self.engine_resize();
        let Some(range) = range.filter(ResizeRange::is_possible) else {
            return Err(
                "proposal: the engine cannot be changed from here; explain the steps".into(),
            );
        };
        if !memory_mb.is_some_and(|memory_mb| range.allows(memory_mb)) {
            return Err(
                "proposal.engineMemoryMb: more than resize.currentMb and at most resize.maximumMb, or resize.previousMb"
                    .into(),
            );
        }
        Ok(ContainerChange {
            project_id,
            kind: ContainerChangeKind::ResizeEngine,
            limits: None,
            limits_before: None,
            environment: None,
            engine_memory_mb: memory_mb,
            engine_memory_before_mb: range.current_mb,
        })
    }

    /// What the caller's own turn answers from, copied so that the rest can
    /// be read without the core lock. The token decides which turn it is.
    pub fn container_facts(&mut self, token: &str) -> Result<ContainerFacts, CoreError> {
        let (turn_id, conversation_id) = self.authenticated_assistant_turn(token)?;
        if !super::is_servers(&conversation_id) {
            return Err(CoreError::CapabilityDenied);
        }
        if let Some(run) = self.workflow_assistant.runs.get_mut(&turn_id) {
            run.started = true;
        }
        let projects = self
            .store
            .projects()
            .iter()
            .map(|project| {
                let mut row = json!({ "projectId": project.id, "name": project.name });
                match self.saved_run_environment(&project.id) {
                    Some(environment) => {
                        row["runEnvironment"] =
                            json!(self.shown_run_environment(environment.clone()));
                        row["cache"] = json!(self.run_cache_status(&project.id));
                    }
                    None => row["runEnvironment"] = Value::Null,
                }
                if let Some(set_up) = self.environment_set_up_status(&project.id) {
                    row["lastSetUp"] = set_up;
                }
                row
            })
            .collect();
        Ok(ContainerFacts {
            view: self.container_engine_view(),
            folders: self.work_folders(),
            projects,
            resize: Value::Null,
            limits: Value::Null,
            conversation: self.container_conversation_to_read(),
        })
    }

    fn container_conversation_to_read(&self) -> Value {
        let Some(conversation) = self.store.workflow_assistant_conversation(CONVERSATION) else {
            return json!({ "messages": [] });
        };
        let mut read = json!({
            "messages": conversation.messages.iter().map(|message| json!({
                "from": match message.author {
                    WorkflowAssistantAuthor::Admin { .. } => "admin",
                    WorkflowAssistantAuthor::Assistant => "you",
                },
                "text": message.text,
            })).collect::<Vec<_>>(),
        });
        if let Some(proposal) = &conversation.proposal
            && let Some(change) = change_of(proposal)
        {
            read["yourLastProposal"] = self.container_proposal_value(proposal, &change);
        }
        read
    }
}

#[cfg(test)]
mod tests;
