//! Where a pull-request Task's change currently is.
//!
//! A Task is one change. When its own pull request merges, the change lands on
//! that pull request's base branch at the commit the host reports as the merge
//! result (a merge commit, the squash commit, or the last rebased commit).
//! A promotion pull request between tracked branches (a carrier) then moves
//! the change on to the next branch, landing it at the carrier's merge result.
//! Where people merge a tracked branch into the next without a pull request,
//! the change lands there at the commit it was first seen in.
//! Landings are a provider-neutral sidecar keyed by Task: one per branch, never
//! a field of `TaskRecord`.

use crate::{TASK_SOURCE_TRACKED_BRANCHES_MAX, valid_commit_oid, valid_tracked_branch_name};

/// Most branches one Task's change is followed to. A source tracks at most
/// this many branches, and a direct merge adds at most one more.
pub const TASK_LANDINGS_PER_TASK_MAX: usize = TASK_SOURCE_TRACKED_BRANCHES_MAX + 1;
/// Most carrier pull requests remembered as not carrying one Task's change.
/// The oldest answer is forgotten first; a forgotten pair may be asked again.
pub const PULL_REQUEST_CARRIER_DECISIONS_PER_TASK_MAX: usize = 32;

/// The change of `task_id` is on `branch`, first at `commit_oid`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TaskLanding {
    pub task_id: String,
    pub branch: String,
    /// The merge result on `branch`, full lowercase hex. After a direct merge
    /// it is the head of `branch` the change was found in, which may hold
    /// commits that came later.
    pub commit_oid: String,
    /// The pull request whose merge put the change on `branch`: the Task's
    /// own pull request or a carrier. `None` when no pull request did: one
    /// tracked branch was merged into the next directly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_request_number: Option<u64>,
    /// When that pull request merged, as the host reported it. After a direct
    /// merge it is the time of `commit_oid`, but never before the change was
    /// last seen missing on `branch`.
    pub landed_at_epoch_ms: u64,
    /// A direct merge had brought it there before direct merges were followed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub before_followed: bool,
}

impl TaskLanding {
    pub fn is_valid(&self) -> bool {
        !self.task_id.is_empty()
            && self.task_id.len() <= 128
            && valid_tracked_branch_name(&self.branch)
            && valid_commit_oid(&self.commit_oid)
            && self.pull_request_number != Some(0)
            && !(self.before_followed && self.pull_request_number.is_some())
    }

    /// The landing whose commits are the change on `branch`: the one there,
    /// or after a direct merge, which moves the very same commits on, the
    /// last one a pull request made before it.
    pub fn with_commits_of<'a>(
        landings: impl Iterator<Item = &'a Self> + Clone,
        branch: &str,
    ) -> Option<&'a Self> {
        let there = landings.clone().find(|landing| landing.branch == branch)?;
        if there.pull_request_number.is_some() {
            return Some(there);
        }
        landings
            .filter(|landing| {
                landing.pull_request_number.is_some()
                    && landing.landed_at_epoch_ms <= there.landed_at_epoch_ms
            })
            .max_by_key(|landing| landing.landed_at_epoch_ms)
    }
}

/// Since when direct merges into `branch` are followed for one source, and
/// where the branch stood then. A change `head_oid` contains was there before.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct DirectMergeStart {
    pub source_id: String,
    pub branch: String,
    pub head_oid: String,
    /// The commit time of `head_oid`.
    pub committed_at_epoch_ms: u64,
    pub since_epoch_ms: u64,
}

impl DirectMergeStart {
    pub fn is_valid(&self) -> bool {
        !self.source_id.is_empty()
            && self.source_id.len() <= 128
            && valid_tracked_branch_name(&self.branch)
            && valid_commit_oid(&self.head_oid)
    }
}

/// The host answered that `head_oid` of `branch` does not contain the change
/// of `task_id`. It says nothing about any later head. One per Task and
/// branch.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct DirectMergeAbsence {
    pub task_id: String,
    pub branch: String,
    pub head_oid: String,
    pub asked_at_epoch_ms: u64,
}

impl DirectMergeAbsence {
    pub fn is_valid(&self) -> bool {
        !self.task_id.is_empty()
            && self.task_id.len() <= 128
            && valid_tracked_branch_name(&self.branch)
            && valid_commit_oid(&self.head_oid)
    }
}

/// The host answered that carrier `carrier_number` into `base_branch` did not
/// carry the change of `task_id`. Kept so the pair is never asked again.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PullRequestCarrierDecision {
    pub task_id: String,
    pub base_branch: String,
    pub carrier_number: u64,
}

impl PullRequestCarrierDecision {
    pub fn is_valid(&self) -> bool {
        !self.task_id.is_empty()
            && self.task_id.len() <= 128
            && valid_tracked_branch_name(&self.base_branch)
            && self.carrier_number > 0
    }
}

/// The first seven hex digits of a commit, as a dashboard shows it.
pub fn short_commit_oid(oid: &str) -> &str {
    oid.get(..7).unwrap_or(oid)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OID: &str = "0123456789abcdef0123456789abcdef01234567";

    fn landing() -> TaskLanding {
        TaskLanding {
            task_id: "task-1".into(),
            branch: "development".into(),
            commit_oid: OID.into(),
            pull_request_number: Some(7),
            landed_at_epoch_ms: 1_000,
            before_followed: false,
        }
    }

    #[test]
    fn landings_need_a_plain_branch_a_full_commit_and_a_pull_request() {
        assert!(landing().is_valid());
        let mut bad = landing();
        bad.commit_oid = OID.to_uppercase();
        assert!(!bad.is_valid());
        let mut bad = landing();
        bad.branch = "refs/heads/main".into();
        assert!(!bad.is_valid());
        let mut bad = landing();
        bad.pull_request_number = Some(0);
        assert!(!bad.is_valid());
        let mut bad = landing();
        bad.before_followed = true;
        assert!(!bad.is_valid());
        bad.pull_request_number = None;
        assert!(bad.is_valid());
        assert_eq!(short_commit_oid(OID), "0123456");
        let decision = PullRequestCarrierDecision {
            task_id: "task-1".into(),
            base_branch: "master".into(),
            carrier_number: 9,
        };
        assert!(decision.is_valid());
    }

    #[test]
    fn a_direct_merge_moves_the_commits_of_the_last_pull_request_on() {
        let at = |branch: &str, number, at| TaskLanding {
            branch: branch.into(),
            pull_request_number: number,
            landed_at_epoch_ms: at,
            ..landing()
        };
        let landings = [
            at("development", Some(7), 1),
            at("staging", Some(8), 2),
            at("main", None, 3),
            at("live", None, 4),
        ];
        let commits_of = |branch| {
            TaskLanding::with_commits_of(landings.iter(), branch)
                .map(|landing| landing.branch.as_str())
        };
        assert_eq!(commits_of("development"), Some("development"));
        assert_eq!(commits_of("main"), Some("staging"));
        assert_eq!(commits_of("live"), Some("staging"));
        assert_eq!(commits_of("other"), None);
    }
}
