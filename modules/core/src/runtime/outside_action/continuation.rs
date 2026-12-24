//! An agent action that goes on with the conversation in which its own agent
//! looked at a step, its own or an earlier one.
//!
//! The run begins with a copy: the conversation itself never changes, so
//! several actions can go on with it, at once and again, and none sees what
//! another did. Where it cannot, the run starts fresh and says why. That is
//! decided only before its process exists; one that started and ended without
//! a report is unclear like every other and is never started over by itself.

use termloop_domain::{
    PlaybookActionRun, PlaybookAgentAction, PlaybookEvaluationOutcome, PlaybookStepAction,
    PlaybookStepAnswer, PlaybookStepConversation, ResumeProvider,
};
use termloop_invocation::EarlierWork;

use crate::CoreRuntime;
use crate::runtime::playbook_evaluation::unchanged::hashed;
use crate::session_launch::AgentLaunchPlan;

const NOT_ANSWERED_BY_IT: &str =
    "Started fresh: this agent did not answer the step it was to continue from.";
const OTHER_INSTRUCTIONS: &str =
    "Started fresh: the agent's instructions changed since it answered that step.";
const OTHER_ACCOUNT: &str =
    "Started fresh: the agent answered that step with another provider account.";
const CONVERSATION_GONE: &str =
    "Started fresh: the provider no longer has the conversation from that step.";

impl CoreRuntime {
    /// Notes the conversation a check of a Team agent begins.
    pub(crate) fn note_step_conversation(&mut self, plan: &AgentLaunchPlan, check_id: &str) {
        let conversation = self.began_step_conversation(plan, check_id);
        if let Some(evaluation) = self.playbook_evaluation.evaluations.get_mut(check_id) {
            evaluation.conversation = conversation;
        }
    }

    fn began_step_conversation(
        &self,
        plan: &AgentLaunchPlan,
        check_id: &str,
    ) -> Option<PlaybookStepConversation> {
        let evaluation = self.playbook_evaluation.evaluations.get(check_id)?;
        let project_id = &evaluation.capability.project_id;
        let agent =
            self.team_agent(self.assigned_team_agent_id(project_id, &evaluation.assignment))?;
        let (resume_ref, account_id) = plan
            .began_conversation()
            .filter(|(known, _)| known.provider == ResumeProvider::Claude)?;
        let milestone_id = evaluation.assignment["step"]["milestoneId"].as_str()?;
        Some(PlaybookStepConversation {
            project_id: project_id.clone(),
            task_id: evaluation.task_id.clone(),
            milestone_id: milestone_id.to_owned(),
            entry: self.step_entry(project_id, &evaluation.task_id, milestone_id),
            head_commit: self
                .claimed_step_head_oid(&evaluation.capability)
                .or_else(|| {
                    self.pull_request_task_head_oid(&evaluation.task_id)
                        .map(str::to_owned)
                })
                .filter(|head| termloop_domain::valid_commit_oid(head)),
            // Both known once it ends.
            answer: PlaybookStepAnswer::No,
            finished_at_epoch_ms: 0,
            resume_ref,
            account_id,
            instructions: hashed(&agent.instructions),
            team_agent_id: agent.id,
        })
    }

    /// Keeps it once the check recorded its answer. Without it a later action
    /// starts fresh, so a failure here is no failure of the check.
    pub(crate) fn keep_step_conversation(&mut self, check_id: &str) {
        let Some(evaluation) = self.playbook_evaluation.evaluations.get_mut(check_id) else {
            return;
        };
        let session_id = evaluation.session_id.clone();
        let Some(mut known) = evaluation.conversation.take() else {
            return;
        };
        let Some(record) = self
            .store
            .playbook_evaluations()
            .iter()
            .find(|record| record.id == check_id)
        else {
            return;
        };
        let Some(finished_at) = record.finished_at_epoch_ms else {
            return;
        };
        known.finished_at_epoch_ms = finished_at;
        known.answer = match record.outcome {
            PlaybookEvaluationOutcome::Passed => PlaybookStepAnswer::Yes,
            PlaybookEvaluationOutcome::Blocked => PlaybookStepAnswer::No,
            // "Not yet" is no answer to go on from.
            _ => return,
        };
        // The provider may have gone on under another reference.
        if let Some(current) = self
            .store
            .sessions()
            .iter()
            .find(|session| session.id == session_id)
            .and_then(|session| session.resume_ref.clone())
        {
            known.resume_ref = current;
        }
        let _ = self
            .store
            .keep_playbook_step_conversation(&self.write_authority, known);
    }

