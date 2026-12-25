//! An agent that writes code and opens a pull request once a Playbook step is
//! answered. Whatever it is for, TermLoop only ever opens the pull request: it
//! never merges one.

use serde::{Deserialize, Serialize};

use crate::{PlaybookActionRun, PlaybookStepAction, PlaybookStepActionKind, PlaybookStepAnswer};

/// Such agents of one Project at work at the same time.
pub const PULL_REQUEST_ACTIONS_PER_PROJECT_AT_ONCE: usize = 1;
/// The same for the whole server.
pub const PULL_REQUEST_ACTIONS_PER_SERVER_AT_ONCE: usize = 2;
/// Agents one Project starts for this within `PULL_REQUEST_ACTIONS_PERIOD_MS`,
/// and so the most pull requests it can get from it.
pub const PULL_REQUEST_ACTIONS_PER_PERIOD: usize = 5;
pub const PULL_REQUEST_ACTIONS_PERIOD_MS: u64 = 24 * 60 * 60_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybookPullRequestAction {
    /// The Job it was copied from. For people only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    pub name: String,
    /// The Team agent that writes the change. It needs the permission write.
    pub team_agent_id: String,
    pub instructions: String,
    /// The change stays where it is until the pull request landed.
    pub waits: bool,
}

impl PlaybookPullRequestAction {
    /// What is wrong with it by itself.
    pub fn problem(&self) -> Option<&'static str> {
        if self.name.trim().is_empty()
            || self.name.chars().count() > crate::PLAYBOOK_CHECK_NAME_MAX_CHARS
            || self.name.chars().any(char::is_control)
        {
            return Some(
                "the action that opens a pull request needs a name of 1 to 80 characters on one line",
            );
        }
        if self
            .job_id
            .as_deref()
            .is_some_and(|id| !crate::valid_playbook_check_id(id))
            || !crate::valid_team_agent_id(&self.team_agent_id)
        {
            return Some(
                "the action that opens a pull request names a Job or a Team agent that cannot exist",
            );
        }
        if !crate::valid_outside_action_instructions(&self.instructions) {
            return Some(
                "the action that opens a pull request needs instructions of 1 to 4096 bytes of plain text",
            );
        }
        None
    }
}

impl PlaybookStepAction {
    pub fn pull_request(&self) -> Option<&PlaybookPullRequestAction> {
        match self {
            Self::PullRequest(action) => Some(action),
            Self::Comment { .. } | Self::Agent(_) => None,
        }
    }
}

/// A change cannot wait at its step and leave it on the same no.
pub fn playbook_no_waits_and_leaves(
    on_no: &crate::PlaybookNoExit,
    actions: &[PlaybookStepAction],
) -> bool {
    !on_no.is_default()
        && actions
            .iter()
            .filter_map(PlaybookStepAction::pull_request)
            .any(|action| action.waits)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybookActionPullRequestState {
    Open,
    Merged,
    ClosedUnmerged,
}

/// The request for work a run started, and where its pull request goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybookActionWork {
    pub id: String,
    /// `owner/name` on GitHub.
    pub repository: String,
    pub base_branch: String,
}

/// The pull request a run opened, or the one of another run it waits for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybookActionPullRequest {
    pub repository: String,
    pub number: u64,
    /// The branch it was opened against, or merged into.
    pub base_branch: String,
    pub state: PlaybookActionPullRequestState,
    /// Another change's run opened it, and this one opened none.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shared: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_at_epoch_ms: Option<u64>,
}

impl PlaybookActionPullRequest {
    pub fn is(&self, repository: &str, number: u64) -> bool {
        self.number == number && self.repository.eq_ignore_ascii_case(repository)
    }

    pub(crate) fn is_valid(&self) -> bool {
        let merged = self.state == PlaybookActionPullRequestState::Merged;
        self.number > 0
            && valid_repository(&self.repository)
            && crate::valid_tracked_branch_name(&self.base_branch)
            && self.merge_commit.is_some() == merged
            && self.merged_at_epoch_ms.is_some() == merged
            && self
                .merge_commit
                .as_deref()
                .is_none_or(crate::valid_commit_oid)
    }
}

impl PlaybookActionWork {
    pub(crate) fn is_valid(&self) -> bool {
        !self.id.trim().is_empty()
            && self.id.len() <= 256
            && valid_repository(&self.repository)
            && crate::valid_tracked_branch_name(&self.base_branch)
    }
}

pub(crate) fn valid_repository(repository: &str) -> bool {
    !repository.is_empty()
        && repository.len() <= 256
        && repository.split('/').count() == 2
        && !repository
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
}

impl PlaybookActionRun {
    /// It fixes what its change broke: the change waits for it after a no.
    pub fn is_fix(&self) -> bool {
        self.kind == PlaybookStepActionKind::PullRequest
            && self.waits
            && self.answer == PlaybookStepAnswer::No
    }

    /// Whether both are the same answer about the same commit, however often
    /// the Task came to the step.
    pub fn is_about_the_same_answer(&self, other: &Self) -> bool {
        !self.trial
            && !other.trial
            && self.kind == other.kind
            && self.task_id == other.task_id
            && self.milestone_id == other.milestone_id
            && self.answer == other.answer
            && self.head_commit == other.head_commit
    }

    /// This run once its pull request is known to stand elsewhere. `None`
    /// when that is no news, or takes back a merge.
    pub fn with_pull_request(&self, next: PlaybookActionPullRequest) -> Option<Self> {
        let known = self.pull_request.as_ref()?;
        let next = PlaybookActionPullRequest {
            shared: known.shared,
            ..next
        };
        (known.is(&next.repository, next.number)
            && known.state != PlaybookActionPullRequestState::Merged
            && *known != next)
            .then(|| Self {
                pull_request: Some(next),
                ..self.clone()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PlaybookNoExit;

    fn action(waits: bool) -> PlaybookPullRequestAction {
        PlaybookPullRequestAction {
            job_id: None,
            name: "Write the documentation".into(),
            team_agent_id: "writer".into(),
            instructions: "Describe what changed.".into(),
            waits,
        }
    }

    #[test]
    fn it_needs_a_name_an_agent_and_instructions() {
        assert_eq!(action(true).problem(), None);
        for broken in [
            PlaybookPullRequestAction {
                name: " ".into(),
                ..action(true)
            },
            PlaybookPullRequestAction {
                team_agent_id: "No Such".into(),
                ..action(true)
            },
            PlaybookPullRequestAction {
                instructions: "a\u{1b}".into(),
                ..action(true)
            },
        ] {
            assert!(broken.problem().is_some(), "{broken:?}");
        }
    }

    #[test]
    fn a_change_waits_only_at_a_step_its_no_does_not_leave() {
        let waits = [PlaybookStepAction::PullRequest(action(true))];
        let goes_on = [PlaybookStepAction::PullRequest(action(false))];
        assert!(!playbook_no_waits_and_leaves(&PlaybookNoExit::Stay, &waits));
        assert!(playbook_no_waits_and_leaves(&PlaybookNoExit::Stop, &waits));
        assert!(!playbook_no_waits_and_leaves(
            &PlaybookNoExit::Stop,
            &goes_on
        ));
    }
}
