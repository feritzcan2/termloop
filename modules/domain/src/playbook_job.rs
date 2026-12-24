//! The Jobs a Project keeps beside its Checks: work an agent does and
//! pushes, words TermLoop posts, and what an agent does outside TermLoop. Together with the Checks they are the
//! one library people see. Like a Check, a Job is copied into the step that
//! uses it, so editing or deleting it changes no step.

use serde::{Deserialize, Serialize};

use crate::{PLAYBOOK_CHECK_NAME_MAX_CHARS, PlaybookStepAction, TEAM_AGENT_INSTRUCTIONS_MAX_BYTES};

/// What an agent is told to do at a step, beside what it always is.
pub const PLAYBOOK_JOB_INSTRUCTIONS_MAX_BYTES: usize = TEAM_AGENT_INSTRUCTIONS_MAX_BYTES;

/// What a Job does. A Check covers the kinds that answer a step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PlaybookJobContent {
    /// An agent that may write changes the pull request.
    Do {
        instructions: String,
        /// The Team agent it is meant for. Nothing checks that it still exists.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        team_agent_id: Option<String>,
    },
    /// TermLoop posts the text on the pull request.
    Tell { text: String },
    /// An agent does something outside TermLoop with allowed outside tools.
    Act {
        instructions: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        team_agent_id: Option<String>,
        tools: Vec<String>,
    },
    /// An agent that may write opens a pull request of its own.
    PullRequest {
        instructions: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        team_agent_id: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybookJob {
    pub id: String,
    pub name: String,
    #[serde(flatten)]
    pub content: PlaybookJobContent,
}

impl PlaybookJob {
    /// The step's own copy of an act Job.
    pub fn agent_action(&self) -> Option<crate::PlaybookAgentAction> {
        match &self.content {
            PlaybookJobContent::Act {
                instructions,
                team_agent_id,
                tools,
            } => Some(crate::PlaybookAgentAction {
                job_id: Some(self.id.clone()),
                name: self.name.clone(),
                team_agent_id: team_agent_id.clone(),
                instructions: instructions.clone(),
                tools: tools.clone(),
                recipient: None,
                outside_services: Vec::new(),
                repository: false,
                continues_step: None,
            }),
            PlaybookJobContent::Do { .. }
            | PlaybookJobContent::Tell { .. }
            | PlaybookJobContent::PullRequest { .. } => None,
        }
    }

    pub fn is_valid(&self) -> bool {
        crate::valid_playbook_check_id(&self.id)
            && valid_name(&self.name)
            && match &self.content {
                PlaybookJobContent::Do {
                    instructions,
                    team_agent_id,
                } => {
                    valid_playbook_job_instructions(instructions)
                        && team_agent_id
                            .as_deref()
                            .is_none_or(crate::valid_team_agent_id)
                }
                PlaybookJobContent::Tell { text } => {
                    crate::playbook_actions_problem(&[PlaybookStepAction::Comment {
                        text: text.clone(),
                    }])
                    .is_none()
                }
                PlaybookJobContent::Act { .. } => self
                    .agent_action()
                    .is_some_and(|action| action.problem().is_none()),
                PlaybookJobContent::PullRequest {
                    instructions,
                    team_agent_id,
                } => {
                    crate::valid_outside_action_instructions(instructions)
                        && team_agent_id
                            .as_deref()
                            .is_none_or(crate::valid_team_agent_id)
                }
            }
    }
}

/// What a step's fixer does there, copied from a Job or written for the step.
/// A fixer without one resolves what the step's judge reported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybookStepFixerJob {
    /// The Job it was copied from. For people only, as a step's Check is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    pub name: String,
    pub instructions: String,
}

impl PlaybookStepFixerJob {
    pub fn is_valid(&self) -> bool {
        self.job_id
            .as_deref()
            .is_none_or(crate::valid_playbook_check_id)
            && valid_name(&self.name)
            && valid_playbook_job_instructions(&self.instructions)
    }
}

pub fn valid_playbook_job_instructions(instructions: &str) -> bool {
    !instructions.trim().is_empty()
        && instructions.len() <= PLAYBOOK_JOB_INSTRUCTIONS_MAX_BYTES
        && !instructions
            .chars()
            .any(|character| character.is_control() && !matches!(character, '\n' | '\t'))
}

fn valid_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.chars().count() <= PLAYBOOK_CHECK_NAME_MAX_CHARS
        && !name.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_is_bounded_and_does_exactly_one_thing() {
        let job = |content| PlaybookJob {
            id: "write-tests".into(),
            name: "Write tests".into(),
            content,
        };
        let work = |instructions: &str| {
            job(PlaybookJobContent::Do {
                instructions: instructions.into(),
                team_agent_id: Some("test-writer".into()),
            })
        };
        assert!(work("Write the tests.\n- all of them").is_valid());
        assert!(!work(" ").is_valid());
        assert!(!work("bell\u{7}").is_valid());
        assert!(!work(&"x".repeat(PLAYBOOK_JOB_INSTRUCTIONS_MAX_BYTES + 1)).is_valid());
        let tell = |text: &str| job(PlaybookJobContent::Tell { text: text.into() });
        assert!(tell("{{step}}: {{answer}}").is_valid());
        assert!(!tell("{{token}}").is_valid());
        assert!(
            !PlaybookJob {
                id: "Write Tests".into(),
                ..tell("x")
            }
            .is_valid()
        );
    }
}
