//! A Project's Checks: reusable yes/no questions Playbook steps copy.
//!
//! A step is judged by its own fields only. The Check it was copied from is
//! named there for people, so editing or deleting a Check changes no step.

use serde::{Deserialize, Serialize};

use crate::{PlaybookDeterministicCheck, TRACKER_PROMPT_MAX_BYTES};

pub const PLAYBOOK_CHECKS_MAX: usize = 50;
pub const PLAYBOOK_CHECK_NAME_MAX_CHARS: usize = 80;
/// A step takes the question as its completion criteria.
pub const PLAYBOOK_CHECK_QUESTION_MAX_BYTES: usize = TRACKER_PROMPT_MAX_BYTES;
const PLAYBOOK_CHECK_ID_MAX_BYTES: usize = 64;

/// How a Check is answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PlaybookCheckContent {
    /// An agent answers the question.
    Agent { question: String },
    /// TermLoop reads the answer itself.
    Deterministic {
        deterministic_check: PlaybookDeterministicCheck,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybookCheck {
    pub id: String,
    pub name: String,
    #[serde(flatten)]
    pub content: PlaybookCheckContent,
}

impl PlaybookCheck {
    pub fn is_valid(&self) -> bool {
        valid_playbook_check_id(&self.id)
            && !self.name.trim().is_empty()
            && self.name.chars().count() <= PLAYBOOK_CHECK_NAME_MAX_CHARS
            && !self.name.chars().any(char::is_control)
            && match &self.content {
                PlaybookCheckContent::Agent { question } => {
                    !question.trim().is_empty()
                        && question.len() <= PLAYBOOK_CHECK_QUESTION_MAX_BYTES
                        && !question.chars().any(|character| {
                            character.is_control() && !matches!(character, '\n' | '\t')
                        })
                }
                PlaybookCheckContent::Deterministic {
                    deterministic_check,
                } => deterministic_check.is_valid(),
            }
    }
}

/// One Project's own Checks. The revision outlives the last of them, so a
/// client never mistakes an emptied library for one it has seen before.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybookCheckLibrary {
    pub project_id: String,
    pub revision: u64,
    pub checks: Vec<PlaybookCheck>,
    /// The Jobs that answer no step. They share the Checks' ids, limit, and
    /// revision. Omitted when there are none, so a library without any is
    /// stored exactly as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jobs: Vec<crate::PlaybookJob>,
}

impl PlaybookCheckLibrary {
    pub fn is_valid(&self) -> bool {
        !self.project_id.trim().is_empty()
            && self.checks.len() + self.jobs.len() <= PLAYBOOK_CHECKS_MAX
            && self.checks.iter().all(PlaybookCheck::is_valid)
            && self.jobs.iter().all(crate::PlaybookJob::is_valid)
            && self
                .ids()
                .enumerate()
                .all(|(index, id)| self.ids().take(index).all(|earlier| earlier != id))
    }

    fn ids(&self) -> impl Iterator<Item = &str> {
        self.checks
            .iter()
            .map(|check| check.id.as_str())
            .chain(self.jobs.iter().map(|job| job.id.as_str()))
    }
}

pub fn valid_playbook_check_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= PLAYBOOK_CHECK_ID_MAX_BYTES
        && id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PlaybookDeterministicCheckKind;

    fn agent(id: &str, question: &str) -> PlaybookCheck {
        PlaybookCheck {
            id: id.into(),
            name: "Docs updated".into(),
            content: PlaybookCheckContent::Agent {
                question: question.into(),
            },
        }
    }

    #[test]
    fn a_check_is_bounded_and_answered_in_exactly_one_way() {
        assert!(agent("check-1", "The docs\ndescribe it.").is_valid());
        for check in [
            agent("Check 1", "x"),
            agent("check-1", " "),
            agent("check-1", "a\u{7}"),
            agent(
                "check-1",
                &"x".repeat(PLAYBOOK_CHECK_QUESTION_MAX_BYTES + 1),
            ),
            PlaybookCheck {
                name: "x".repeat(PLAYBOOK_CHECK_NAME_MAX_CHARS + 1),
                ..agent("check-1", "x")
            },
            PlaybookCheck {
                content: PlaybookCheckContent::Deterministic {
                    deterministic_check: PlaybookDeterministicCheck {
                        kind: PlaybookDeterministicCheckKind::ChangeReachedBranch,
                        base_branch: None,
                    },
                },
                ..agent("check-1", "x")
            },
        ] {
            assert!(!check.is_valid(), "{check:?}");
        }
    }

    #[test]
    fn a_library_names_each_check_once_and_at_most_fifty() {
        let library = |count: usize| PlaybookCheckLibrary {
            project_id: "p".into(),
            revision: 1,
            checks: (0..count)
                .map(|index| agent(&format!("check-{index}"), "x"))
                .collect(),
            jobs: Vec::new(),
        };
        assert!(library(PLAYBOOK_CHECKS_MAX).is_valid());
        assert!(!library(PLAYBOOK_CHECKS_MAX + 1).is_valid());
        let mut twice = library(2);
        twice.checks[1].id = "check-0".into();
        assert!(!twice.is_valid());
    }
}
