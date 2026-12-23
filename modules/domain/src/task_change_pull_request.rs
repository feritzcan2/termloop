//! A change's later pull requests, when each change reaches the next branch in
//! a pull request of its own.
//!
//! A Task is one change. Its own pull request puts it on the first branch; a
//! second one, usually cherry-picked, takes it to the next. A second pull
//! request is kept here beside the Task, never as a Task of its own, with how
//! it was recognised and whether it is proven to be the same change. What is
//! proven is proven for one pair of head commits: when either pull request
//! gets a new commit, the old answer no longer counts.

use crate::{TASK_SOURCE_TRACKED_BRANCHES_MAX, valid_commit_oid, valid_tracked_branch_name};

/// Most later pull requests one Task's change keeps. One branch may see a few,
/// such as one that was closed and one that replaced it.
pub const CHANGE_PULL_REQUESTS_PER_TASK_MAX: usize = TASK_SOURCE_TRACKED_BRANCHES_MAX * 2;
/// Most unmatched pull requests one source remembers.
pub const UNMATCHED_CHANGE_PULL_REQUESTS_PER_SOURCE_MAX: usize = 50;
/// Most Tasks named as possible owners of an unmatched pull request.
pub const UNMATCHED_CHANGE_TASKS_MAX: usize = 10;
pub const CHANGE_COMPARISON_EVIDENCE_MAX_BYTES: usize = 2_048;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChangePullRequestState {
    Open,
    Merged,
    ClosedUnmerged,
}

/// How a pull request was recognised as this change, strongest first.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum ChangePullRequestMatch {
    /// `(cherry picked from commit …)` names a commit of the change. That says
    /// whose change it is; only identical patch ids prove that it is whole.
    Trailer,
    /// Its commits or its whole diff have the change's stable patch ids.
    SameCode,
    /// Both name the same ticket. Never a proof by itself.
    Ticket,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChangeComparisonResult {
    /// The same work, though the code differs.
    Same,
    /// Part of the change is not in the later pull request.
    Missing,
    /// The agent could not tell; a person decides.
    Unclear,
}

/// What one agent run found for exactly these two head commits.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ChangeComparison {
    pub first_head_oid: String,
    pub second_head_oid: String,
    pub result: ChangeComparisonResult,
    pub evidence: String,
    pub compared_at_epoch_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TaskChangePullRequest {
    pub task_id: String,
    pub number: u64,
    pub target_branch: String,
    pub state: ChangePullRequestState,
    pub head_oid: String,
    pub matched_by: ChangePullRequestMatch,
    /// The head of the Task's own pull request the match was computed for,
    /// and the head it was computed for here.
    pub matched_first_head_oid: String,
    pub matched_head_oid: String,
    /// Whether identical patch ids prove that it is the whole change.
    pub whole_change: bool,
    /// Whether the change's own merge commit was known to the match. A trailer
    /// may name that commit only once it exists.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub merge_known: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_commit_oid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_at_epoch_ms: Option<u64>,
    /// The merged pull request that took this one back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reverted_by_number: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comparison: Option<ChangeComparison>,
}

/// Whether a later pull request is proven to be its Task's change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeProof<'a> {
    /// Its code is identical.
    Matched,
    /// It is not, or that is not known; an agent compared exactly these commits.
    Compared(&'a ChangeComparison),
    /// It is not, or that is not known, and nobody compared these commits yet.
    NeedsComparison,
    /// A new commit arrived and the match was not computed again yet.
    Stale,
}

impl TaskChangePullRequest {
    pub fn is_valid(&self) -> bool {
        !self.task_id.is_empty()
            && self.task_id.len() <= 128
            && self.number > 0
            && valid_tracked_branch_name(&self.target_branch)
            && [
                &self.head_oid,
                &self.matched_first_head_oid,
                &self.matched_head_oid,
            ]
            .into_iter()
            .chain(self.merge_commit_oid.as_ref())
            .all(|oid| valid_commit_oid(oid))
            && self.comparison.as_ref().is_none_or(|comparison| {
                valid_commit_oid(&comparison.first_head_oid)
                    && valid_commit_oid(&comparison.second_head_oid)
                    && !comparison.evidence.trim().is_empty()
                    && comparison.evidence.len() <= CHANGE_COMPARISON_EVIDENCE_MAX_BYTES
            })
            // A ticket never proves anything.
            && !(self.whole_change && self.matched_by == ChangePullRequestMatch::Ticket)
    }