    fn continuing_action(&self, run: &PlaybookActionRun) -> Option<(&PlaybookAgentAction, &str)> {
        match self.action_subject(run).ok()?.action {
            PlaybookStepAction::Agent(action) => Some((action, action.continues_step.as_deref()?)),
            _ => None,
        }
    }

    /// The conversation `run` goes on with, or why it starts fresh. `None`
    /// for an action that always does.
    pub(super) fn conversation_for(
        &self,
        run: &PlaybookActionRun,
    ) -> Option<Result<&PlaybookStepConversation, &'static str>> {
        let (action, step_id) = self.continuing_action(run)?;
        let known = self
            .store
            .playbook_step_conversations()
            .iter()
            .find(|known| {
                known.project_id == run.project_id
                    && known.task_id == run.task_id
                    && known.milestone_id == step_id
                    && Some(&known.team_agent_id) == action.team_agent_id.as_ref()
            });
        // Of its own step only the very answer it follows.
        let known = known.filter(|known| {
            step_id != run.milestone_id
                || (run.answered_by_agent
                    && known.entry == run.entry
                    && known.answer == run.answer
                    && known.head_commit.as_ref() == Some(&run.head_commit))
        });
        let Some(known) = known else {
            return Some(Err(NOT_ANSWERED_BY_IT));
        };
        let same_instructions = self
            .team_agent(Some(&known.team_agent_id))
            .is_some_and(|agent| hashed(&agent.instructions) == known.instructions);
        Some(if same_instructions {
            Ok(known)
        } else {
            Err(OTHER_INSTRUCTIONS)
        })
    }

    /// The process that answered may still write the conversation. It is on
    /// its way out: nothing holds its Session.
    pub(super) fn waits_for_its_conversation(&self, run: &PlaybookActionRun) -> bool {
        let Some(Ok(known)) = self.conversation_for(run) else {
            return false;
        };
        self.store.sessions().iter().any(|session| {
            session.lifecycle_state == "running"
                && session.resume_ref.as_ref() == Some(&known.resume_ref)
        })
    }

    /// Whether a waiting action waits only for that process to end.
    pub fn waits_for_an_ending_evaluator(&self) -> bool {
        self.store.playbook_action_runs().iter().any(|run| {
            run.kind == termloop_domain::PlaybookStepActionKind::Agent
                && run.state == termloop_domain::PlaybookActionState::Waiting
                && self.waits_for_its_conversation(run)
        })
    }

    /// Lets the planned run go on with its conversation, or notes why not.
    pub(super) fn continue_outside_action(
        &mut self,
        run: &PlaybookActionRun,
        plan: &mut AgentLaunchPlan,
    ) {
        let note = match self.conversation_for(run) {
            None => return,
            Some(Err(note)) => note,
            Some(Ok(known)) => {
                let earlier = EarlierWork {
                    step: self.step_title(&run.project_id, &known.milestone_id),
                    answer: match known.answer {
                        PlaybookStepAnswer::Yes => "yes",
                        PlaybookStepAnswer::No => "no",
                    },
                    commit: known.head_commit.clone(),
                };
                if plan.continue_step_conversation(known, earlier) {
                    return;
                }
                OTHER_ACCOUNT
            }
        };
        self.note_fresh_start(&run.id, note);
    }

    fn step_title(&self, project_id: &str, step_id: &str) -> String {
        self.store
            .playbook_for_project(project_id)
            .and_then(|playbook| playbook.milestones.iter().find(|step| step.id == step_id))
            .map(|step| step.title.clone())
            .unwrap_or_default()
    }

    /// The launch let the conversation go before anything started.
    pub fn note_lost_step_conversation(&mut self, run_id: &str) {
        self.note_fresh_start(run_id, CONVERSATION_GONE);
    }

    fn note_fresh_start(&mut self, run_id: &str, note: &str) {
        if let Some(mut run) = self.running_action(run_id) {
            run.note = Some(note.to_owned());
            self.keep_action_run(run);
        }
    }
}
