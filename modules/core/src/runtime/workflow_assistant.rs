//! The workflow assistant: an admin says what should change in a Project's
//! workflow, and an agent answers, one message at a time.
//!
//! Its agent runs once per message, unattended and read-only, in the
//! Project's own checkout. It reads that repository, whose content anyone may
//! have written, so it has no way to change anything: it answers, and may
//! hand over one proposal. The daemon checks the proposal by applying it and
//! taking that back (`proposal.rs`); only an admin's own request applies it
//! for good.
//!
//! The conversation is in the store. Which run answers it is in memory: no
//! run outlives the daemon, so after a restart its message has failed. The
//! next run goes on with the provider's own conversation (`continuation.rs`).

use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use serde_json::{Value, json};
use termloop_domain::{
    AgentLaunchSelection, CONTAINER_ASSISTANT_CONVERSATION_ID, PlaybookDecisionActor,
    WORKFLOW_ASSISTANT_CORRECTIONS_MAX, WORKFLOW_ASSISTANT_REPLY_MAX_BYTES,
    WORKFLOW_ASSISTANT_REQUEST_MAX_BYTES, WORKFLOW_ASSISTANT_RUNNING_MAX, WorkflowAssistantAuthor,
    WorkflowAssistantConversation, WorkflowAssistantFailure, WorkflowAssistantMessage,
    WorkflowAssistantSubject, WorkflowAssistantSubjectKind, WorkflowAssistantTurn,
    WorkflowAssistantTurnState, WorkflowProposal, WorkflowProposalBase, WorkflowProposalState,
    valid_workflow_assistant_text,
};

use crate::runtime::playbook_evaluation::unattended::EVALUATOR_START_BOUND_MS;
use crate::runtime::playbook_fixer::submission::one_line;
use crate::session_launch::{AgentLaunchPlan, AgentMcpRole};
use crate::{CommittedStewardChange, CoreError, CoreRuntime, required_string, store_error};

mod change_path;
pub(crate) mod container;
mod continuation;
mod proposal;
#[cfg(test)]
mod tests;

/// How long one answer may take.
const TURN_BOUND_MS: u64 = 10 * 60 * 1_000;
/// Read-only: the selection every unattended run has.
const READ_PERMISSION: &str = "plan";
const DETAIL_MAX_BYTES: usize = 1_000;

const BUSY: &str = "busy";
const AGENT_UNAVAILABLE: &str = "agentUnavailable";
const NOT_RUNNING: &str = "notRunning";
const NOT_OPEN: &str = "notOpen";
const MOVED_ON: &str = "movedOn";
const INVALID: &str = "invalid";

#[derive(Default)]
pub(crate) struct WorkflowAssistantRuntime {
    /// By turn.
    runs: HashMap<String, AssistantRun>,
    /// Turns whose Project's changes are being counted.
    counts: HashSet<String>,
    /// A proposal is being tried and will be taken back.
    trying: bool,
}

struct AssistantRun {
    project_id: String,
    session_id: String,
    runtime_epoch: u64,
    launched_at_epoch_ms: u64,
    /// It showed a sign of work.
    started: bool,
    exit_code: Option<u32>,
    /// What everything stood at when the agent last read it.
    read_at: Option<WorkflowProposalBase>,
    /// It goes on with the conversation of an earlier run.
    continues: bool,
}

impl WorkflowAssistantRuntime {
    /// Each run with its agent's Session.
    pub(crate) fn sessions(&self) -> impl Iterator<Item = (&str, &str)> {
        self.runs
            .iter()
            .map(|(run_id, run)| (run_id.as_str(), run.session_id.as_str()))
    }

    pub(crate) fn has_session(&self, session_id: &str) -> bool {
        self.runs.values().any(|run| run.session_id == session_id)
    }

    pub(crate) fn is_trying(&self) -> bool {
        self.trying
    }
}

