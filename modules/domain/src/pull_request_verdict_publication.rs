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

/// Who wrote a comment, as its host tells writers apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerdictCommentAuthor {
    /// The server's personal login.
    Personal,
    /// The GitHub App with this id.
    App(u64),
    /// The account with this id, through an access token stored for it.
    Account(u64),
}

impl VerdictCommentAuthor {
    fn from_ids(app_id: Option<u64>, account_id: Option<u64>) -> Self {
        match (app_id, account_id) {
            (Some(id), _) => Self::App(id),
            (None, Some(id)) => Self::Account(id),
            (None, None) => Self::Personal,
        }
    }

    fn app_id(self) -> Option<u64> {
        match self {
            Self::App(id) => Some(id),
            _ => None,
        }
    }

    fn account_id(self) -> Option<u64> {
        match self {
            Self::Account(id) => Some(id),
            _ => None,
        }
    }
}

/// A comment TermLoop wrote earlier under another identity. Only its author
/// can edit it, so it is kept apart and reused if that identity writes again.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct EarlierVerdictComment {
    pub comment_id: u64,
    /// The GitHub App that wrote it; absent for anybody else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_id: Option<u64>,
    /// The account whose stored access token wrote it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<u64>,
}

impl EarlierVerdictComment {
    fn author(&self) -> VerdictCommentAuthor {
        VerdictCommentAuthor::from_ids(self.app_id, self.account_id)
    }
}

/// Everything last published for one pull-request Task.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PullRequestVerdictPublication {
    pub task_id: String,
    /// The host's id of the one comment TermLoop keeps on the pull request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment_id: Option<u64>,
    /// The GitHub App that wrote that comment; absent for anybody else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment_app_id: Option<u64>,
    /// The account whose stored access token wrote that comment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment_account_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earlier_comment: Option<EarlierVerdictComment>,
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
            comment_app_id: None,
            comment_account_id: None,
            earlier_comment: None,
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

    fn comment_author(&self) -> VerdictCommentAuthor {
        VerdictCommentAuthor::from_ids(self.comment_app_id, self.comment_account_id)
    }

    /// The comment `author` wrote and can edit.
    pub fn comment_of(&self, author: VerdictCommentAuthor) -> Option<u64> {
        if self.comment_author() == author && self.comment_id.is_some() {
            return self.comment_id;
        }
        self.earlier_comment
            .as_ref()
            .filter(|earlier| earlier.author() == author)
            .map(|earlier| earlier.comment_id)
    }

    /// Records the comment just written. One by another identity becomes the
    /// earlier one: at most one is ever remembered besides the current.
    pub fn record_comment(
        &mut self,
        author: VerdictCommentAuthor,
        comment_id: u64,
        digest: String,
    ) {
        if let Some(current) = self.comment_id
            && self.comment_author() != author
        {
            self.earlier_comment = Some(EarlierVerdictComment {
                comment_id: current,
                app_id: self.comment_app_id,
                account_id: self.comment_account_id,
            });
        } else if self
            .earlier_comment
            .as_ref()
            .is_some_and(|earlier| earlier.author() == author)
        {
            self.earlier_comment = None;
        }
        self.comment_id = Some(comment_id);
        self.comment_app_id = author.app_id();
        self.comment_account_id = author.account_id();
        self.comment_digest = Some(digest);
    }

    /// Forgets a comment that no longer exists on the host.
    pub fn forget_comment(&mut self, comment_id: u64) {
        if self.comment_id == Some(comment_id) {
            self.comment_id = None;
            self.comment_app_id = None;
            self.comment_account_id = None;
            self.comment_digest = None;
        }
        if self
            .earlier_comment
            .as_ref()
            .is_some_and(|earlier| earlier.comment_id == comment_id)
        {
            self.earlier_comment = None;
        }
    }

    /// Whether nothing at all has been published.
    pub fn is_empty(&self) -> bool {
        self.comment_id.is_none()
            && self.comment_digest.is_none()
            && self.earlier_comment.is_none()
            && self.statuses.is_empty()
    }

    pub fn is_valid(&self) -> bool {
        !self.task_id.is_empty()
            && self.task_id.len() <= 256
            && self.comment_id.is_none_or(|id| id > 0)
            && self.comment_digest.as_deref().is_none_or(valid_digest)
            // A digest describes a comment that exists.
            && (self.comment_digest.is_none() || self.comment_id.is_some())
            && valid_author(self.comment_app_id, self.comment_account_id)
            && (self.comment_author() == VerdictCommentAuthor::Personal
                || self.comment_id.is_some())
            && self.earlier_comment.as_ref().is_none_or(|earlier| {
                earlier.comment_id > 0
                    && valid_author(earlier.app_id, earlier.account_id)
                    && (self.comment_id.is_none() || earlier.author() != self.comment_author())
            })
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

/// One writer at most, with a real id.
fn valid_author(app_id: Option<u64>, account_id: Option<u64>) -> bool {
    (app_id.is_none() || account_id.is_none())
        && app_id.is_none_or(|id| id > 0)
        && account_id.is_none_or(|id| id > 0)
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

    const PERSON: VerdictCommentAuthor = VerdictCommentAuthor::Personal;
    const APP: VerdictCommentAuthor = VerdictCommentAuthor::App(9);
    const ACCOUNT: VerdictCommentAuthor = VerdictCommentAuthor::Account(9);
    const OID: &str = "0123456789abcdef0123456789abcdef01234567";

    fn status(milestone_id: &str) -> PublishedVerdictStatus {
        PublishedVerdictStatus {
            milestone_id: milestone_id.into(),
            commit_oid: OID.into(),
            state: PublishedVerdictState::Success,
        }
    }

    #[test]
    fn each_identity_edits_its_own_comment_and_one_earlier_is_remembered() {
        let mut record = PullRequestVerdictPublication::new("task-1");
        record.record_comment(PERSON, 1, "a".repeat(64));
        assert_eq!(
            (record.comment_of(PERSON), record.comment_of(APP)),
            (Some(1), None)
        );
        // The App cannot edit the person's comment: it wrote its own.
        record.record_comment(APP, 2, "b".repeat(64));
        assert_eq!(
            (record.comment_of(PERSON), record.comment_of(APP)),
            (Some(1), Some(2))
        );
        assert!(record.is_valid());
        // Back to the person: the first comment is edited again.
        record.record_comment(PERSON, 1, "c".repeat(64));
        assert_eq!(
            (record.comment_id, record.comment_of(APP)),
            (Some(1), Some(2))
        );
        assert!(record.is_valid());
        record.forget_comment(1);
        assert_eq!((record.comment_id, record.comment_of(APP)), (None, Some(2)));
        assert!(record.is_valid());
        record.record_comment(APP, 2, "d".repeat(64));
        assert_eq!(record.earlier_comment, None);
        assert!(record.is_valid());

        let mut bad = record.clone();
        bad.earlier_comment = Some(EarlierVerdictComment {
            comment_id: 3,
            app_id: Some(9),
            account_id: None,
        });
        assert!(!bad.is_valid(), "two comments of one identity");

        // The same number as an account's id is somebody else.
        record.record_comment(ACCOUNT, 4, "e".repeat(64));
        assert_eq!(
            (record.comment_of(ACCOUNT), record.comment_of(APP)),
            (Some(4), Some(2))
        );
        assert_eq!(record.comment_of(PERSON), None);
        assert!(record.is_valid());
        record.comment_app_id = Some(9);
        assert!(!record.is_valid(), "one comment by two writers");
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
