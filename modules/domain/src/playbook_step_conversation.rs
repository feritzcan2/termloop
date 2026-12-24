//! The provider's own conversation in which a Team agent looked at a step.
//!
//! An agent action can name such a step and go on from there, also days later
//! on another line. One is kept per Task, step, and agent, as long as the Task
//! is there. It is the daemon's alone: no client, log, or prompt ever names it.

use serde::{Deserialize, Serialize};

use crate::{
    PlaybookMilestone, PlaybookStepAction, PlaybookStepAnswer, ResumeRef, valid_commit_oid,
    valid_team_agent_id,
};

/// Kept per Project, the newest.
pub const PLAYBOOK_STEP_CONVERSATIONS_PER_PROJECT_MAX: usize = 1_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybookStepConversation {
    pub project_id: String,
    pub task_id: String,
    pub milestone_id: String,
    pub team_agent_id: String,
    /// How often exits had brought the Task into the step.
    pub entry: u32,
    /// Of the pull request, when it was known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_commit: Option<String>,
    pub answer: PlaybookStepAnswer,
    pub resume_ref: ResumeRef,
    /// The account it is kept in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    /// A hash of the instructions the agent had.
    pub instructions: u64,
    pub finished_at_epoch_ms: u64,
}

impl PlaybookStepConversation {
    pub fn is_valid(&self) -> bool {
        let id = |id: &str, max: usize| {
            !id.trim().is_empty() && id.len() <= max && !id.chars().any(char::is_control)
        };
        [&self.project_id, &self.task_id, &self.milestone_id]
            .into_iter()
            .all(|value| id(value, 256))
            && valid_team_agent_id(&self.team_agent_id)
            && self.head_commit.as_deref().is_none_or(valid_commit_oid)
            && self.resume_ref.validate()
            && self
                .account_id
                .as_deref()
                .is_none_or(|value| id(value, 128))
    }

    /// Whether both are what one agent last knew of one step for one Task.
    pub fn is_same_place(&self, other: &Self) -> bool {
        (&self.task_id, &self.milestone_id, &self.team_agent_id)
            == (&other.task_id, &other.milestone_id, &other.team_agent_id)
    }
}

/// Why an action of `milestones`, in the order a change walks them, cannot go
/// on with the step it names. Lines stand one after the other in that order,
/// so an earlier line's step is an earlier one here too.
pub fn playbook_continues_step_problem(milestones: &[PlaybookMilestone]) -> Option<String> {
    milestones.iter().enumerate().find_map(|(index, step)| {
        step.on_yes_actions
            .iter()
            .chain(&step.on_no_actions)
            .find_map(|action| {
                let PlaybookStepAction::Agent(action) = action else {
                    return None;
                };
                let id = action.continues_step.as_ref()?;
                let problem = match milestones.iter().position(|step| step.id == *id) {
                    None => "it continues from a step this workflow does not have".to_owned(),
                    Some(at) if at > index => format!(
                        "it continues from \"{}\", which comes later; only its own step or an earlier one is possible",
                        milestones[at].title
                    ),
                    Some(at)
                        if action.team_agent_id.is_none()
                            || milestones[at].team_agent_id != action.team_agent_id =>
                    {
                        format!(
                            "it continues from \"{}\", so it needs the Team agent that answers that step",
                            milestones[at].title
                        )
                    }
                    Some(_) => return None,
                };
                Some(format!(
                    "the agent action \"{}\" of step \"{}\" cannot be saved: {problem}",
                    action.name, step.title
                ))
            })
    })
}
