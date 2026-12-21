//! What TermLoop last published back to a pull request about its Task.
//!
//! A pull-request source that publishes verdicts writes one commit status per
//! Playbook step and one comment per Task. This sidecar remembers, per Task,
//! the comment TermLoop created (by its id, never by searching bodies), a
//! digest of the body last written, and per step the status state and commit
//! it was written for. A repeat pass, or a pass after a restart, compares the
//! verdicts it would publish with this record and writes only what differs.
//! It is current state only: one row per Task, one entry per step.

use crate::{PLAYBOOK_MILESTONES_MAX, valid_commit_oid};

/// Length of a SHA-256 digest in lowercase hex.
pub const PULL_REQUEST_VERDICT_DIGEST_HEX_LEN: usize = 64;

/// The commit status state a step's verdict was published as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PublishedVerdictState {
    Pending,
    Success,
    Failure,
}

/// One step's status as last written to the pull request's host.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PublishedVerdictStatus {
    pub milestone_id: String,
    /// The commit the status was written on, full lowercase hex.
    pub commit_oid: String,
    pub state: PublishedVerdictState,
}

/// Everything last published for one pull-request Task.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PullRequestVerdictPublication {
    pub task_id: String,
    /// The host's id of the one comment TermLoop keeps on the pull request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment_id: Option<u64>,
    /// SHA-256 (lowercase hex) of the comment body last written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub statuses: Vec<PublishedVerdictStatus>,
}

impl PullRequestVerdictPublication {
    pub fn new(task_id: impl Into<String>) -> Self {
        Self {
            task_id: task_id.into(),
            comment_id: None,
            comment_digest: None,
            statuses: Vec::new(),
        }
    }

    /// The status last published for `milestone_id`, if any.
    pub fn status(&self, milestone_id: &str) -> Option<&PublishedVerdictStatus> {
        self.statuses
            .iter()
            .find(|status| status.milestone_id == milestone_id)
    }

    /// Records `status` as the one published for its step, replacing any
    /// earlier one.
    pub fn record_status(&mut self, status: PublishedVerdictStatus) {
        match self
            .statuses
            .iter_mut()
            .find(|known| known.milestone_id == status.milestone_id)
        {
            Some(known) => *known = status,
            None => self.statuses.push(status),
        }
    }

    /// Whether nothing at all has been published.
    pub fn is_empty(&self) -> bool {
        self.comment_id.is_none() && self.comment_digest.is_none() && self.statuses.is_empty()
    }

    pub fn is_valid(&self) -> bool {
        !self.task_id.is_empty()
            && self.task_id.len() <= 256
            && self.comment_id.is_none_or(|id| id > 0)
            && self.comment_digest.as_deref().is_none_or(valid_digest)
            // A digest describes a comment that exists.
            && (self.comment_digest.is_none() || self.comment_id.is_some())
            && self.statuses.len() <= PLAYBOOK_MILESTONES_MAX
            && self.statuses.iter().enumerate().all(|(index, status)| {
                valid_milestone_key(&status.milestone_id)
                    && valid_commit_oid(&status.commit_oid)
                    && !self.statuses[index + 1..]
                        .iter()
                        .any(|other| other.milestone_id == status.milestone_id)
            })
    }
}

fn valid_digest(value: &str) -> bool {
    value.len() == PULL_REQUEST_VERDICT_DIGEST_HEX_LEN
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// The Playbook milestone id grammar: the only text a status context carries.
fn valid_milestone_key(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= crate::PLAYBOOK_ENTRY_ID_MAX_BYTES
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

#[cfg(test)]
mod tests {
    use super::*;

    const OID: &str = "0123456789abcdef0123456789abcdef01234567";

    fn status(milestone_id: &str) -> PublishedVerdictStatus {
        PublishedVerdictStatus {
            milestone_id: milestone_id.into(),
            commit_oid: OID.into(),
            state: PublishedVerdictState::Success,
        }
    }

    #[test]
    fn a_publication_needs_valid_steps_commits_and_a_digest_only_with_a_comment() {
        let mut publication = PullRequestVerdictPublication::new("task-1");
        assert!(publication.is_empty());
        assert!(publication.is_valid());
        publication.record_status(status("review"));
        publication.record_status(PublishedVerdictStatus {
            state: PublishedVerdictState::Pending,
            ..status("review")
        });
        assert_eq!(publication.statuses.len(), 1, "one status per step");
        assert_eq!(
            publication.status("review").unwrap().state,
            PublishedVerdictState::Pending
        );
        assert!(publication.is_valid());

        let mut bad = publication.clone();
        bad.comment_digest = Some("a".repeat(64));
        assert!(!bad.is_valid(), "a digest without a comment");
        bad.comment_id = Some(7);
        assert!(bad.is_valid());
        bad.comment_id = Some(0);
        assert!(!bad.is_valid());

        let mut bad = publication.clone();
        bad.statuses[0].commit_oid = "HEAD".into();
        assert!(!bad.is_valid());
        let mut bad = publication.clone();
        bad.statuses[0].milestone_id = "review step".into();
        assert!(!bad.is_valid());
        let mut bad = publication.clone();
        bad.statuses.push(status("review"));
        assert!(!bad.is_valid(), "duplicate step");
        let mut bad = publication;
        bad.comment_id = Some(1);
        bad.comment_digest = Some("A".repeat(64));
        assert!(!bad.is_valid(), "digest must be lowercase hex");
    }
}
