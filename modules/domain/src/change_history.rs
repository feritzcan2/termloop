//! How a Project's changes really got from one long-lived branch to the
//! next, counted by TermLoop from the repository's own history. These are
//! numbers, branch names, and pull request numbers only: no text anybody
//! wrote, so an agent can be given them as they are.

use serde::{Deserialize, Serialize};

use crate::{PlaybookChangePath, valid_tracked_branch_name};

pub const CHANGE_HISTORY_DAYS: u64 = 90;
/// Most branches one count follows, so one fewer way between them.
pub const CHANGE_HISTORY_BRANCHES_MAX: usize = 4;
pub const CHANGE_HISTORY_EXAMPLES_PER_CLASS: usize = 3;
const EXAMPLES_MAX: usize = CHANGE_HISTORY_EXAMPLES_PER_CLASS * 7;

/// Why a repository's changes could not be counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChangeHistoryFailure {
    /// The Project follows no branch.
    NoBranches,
    /// A branch it follows is not in the repository.
    BranchMissing,
    /// Its folder, or Git on the server, cannot be used.
    RepositoryUnavailable,
    NotOnGithub,
    /// GitHub does not let the server read the repository.
    AccessRefused,
    RateLimited,
    GithubUnavailable,
    TimedOut,
    Failed,
}

/// How one change came onto the later branch. Every change is in one class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChangeHistoryClass {
    /// In a pull request whose head is itself one of the branches.
    Released,
    /// Another way, with the commits the earlier branch already had.
    SameCommits,
    /// New commits with the same stable patch ids.
    SameCode,
    /// A cherry-pick trailer names it; its code is not proven to be the same.
    Picked,
    /// Only the ticket in the branch name or the title is the same.
    SameTicket,
    /// Pushed to the later branch without a pull request.
    DirectPush,
    /// Its pull request matches nothing that was on the earlier branch.
    NotFound,
}

/// The pull request on the earlier branch, and the one that brought it on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChangeHistoryExample {
    pub class: ChangeHistoryClass,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earlier_number: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub later_number: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChangeHistoryBranch {
    pub name: String,
    /// The Project follows it; otherwise it only has a usual name.
    pub tracked: bool,
    pub merged_pull_requests: u64,
}

/// From one branch to the next.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChangeHistoryHop {
    pub from_branch: String,
    pub to_branch: String,
    /// Changes that came onto the later branch: the sum of the classes. A
    /// pull request of its own is one change, however many it picked.
    pub changes: u64,
    pub released: u64,
    pub same_commits: u64,
    pub same_code: u64,
    pub picked: u64,
    pub same_ticket: u64,
    pub direct_pushes: u64,
    pub not_found: u64,
    /// The pull requests that brought the released ones, and those that
    /// brought none.
    pub release_pull_requests: u64,
    /// Changes that came in a pull request of their own and were on the
    /// earlier branch before.
    pub second_pull_requests: u64,
    /// From the earlier branch to the later one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub median_delay_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p90_delay_ms: Option<u64>,
    /// Merged into the earlier branch more than seven days ago and not found
    /// on the later one.
    pub not_on_later: u64,
    /// Pull requests of those, the newest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_on_later_examples: Vec<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub examples: Vec<ChangeHistoryExample>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChangeHistory {
    pub counted_at_epoch_ms: u64,
    /// Where the count begins: 90 days back, or later when `truncated`.
    pub since_epoch_ms: u64,
    /// Not everything could be read; what is older than `since` is missing.
    pub truncated: bool,
    /// In the order changes travel.
    pub branches: Vec<ChangeHistoryBranch>,
    pub hops: Vec<ChangeHistoryHop>,
}

/// Since when a Project's changes are compared with the path it chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChangePathWatch {
    pub path: PlaybookChangePath,
    pub since_epoch_ms: u64,
}

/// What is kept about how a Project's changes travel. At most one each.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectChangeHistory {
    pub project_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history: Option<ChangeHistory>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch: Option<ChangePathWatch>,
}

impl ChangeHistoryHop {
    pub fn count_mut(&mut self, class: ChangeHistoryClass) -> &mut u64 {
        match class {
            ChangeHistoryClass::Released => &mut self.released,
            ChangeHistoryClass::SameCommits => &mut self.same_commits,
            ChangeHistoryClass::SameCode => &mut self.same_code,
            ChangeHistoryClass::Picked => &mut self.picked,
            ChangeHistoryClass::SameTicket => &mut self.same_ticket,
            ChangeHistoryClass::DirectPush => &mut self.direct_pushes,
            ChangeHistoryClass::NotFound => &mut self.not_found,
        }
    }

    fn is_valid(&self) -> bool {
        let classes = [
            self.released,
            self.same_commits,
            self.same_code,
            self.picked,
            self.same_ticket,
            self.direct_pushes,
            self.not_found,
        ];
        valid_tracked_branch_name(&self.from_branch)
            && valid_tracked_branch_name(&self.to_branch)
            && self.from_branch != self.to_branch
            && classes
                .iter()
                .try_fold(0_u64, |sum, class| sum.checked_add(*class))
                == Some(self.changes)
            && self.second_pull_requests <= self.changes
            && self.examples.len() <= EXAMPLES_MAX
            && self.not_on_later_examples.len() <= CHANGE_HISTORY_EXAMPLES_PER_CLASS
    }
}

impl ProjectChangeHistory {
    pub fn is_valid(&self) -> bool {
        !self.project_id.trim().is_empty()
            && self.history.as_ref().is_none_or(|history| {
                history.since_epoch_ms <= history.counted_at_epoch_ms
                    && !history.branches.is_empty()
                    && history.branches.len() <= CHANGE_HISTORY_BRANCHES_MAX
                    && history
                        .branches
                        .iter()
                        .all(|branch| valid_tracked_branch_name(&branch.name))
                    && history.hops.len() < history.branches.len()
                    && history.hops.iter().all(ChangeHistoryHop::is_valid)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_classes_add_up_to_the_changes() {
        let hop = |released, changes| ChangeHistoryHop {
            from_branch: "development".into(),
            to_branch: "master".into(),
            changes,
            released,
            same_commits: 1,
            same_code: 0,
            picked: 0,
            same_ticket: 0,
            direct_pushes: 0,
            not_found: 0,
            release_pull_requests: 1,
            second_pull_requests: 0,
            median_delay_ms: None,
            p90_delay_ms: None,
            not_on_later: 0,
            not_on_later_examples: vec![],
            examples: vec![],
        };
        let record = |hop| ProjectChangeHistory {
            project_id: "project".into(),
            watch: None,
            history: Some(ChangeHistory {
                counted_at_epoch_ms: 2,
                since_epoch_ms: 1,
                truncated: false,
                branches: ["development", "master"]
                    .map(|name| ChangeHistoryBranch {
                        name: name.into(),
                        tracked: true,
                        merged_pull_requests: 4,
                    })
                    .to_vec(),
                hops: vec![hop],
            }),
        };
        assert!(record(hop(3, 4)).is_valid());
        assert!(!record(hop(3, 5)).is_valid());
    }
}
