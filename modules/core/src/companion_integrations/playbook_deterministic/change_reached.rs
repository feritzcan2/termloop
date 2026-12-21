//! The "change reached branch" check.
//!
//! A pull-request Task Source records where each of its Tasks' changes landed
//! (see `task_source::pull_request_landing`). This check reads those landings:
//! nothing is asked of the Git host while the step is decided, so a merge
//! type or a missing local fetch never changes the answer.

use super::DeterministicDecision;
use crate::CoreRuntime;
use termloop_domain::{
    IssueLinkProvider, PlaybookDeterministicFallback as Fallback, TaskLanding, short_commit_oid,
};

impl CoreRuntime {
    pub(super) fn change_reached_decision(
        &self,
        task_id: &str,
        branch: Option<&str>,
    ) -> DeterministicDecision {
        let own_pull_request = self
            .store
            .issue_links()
            .iter()
            .find(|link| link.task_id == task_id && link.provider == IssueLinkProvider::PullRequest)
            .and_then(|link| link.external_id.as_deref()?.parse::<u64>().ok());
        let landing = branch.and_then(|branch| {
            self.store
                .task_landings()
                .iter()
                .find(|landing| landing.task_id == task_id && landing.branch == branch)
        });
        decide_change_reached(branch, own_pull_request, landing)
    }
}

/// Passed when the Task's change has a landing on `branch`, Waiting while it
/// has none. A Task no pull-request source follows has no landings to read,
/// so its step goes to the Routine. Pure.
pub(crate) fn decide_change_reached(
    branch: Option<&str>,
    own_pull_request: Option<u64>,
    landing: Option<&TaskLanding>,
) -> DeterministicDecision {
    let (Some(branch), Some(own)) = (branch, own_pull_request) else {
        return DeterministicDecision::Fallback(Fallback::UnsupportedRepository);
    };
    match landing {
        Some(landing) if landing.pull_request_number == own => {
            DeterministicDecision::Passed(super::bounded_evidence(format!(
                "PR #{own} merged into {branch} as {}.",
                short_commit_oid(&landing.commit_oid)
            )))
        }
        Some(landing) => DeterministicDecision::Passed(super::bounded_evidence(format!(
            "The change of PR #{own} reached {branch} as {} with PR #{}.",
            short_commit_oid(&landing.commit_oid),
            landing.pull_request_number
        ))),
        None => DeterministicDecision::Waiting(super::bounded_evidence(format!(
            "The change of PR #{own} has not reached {branch} yet."
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OID: &str = "abcdef0123456789abcdef0123456789abcdef01";

    fn landing(number: u64) -> TaskLanding {
        TaskLanding {
            task_id: "task-1".into(),
            branch: "master".into(),
            commit_oid: OID.into(),
            pull_request_number: number,
            landed_at_epoch_ms: 1,
        }
    }

    #[test]
    fn passes_with_a_landing_and_waits_without_one() {
        assert_eq!(
            decide_change_reached(Some("master"), Some(7), Some(&landing(7))),
            DeterministicDecision::Passed("PR #7 merged into master as abcdef0.".into())
        );
        assert_eq!(
            decide_change_reached(Some("master"), Some(7), Some(&landing(12))),
            DeterministicDecision::Passed(
                "The change of PR #7 reached master as abcdef0 with PR #12.".into()
            )
        );
        assert_eq!(
            decide_change_reached(Some("master"), Some(7), None),
            DeterministicDecision::Waiting(
                "The change of PR #7 has not reached master yet.".into()
            )
        );
    }

    #[test]
    fn a_task_without_a_pull_request_or_branch_goes_to_the_routine() {
        assert_eq!(
            decide_change_reached(Some("master"), None, None),
            DeterministicDecision::Fallback(Fallback::UnsupportedRepository)
        );
        assert_eq!(
            decide_change_reached(None, Some(7), Some(&landing(7))),
            DeterministicDecision::Fallback(Fallback::UnsupportedRepository)
        );
    }
}
