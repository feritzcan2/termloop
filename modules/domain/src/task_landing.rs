//! Where a pull-request Task's change currently is.
//!
//! A Task is one change. When its own pull request merges, the change lands on
//! that pull request's base branch at the commit the host reports as the merge
//! result (a merge commit, the squash commit, or the last rebased commit).
//! A promotion pull request between tracked branches (a carrier) then moves
//! the change on to the next branch, landing it at the carrier's merge result.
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
    /// The merge result on `branch`, full lowercase hex.
    pub commit_oid: String,
    /// The pull request whose merge put the change on `branch`: the Task's
    /// own pull request or a carrier.
    pub pull_request_number: u64,
    /// When that pull request merged, as the host reported it.
    pub landed_at_epoch_ms: u64,
}

impl TaskLanding {
    pub fn is_valid(&self) -> bool {
        !self.task_id.is_empty()
            && self.task_id.len() <= 128
            && valid_tracked_branch_name(&self.branch)
            && valid_commit_oid(&self.commit_oid)
            && self.pull_request_number > 0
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
            pull_request_number: 7,
            landed_at_epoch_ms: 1_000,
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
        bad.pull_request_number = 0;
        assert!(!bad.is_valid());
        assert_eq!(short_commit_oid(OID), "0123456");
        let decision = PullRequestCarrierDecision {
            task_id: "task-1".into(),
            base_branch: "master".into(),
            carrier_number: 9,
        };
        assert!(decision.is_valid());
    }
}