    /// Whether it still may take the change to its branch.
    pub fn is_live(&self) -> bool {
        self.state != ChangePullRequestState::ClosedUnmerged && self.reverted_by_number.is_none()
    }

    /// What is proven for the head the Task's own pull request has now.
    pub fn proof(&self, first_head_oid: Option<&str>) -> ChangeProof<'_> {
        let Some(first) = first_head_oid else {
            return ChangeProof::Stale;
        };
        if self.matched_first_head_oid != first || self.matched_head_oid != self.head_oid {
            return ChangeProof::Stale;
        }
        if self.whole_change {
            return ChangeProof::Matched;
        }
        self.comparison
            .as_ref()
            .filter(|comparison| {
                comparison.first_head_oid == first && comparison.second_head_oid == self.head_oid
            })
            .map_or(ChangeProof::NeedsComparison, ChangeProof::Compared)
    }

    pub fn is_proven(&self, first_head_oid: Option<&str>) -> bool {
        match self.proof(first_head_oid) {
            ChangeProof::Matched => true,
            ChangeProof::Compared(comparison) => comparison.result == ChangeComparisonResult::Same,
            ChangeProof::NeedsComparison | ChangeProof::Stale => false,
        }
    }
}

/// A pull request to a later branch that could be several changes, so it was
/// joined to none of them.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct UnmatchedChangePullRequest {
    pub source_id: String,
    pub number: u64,
    pub head_oid: String,
    /// The Tasks it could belong to.
    pub task_ids: Vec<String>,
}

impl UnmatchedChangePullRequest {
    pub fn is_valid(&self) -> bool {
        !self.source_id.is_empty()
            && self.number > 0
            && valid_commit_oid(&self.head_oid)
            && !self.task_ids.is_empty()
            && self.task_ids.len() <= UNMATCHED_CHANGE_TASKS_MAX
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const C: &str = "cccccccccccccccccccccccccccccccccccccccc";

    fn second() -> TaskChangePullRequest {
        TaskChangePullRequest {
            task_id: "task-1".into(),
            number: 12,
            target_branch: "main".into(),
            state: ChangePullRequestState::Open,
            head_oid: B.into(),
            matched_by: ChangePullRequestMatch::Ticket,
            matched_first_head_oid: A.into(),
            matched_head_oid: B.into(),
            whole_change: false,
            merge_known: false,
            merge_commit_oid: None,
            merged_at_epoch_ms: None,
            reverted_by_number: None,
            comparison: None,
        }
    }

    #[test]
    fn a_proof_holds_for_one_pair_of_head_commits() {
        let mut second = second();
        assert_eq!(second.proof(Some(A)), ChangeProof::NeedsComparison);
        second.comparison = Some(ChangeComparison {
            first_head_oid: A.into(),
            second_head_oid: B.into(),
            result: ChangeComparisonResult::Same,
            evidence: "Same work.".into(),
            compared_at_epoch_ms: 1,
        });
        assert!(second.is_proven(Some(A)));
        assert!(!second.is_proven(Some(C)));
        assert!(!second.is_proven(None));
        second.head_oid = C.into();
        assert_eq!(second.proof(Some(A)), ChangeProof::Stale);
        // Matched again for the new head, the old comparison says nothing.
        second.matched_head_oid = C.into();
        assert_eq!(second.proof(Some(A)), ChangeProof::NeedsComparison);
    }

    #[test]
    fn a_ticket_is_never_a_proof() {
        let mut second = second();
        assert!(second.is_valid());
        second.whole_change = true;
        assert!(!second.is_valid());
        second.matched_by = ChangePullRequestMatch::Trailer;
        assert!(second.is_valid());
        assert!(second.is_proven(Some(A)));
    }
}