/// What the server has to tell others after a proposal was applied.
#[derive(Default)]
pub struct WorkflowAssistantEffects {
    pub steward_change: Option<CommittedStewardChange>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SendParams {
    project_id: String,
    text: String,
    #[serde(default)]
    subject: Option<SubjectParams>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SubjectParams {
    kind: WorkflowAssistantSubjectKind,
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProposalParams {
    project_id: String,
    proposal_id: String,
}

impl CoreRuntime {
    pub(crate) fn get_workflow_assistant(&self, params: Value) -> Result<Value, CoreError> {
        let project_id = required_string(&params, "projectId")?;
        if !self.project_exists(&project_id) {
            return Err(CoreError::NotFound);
        }
        Ok(json!({ "assistant": self.workflow_assistant_value(&project_id) }))
    }

    /// Records an admin's message. Its answer starts with the server's next
    /// pass.
    pub fn send_to_workflow_assistant(
        &mut self,
        params: Value,
        actor: PlaybookDecisionActor,
        now: u64,
    ) -> Result<Value, CoreError> {
        let params: SendParams = serde_json::from_value(params)
            .map_err(|_| CoreError::InvalidParams("message".into()))?;
        let text = params.text.replace("\r\n", "\n").trim().to_owned();
        if !valid_workflow_assistant_text(&text, WORKFLOW_ASSISTANT_REQUEST_MAX_BYTES) {
            return Err(CoreError::InvalidParams("text".into()));
        }
        let project_id = params.project_id;
        let conversation = self.assistant_conversation(&project_id)?;
        if conversation.is_busy() {
            return Ok(self.assistant_refusal(&project_id, BUSY, None));
        }
        if self.workflow_assistant_agent(&project_id).is_none() {
            return Ok(self.assistant_refusal(&project_id, AGENT_UNAVAILABLE, None));
        }
        let subject = params
            .subject
            .map(|subject| self.assistant_subject(&project_id, subject))
            .transpose()?;
        self.ask_assistant(conversation, text, actor, subject, false, now)?;
        Ok(self.assistant_acceptance(&project_id))
    }

    fn ask_assistant(
        &mut self,
        mut conversation: WorkflowAssistantConversation,
        text: String,
        actor: PlaybookDecisionActor,
        subject: Option<WorkflowAssistantSubject>,
        counts_changes: bool,
        now: u64,
    ) -> Result<(), CoreError> {
        let message_id = termloop_platform::generate_opaque_id();
        conversation.say(WorkflowAssistantMessage {
            id: message_id.clone(),
            author: WorkflowAssistantAuthor::Admin { actor },
            text,
            sent_at_epoch_ms: now,
            subject,
            proposal_id: None,
        });
        conversation.turn = Some(WorkflowAssistantTurn {
            id: termloop_platform::generate_opaque_id(),
            message_id,
            state: WorkflowAssistantTurnState::Waiting,
            counts_changes,
            count_failure: None,
            ran_under_project_id: None,
            corrections: 0,
            started_at_epoch_ms: None,
            failure: None,
            detail: None,
        });
        self.keep_conversation(conversation)
    }

    /// Stops the answer that waits or works. Its Session is removed by the
    /// caller's next sweep.
    pub fn cancel_workflow_assistant(&mut self, params: Value) -> Result<Value, CoreError> {
        let project_id = required_string(&params, "projectId")?;
        let turn_id = required_string(&params, "turnId")?;
        let conversation = self.assistant_conversation(&project_id)?;
        if !conversation
            .turn
            .as_ref()
            .is_some_and(|turn| turn.id == turn_id && !turn.state.is_over())
        {
            return Ok(self.assistant_refusal(&project_id, NOT_RUNNING, None));
        }
        self.end_turn(&turn_id, &project_id, |turn| {
            turn.state = WorkflowAssistantTurnState::Cancelled;
        })?;
        Ok(self.assistant_acceptance(&project_id))
    }

    /// Forgets the conversation and its proposal. What was applied stays.
    pub fn clear_workflow_assistant(&mut self, params: Value) -> Result<Value, CoreError> {
        let project_id = required_string(&params, "projectId")?;
        let mut conversation = self.assistant_conversation(&project_id)?;
        if conversation.is_busy() {
            return Ok(self.assistant_refusal(&project_id, BUSY, None));
        }
        if conversation.revision > 0 {
            conversation.messages.clear();
            conversation.turn = None;
            conversation.proposal = None;
            conversation.continuation = None;
            self.keep_conversation(conversation)?;
        }
        Ok(self.assistant_acceptance(&project_id))
    }

    pub fn discard_workflow_proposal(&mut self, params: Value) -> Result<Value, CoreError> {
        let params: ProposalParams = serde_json::from_value(params)
            .map_err(|_| CoreError::InvalidParams("proposal".into()))?;
        let mut conversation = self.assistant_conversation(&params.project_id)?;
        match open_proposal(&mut conversation, &params.proposal_id) {
            Some(proposal) => proposal.state = WorkflowProposalState::Discarded,
            None => return Ok(self.assistant_refusal(&params.project_id, NOT_OPEN, None)),
        }
        self.keep_conversation(conversation)?;
        Ok(self.assistant_acceptance(&params.project_id))
    }

    /// The one way a proposal takes effect: an admin's own request. All of it
    /// is written together with the version that names it, or nothing is.
    pub fn apply_workflow_proposal(
        &mut self,
        params: Value,
        actor: PlaybookDecisionActor,
        now: u64,
    ) -> Result<(Value, WorkflowAssistantEffects), CoreError> {
        let params: ProposalParams = serde_json::from_value(params)
            .map_err(|_| CoreError::InvalidParams("proposal".into()))?;
        let project_id = params.project_id;
        let mut conversation = self.assistant_conversation(&project_id)?;
        let refused = |value: Value| Ok((value, WorkflowAssistantEffects::default()));
        // The agent may be replacing this proposal right now.
        if conversation.is_busy() {
            return refused(self.assistant_refusal(&project_id, BUSY, None));
        }
        let Some(proposal) = open_proposal(&mut conversation, &params.proposal_id) else {
            return refused(self.assistant_refusal(&project_id, NOT_OPEN, None));
        };
        if proposal.base != self.workflow_revisions(&project_id) {
            return refused(self.assistant_refusal(&project_id, MOVED_ON, None));
        }
        proposal.state = WorkflowProposalState::Applied {
            actor: actor.clone(),
        };
        let proposal = proposal.clone();
        let steward = self.capture_steward_change(&project_id);
        let transaction = self
            .store
            .begin_transaction(&self.write_authority)
            .map_err(store_error)?;
        let applied = self
            .apply_proposal_content(&project_id, &proposal, actor, now)
            .and_then(|()| self.keep_conversation(conversation));
        if let Err(error) = applied {
            self.store
                .roll_back_transaction(&self.write_authority, transaction);
            return refused(self.assistant_refusal(
                &project_id,
                INVALID,
                Some(&proposal::reason(&error)),
            ));
        }
        self.store
            .commit_transaction(&self.write_authority, transaction)
            .map_err(store_error)?;
        self.retry_evaluations_without_outside_tools();
        Ok((
            self.assistant_acceptance(&project_id),
            WorkflowAssistantEffects {
                steward_change: Some(self.committed_steward_change(steward)),
            },
        ))
    }

    /// Starts the answers whose turn it is. Returns their launches, each with
    /// its turn, and whether anything a client shows changed.
    pub fn plan_due_workflow_assistant(
        &mut self,
        now: u64,
    ) -> (Vec<(String, Box<AgentLaunchPlan>)>, bool) {
        let mut waiting = self
            .store
            .workflow_assistant_conversations()
            .iter()
            .filter_map(|conversation| {
                let turn = conversation.turn.as_ref().filter(|turn| {
                    turn.state == WorkflowAssistantTurnState::Waiting && !turn.counts_changes
                })?;
                if self.last_assistant_run_is_ending(conversation) {
                    return None;
                }
                let asked_at = conversation.messages.last()?.sent_at_epoch_ms;
                Some((asked_at, turn.id.clone(), conversation.project_id.clone()))
            })
            .collect::<Vec<_>>();
        waiting.sort();
        let mut plans = Vec::new();
        let mut changed = false;
        for (_, turn_id, project_id) in waiting {
            if self.workflow_assistant.runs.len() >= WORKFLOW_ASSISTANT_RUNNING_MAX {
                break;
            }
            changed = true;
            match self.start_assistant_turn(&turn_id, &project_id, now) {
                Ok(plan) => plans.push((turn_id, plan)),
                Err(failure) => self.fail_turn(&turn_id, &project_id, failure, None),
            }
        }
        (plans, changed)
    }

    fn start_assistant_turn(
        &mut self,
        turn_id: &str,
        project_id: &str,
        now: u64,
    ) -> Result<Box<AgentLaunchPlan>, WorkflowAssistantFailure> {
        let (agent_id, selection) = self
            .workflow_assistant_agent(project_id)
            .ok_or(WorkflowAssistantFailure::AgentUnavailable)?;
        let could_not_start = WorkflowAssistantFailure::AgentCouldNotStart;
        let host = is_servers(project_id)
            .then(|| self.container_assistant_project())
            .flatten();
        let mut plan = match &host {
            Some(host) => {
                self.note_container_help(host, turn_id, &agent_id, &selection);
                self.plan_container_assistant(turn_id, host, selection)
            }
            None => self.plan_workflow_assistant(turn_id, project_id, &agent_id, selection),
        }
        .ok()
        .flatten()
        .ok_or(could_not_start)?;
        let mut conversation = self
            .assistant_conversation(project_id)
            .map_err(|_| could_not_start)?;
        let continues = conversation
            .continuation
            .as_ref()
            .is_some_and(|known| plan.continue_assistant_conversation(known));
        conversation.continuation = plan.assistant_continuation();
        let turn = conversation.turn.as_mut().ok_or(could_not_start)?;
        turn.state = WorkflowAssistantTurnState::Working;
        turn.started_at_epoch_ms = Some(now);
        turn.ran_under_project_id = host;
        self.keep_conversation(conversation)
            .map_err(|_| could_not_start)?;
        let (session_id, runtime_epoch) = plan.session_identity();
        self.workflow_assistant.runs.insert(
            turn_id.to_owned(),
            AssistantRun {
                project_id: project_id.to_owned(),
                session_id,
                runtime_epoch,
                launched_at_epoch_ms: now,
                started: false,
                exit_code: None,
                read_at: None,
                continues,
            },
        );
        Ok(Box::new(plan))
    }

    pub(crate) fn workflow_assistant_may_start(
        &self,
        turn_id: &str,
        session_id: &str,
        runtime_epoch: u64,
    ) -> bool {
        self.workflow_assistant
            .runs
            .get(turn_id)
            .is_some_and(|run| run.session_id == session_id && run.runtime_epoch == runtime_epoch)
    }

    pub fn fail_workflow_assistant_launch(&mut self, turn_id: &str) {
        if let Some(run) = self.workflow_assistant.runs.get(turn_id) {
            let project_id = run.project_id.clone();
            self.end_unanswered_turn(
                turn_id,
                &project_id,
                WorkflowAssistantFailure::AgentCouldNotStart,
            );
        }
    }

    /// Ends every answer whose agent is gone or whose time is over. Returns
    /// whether any ended.
    pub fn end_finished_workflow_assistant(&mut self, now: u64) -> bool {
        let ended = self
            .workflow_assistant
            .runs
            .iter()
            .filter_map(|(turn_id, run)| {
                let exited = self.store.sessions().iter().any(|session| {
                    session.id == run.session_id
                        && (session.lifecycle_state != "running"
                            || session.runtime_epoch != run.runtime_epoch)
                });
                let failure = if exited && run.exit_code.is_some_and(|code| code != 0) {
                    WorkflowAssistantFailure::AgentStopped
                } else if exited {
                    WorkflowAssistantFailure::NoAnswer
                } else if !run.started && now >= run.start_bound() {
                    WorkflowAssistantFailure::SignInMissing
                } else if now >= run.deadline() {
                    WorkflowAssistantFailure::TimedOut
                } else if !self.may_talk_about(&run.project_id) {
                    WorkflowAssistantFailure::NoAnswer
                } else {
                    return None;
                };
                Some((turn_id.clone(), run.project_id.clone(), failure))
            })
            .collect::<Vec<_>>();
        let any = !ended.is_empty();
        for (turn_id, project_id, failure) in ended {
            self.end_unanswered_turn(&turn_id, &project_id, failure);
        }
        any
    }

    /// When the next running answer is due, for the server's scheduler.
    pub fn next_workflow_assistant_due_epoch_ms(&self) -> Option<u64> {
        self.workflow_assistant
            .runs
            .values()
            .map(|run| {
                if run.started {
                    run.deadline()
                } else {
                    run.start_bound()
                }
            })
            .chain(
                // Its process was told to end and is looked at again.
                self.waits_for_an_ending_assistant_run()
                    .then(|| termloop_platform::current_epoch_ms() + 1_000),
            )
            .min()
    }

    pub(crate) fn observe_workflow_assistant_turn(
        &mut self,
        session_id: &str,
        runtime_epoch: u64,
        state: termloop_agents::AgentState,
    ) {
        if !crate::turn_is_running(state) {
            return;
        }
        for run in self.workflow_assistant.runs.values_mut() {
            run.started |= run.session_id == session_id && run.runtime_epoch == runtime_epoch;
        }
    }

    pub(crate) fn note_workflow_assistant_exit(
        &mut self,
        session_id: &str,
        runtime_epoch: u64,
        exit_code: u32,
    ) {
        for run in self.workflow_assistant.runs.values_mut() {
            if run.session_id == session_id && run.runtime_epoch == runtime_epoch {
                run.exit_code = Some(exit_code);
            }
        }
    }

    /// What the caller's own turn is to answer. The token decides which turn
    /// it is; nothing the caller says is looked at.
    pub fn read_workflow_assistant(&mut self, token: &str) -> Result<Value, CoreError> {
        let (turn_id, project_id) = self.authenticated_assistant_turn(token)?;
        if is_servers(&project_id) {
            return Err(CoreError::CapabilityDenied);
        }
        let value = self.assistant_reading(&project_id)?;
        let read_at = self.workflow_revisions(&project_id);
        if let Some(run) = self.workflow_assistant.runs.get_mut(&turn_id) {
            run.started = true;
            run.read_at = Some(read_at);
        }
        Ok(value)
    }

    /// Takes the answer of the caller's own turn, with or without a proposal.
    /// A proposal that breaks a rule is not kept: the agent gets the reason
    /// and a few more tries.
    pub fn answer_workflow_assistant(
        &mut self,
        token: &str,
        answer: Value,
        now: u64,
    ) -> Result<Value, CoreError> {
        let (turn_id, project_id) = self.authenticated_assistant_turn(token)?;
        let checked = self.checked_answer(&turn_id, &project_id, answer);
        let (reply, proposal) = match checked {
            Ok(checked) => checked,
            Err(reason) => return self.refuse_answer(&turn_id, &project_id, &reason),
        };
        let mut conversation = self.assistant_conversation(&project_id)?;
        let proposal_id = proposal.as_ref().map(|proposal| proposal.id.clone());
        if proposal.is_some() {
            conversation.proposal = proposal;
        }
        conversation.say(WorkflowAssistantMessage {
            id: termloop_platform::generate_opaque_id(),
            author: WorkflowAssistantAuthor::Assistant,
            text: reply,
            sent_at_epoch_ms: now,
            subject: None,
            proposal_id,
        });
        if let Some(turn) = &mut conversation.turn {
            turn.state = WorkflowAssistantTurnState::Answered;
        }
        self.follow_assistant_conversation(&turn_id, &mut conversation);
        self.keep_conversation(conversation)?;
        self.let_go_of_assistant_run(&turn_id);
        Ok(json!({ "status": "delivered", "correctionsLeft": 0 }))
    }

    /// The answer in plain text and its proposal, complete and applicable, or
    /// what is wrong with them in words for the agent.
    fn checked_answer(
        &mut self,
        turn_id: &str,
        project_id: &str,
        answer: Value,
    ) -> Result<(String, Option<WorkflowProposal>), String> {
        if is_servers(project_id) {
            return self.checked_container_answer(answer);
        }
        let answer: proposal::AnswerDraft =
            serde_json::from_value(answer).map_err(|error| error.to_string())?;
        let reply = plain_reply(&answer.reply)?;
        let Some(draft) = answer.proposal else {
            return Ok((reply, None));
        };
        let base = self.workflow_revisions(project_id);
        let read_at = self
            .workflow_assistant
            .runs
            .get(turn_id)
            .and_then(|run| run.read_at);
        if read_at != Some(base) {
            return Err(
                "the workflow, the Jobs, the Team agents, or the request flow changed since you read them, or you never did: call workflow_assistant_read, then answer from what it says now".into(),
            );
        }
        let title = one_line(
            draft.title.trim(),
            termloop_domain::WORKFLOW_PROPOSAL_TITLE_MAX_CHARS,
        );
        let content = self.checked_proposal(project_id, draft)?;
        let request = self.answered_message(project_id)?;
        Ok((
            reply,
            Some(WorkflowProposal {
                id: termloop_platform::generate_opaque_id(),
                title,
                request,
                base,
                state: WorkflowProposalState::Open,
                content,
            }),
        ))
    }

    /// The admin's message the newest turn is to answer.
    fn answered_message(&self, project_id: &str) -> Result<String, String> {
        self.store
            .workflow_assistant_conversation(project_id)
            .and_then(|conversation| {
                let turn = conversation.turn.as_ref()?;
                conversation
                    .messages
                    .iter()
                    .find(|message| message.id == turn.message_id)
            })
            .map(|message| message.text.clone())
            .ok_or_else(|| "the admin's message is gone".into())
    }

    fn refuse_answer(
        &mut self,
        turn_id: &str,
        project_id: &str,
        reason: &str,
    ) -> Result<Value, CoreError> {
        let reason = one_line(reason, DETAIL_MAX_BYTES);
        let mut conversation = self.assistant_conversation(project_id)?;
        let turn = conversation
            .turn
            .as_mut()
            .ok_or(CoreError::CapabilityDenied)?;
        if turn.corrections >= WORKFLOW_ASSISTANT_CORRECTIONS_MAX {
            self.fail_turn(
                turn_id,
                project_id,
                WorkflowAssistantFailure::ProposalInvalid,
                Some(reason.clone()),
            );
            return Ok(json!({ "status": "refused", "reason": reason, "correctionsLeft": 0 }));
        }
        turn.corrections += 1;
        let left = WORKFLOW_ASSISTANT_CORRECTIONS_MAX + 1 - turn.corrections;
        self.keep_conversation(conversation)?;
        Ok(json!({ "status": "refused", "reason": reason, "correctionsLeft": left }))
    }

    /// The turn and Project of this token's own live Session.
    fn authenticated_assistant_turn(&self, token: &str) -> Result<(String, String), CoreError> {
        let principal = self.mcp_authorizer.authenticate(token)?;
        let (AgentMcpRole::WorkflowAssistant { turn_id }
        | AgentMcpRole::ContainerAssistant { turn_id }) = principal.role()
        else {
            return Err(CoreError::CapabilityDenied);
        };
        self.workflow_assistant
            .runs
            .get(turn_id)
            .filter(|run| {
                run.session_id == principal.session_id()
                    && run.runtime_epoch == principal.runtime_epoch()
                    && self.store.sessions().iter().any(|session| {
                        session.id == run.session_id
                            && session.runtime_epoch == run.runtime_epoch
                            && session.lifecycle_state == "running"
                    })
                    && self
                        .store
                        .workflow_assistant_conversation(&run.project_id)
                        .and_then(|conversation| conversation.turn.as_ref())
                        .is_some_and(|turn| {
                            turn.id == *turn_id && turn.state == WorkflowAssistantTurnState::Working
                        })
            })
            .map(|run| (turn_id.clone(), run.project_id.clone()))
            .ok_or(CoreError::CapabilityDenied)
    }

    /// The agent the Project already names for its own work, else the one the
    /// server's built-in reviewer runs on.
    fn workflow_assistant_agent(&self, project_id: &str) -> Option<(String, AgentLaunchSelection)> {
        if is_servers(project_id) {
            return self.container_assistant_agent();
        }
        self.unattended_evaluator_agent(project_id)
            .or_else(|| {
                self.launchable_team_agent(termloop_domain::TEAM_AGENT_PR_REVIEWER_ID)
                    .ok()
                    .map(|(agent, selection)| (agent.provider, selection))
            })
            .map(|(agent_id, selection)| {
                (
                    agent_id,
                    AgentLaunchSelection {
                        permission: READ_PERMISSION.into(),
                        ..selection
                    },
                )
            })
    }

    fn assistant_conversation(
        &self,
        project_id: &str,
    ) -> Result<WorkflowAssistantConversation, CoreError> {
        if !self.may_talk_about(project_id) {
            return Err(CoreError::NotFound);
        }
        Ok(self
            .store
            .workflow_assistant_conversation(project_id)
            .cloned()
            .unwrap_or_else(|| WorkflowAssistantConversation::new(project_id.to_owned())))
    }

    fn may_talk_about(&self, project_id: &str) -> bool {
        is_servers(project_id) || self.project_exists(project_id)
    }

    fn keep_conversation(
        &mut self,
        conversation: WorkflowAssistantConversation,
    ) -> Result<(), CoreError> {
        self.store
            .advance_workflow_assistant_conversation(&self.write_authority, conversation)
            .map_err(store_error)
    }

    fn fail_turn(
        &mut self,
        turn_id: &str,
        project_id: &str,
        failure: WorkflowAssistantFailure,
        detail: Option<String>,
    ) {
        // Its Project may be gone, and the conversation with it.
        let _ = self.end_turn(turn_id, project_id, |turn| {
            turn.state = WorkflowAssistantTurnState::Failed;
            turn.failure = Some(failure);
            turn.detail = detail;
        });
    }

    fn end_turn(
        &mut self,
        turn_id: &str,
        project_id: &str,
        end: impl FnOnce(&mut WorkflowAssistantTurn),
    ) -> Result<(), CoreError> {
        self.let_go_of_assistant_run(turn_id);
        let mut conversation = self.assistant_conversation(project_id)?;
        match conversation
            .turn
            .as_mut()
            .filter(|turn| turn.id == turn_id && !turn.state.is_over())
        {
            Some(turn) => end(turn),
            None => return Ok(()),
        }
        self.keep_conversation(conversation)
    }

    /// Its Session is then swept like an evaluator's.
    fn let_go_of_assistant_run(&mut self, turn_id: &str) {
        if let Some(run) = self.workflow_assistant.runs.remove(turn_id) {
            self.mcp_authorizer.remove(&run.session_id);
            self.pending_agent_forks.remove(&run.session_id);
        }
    }

    fn assistant_acceptance(&self, project_id: &str) -> Value {
        json!({ "accepted": true, "assistant": self.workflow_assistant_value(project_id) })
    }

    fn assistant_refusal(&self, project_id: &str, refusal: &str, detail: Option<&str>) -> Value {
        let mut value = json!({
            "accepted": false,
            "refusal": refusal,
            "assistant": self.workflow_assistant_value(project_id),
        });
        if let Some(detail) = detail {
            value["detail"] = json!(detail);
        }
        value
    }

    fn workflow_assistant_value(&self, project_id: &str) -> Value {
        if is_servers(project_id) {
            return self.container_assistant_value();
        }
        let mut value = json!({ "projectId": project_id, "messages": [] });
        self.add_change_path_facts(project_id, &mut value);
        let Some(conversation) = self.store.workflow_assistant_conversation(project_id) else {
            return value;
        };
        value["messages"] = messages_value(conversation);
        if let Some(turn) = &conversation.turn {
            value["turn"] = self.turn_value(turn);
        }
        if let Some(proposal) = &conversation.proposal {
            value["proposal"] = self.proposal_value(project_id, proposal);
        }
        value
    }

    fn turn_value(&self, turn: &WorkflowAssistantTurn) -> Value {
        let mut row = json!(turn);
        if let Some(fields) = row.as_object_mut() {
            fields.remove("corrections");
            fields.remove("ranUnderProjectId");
        }
        if turn.counts_changes && turn.state == WorkflowAssistantTurnState::Waiting {
            row["waitReason"] = json!("countingChanges");
        } else if turn.state == WorkflowAssistantTurnState::Waiting
            && self.workflow_assistant.runs.len() >= WORKFLOW_ASSISTANT_RUNNING_MAX
        {
            row["waitReason"] = json!("serverLimit");
        }
        row
    }

    fn assistant_subject(
        &self,
        project_id: &str,
        subject: SubjectParams,
    ) -> Result<WorkflowAssistantSubject, CoreError> {
        let name = match subject.kind {
            WorkflowAssistantSubjectKind::Step => self
                .store
                .playbook_for_project(project_id)
                .and_then(|playbook| {
                    playbook
                        .milestones
                        .iter()
                        .find(|milestone| milestone.id == subject.id)
                })
                .map(|milestone| milestone.title.clone())
                // A step only the open proposal has is one people see too.
                .or_else(|| self.proposed_step_title(project_id, &subject.id)),
            WorkflowAssistantSubjectKind::TeamAgent => self
                .effective_team_agents()
                .into_iter()
                .find(|agent| agent.id == subject.id)
                .map(|agent| agent.name),
            WorkflowAssistantSubjectKind::Job => self
                .playbook_jobs(project_id)
                .into_iter()
                .find(|job| job.id == subject.id)
                .map(|job| job.name),
        }
        .ok_or(CoreError::NotFound)?;
        Ok(WorkflowAssistantSubject {
            kind: subject.kind,
            id: subject.id,
            name,
        })
    }
}

/// The conversation that belongs to the server and to no Project.
fn is_servers(project_id: &str) -> bool {
    project_id == CONTAINER_ASSISTANT_CONVERSATION_ID
}

/// What the agent wrote, as plain text.
fn plain_reply(reply: &str) -> Result<String, String> {
    let reply = reply
        .replace("\r\n", "\n")
        .chars()
        .filter(|character| !character.is_control() || matches!(character, '\n' | '\t'))
        .collect::<String>()
        .trim()
        .to_owned();
    if !valid_workflow_assistant_text(&reply, WORKFLOW_ASSISTANT_REPLY_MAX_BYTES) {
        return Err(format!(
            "reply: write 1 to {WORKFLOW_ASSISTANT_REPLY_MAX_BYTES} bytes of plain text"
        ));
    }
    Ok(reply)
}

fn messages_value(conversation: &WorkflowAssistantConversation) -> Value {
    conversation
        .messages
        .iter()
        .map(|message| {
            let mut row = json!({
                "id": message.id,
                "text": message.text,
                "sentAtEpochMs": message.sent_at_epoch_ms,
            });
            match &message.author {
                WorkflowAssistantAuthor::Admin { actor } => {
                    row["author"] = json!("admin");
                    row["actor"] = json!(actor);
                }
                WorkflowAssistantAuthor::Assistant => row["author"] = json!("assistant"),
            }
            if let Some(subject) = &message.subject {
                row["subject"] = json!(subject);
            }
            if let Some(id) = &message.proposal_id {
                row["proposalId"] = json!(id);
            }
            row
        })
        .collect()
}

impl AssistantRun {
    fn start_bound(&self) -> u64 {
        self.launched_at_epoch_ms
            .saturating_add(EVALUATOR_START_BOUND_MS)
    }

    fn deadline(&self) -> u64 {
        self.launched_at_epoch_ms.saturating_add(TURN_BOUND_MS)
    }
}

fn open_proposal<'a>(
    conversation: &'a mut WorkflowAssistantConversation,
    id: &str,
) -> Option<&'a mut WorkflowProposal> {
    conversation
        .proposal
        .as_mut()
        .filter(|proposal| proposal.id == id && proposal.state == WorkflowProposalState::Open)
}
