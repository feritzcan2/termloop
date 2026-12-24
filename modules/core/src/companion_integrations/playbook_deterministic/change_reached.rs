//! The "change reached branch" check.
//!
//! A pull-request Task Source records where each of its Tasks' changes landed
//! (see `task_source::pull_request_landing`). This check reads those landings:
//! nothing is asked of the Git host while the step is decided, so a merge
//! type or a missing local fetch never changes the answer.

use serde_json::Value;
use termloop_domain::{
    ChangeComparison, ChangeComparisonResult, PlaybookDeterministicFallback as Fallback,
    PlaybookGateKind, PlaybookMilestone, PlaybookStepVerdict, TaskLanding, short_commit_oid,
};

use super::DeterministicDecision;
use crate::companion_integrations::playbook_runtime::{StewardStepVerdict, plain_evidence};
use crate::companion_integrations::tracker_runtime::TrackerCheckCapability;
use crate::task_source::{ChangePair, LaterPullRequest};
use crate::{CoreError, CoreRuntime};

impl CoreRuntime {
    pub(super) fn change_reached_decision(
        &self,
        task_id: &str,
        branch: Option<&str>,
    ) -> DeterministicDecision {
        let own_pull_request = self.own_pull_request_number(task_id);
        let landing = branch.and_then(|branch| {
            self.store
                .task_landings()
                .iter()
                .find(|landing| landing.task_id == task_id && landing.branch == branch)
        });
        let decision = decide_change_reached(branch, own_pull_request, landing);
        let Some((own, branch)) = own_pull_request.zip(branch) else {
            return decision;
        };
        match (decision, landing) {
            // What made two different pull requests one change is said.
            (DeterministicDecision::Passed(evidence), Some(landing)) => {
                let compared = self
                    .store
                    .task_change_pull_requests()
                    .iter()
                    .find(|record| {
                        record.task_id == task_id
                            && Some(record.number) == landing.pull_request_number
                    })
                    .filter(|record| !record.whole_change)
                    .and_then(|record| record.comparison.as_ref())
                    .filter(|comparison| comparison.result == ChangeComparisonResult::Same);
                DeterministicDecision::Passed(match compared {
                    Some(comparison) => super::bounded_evidence(format!(
                        "{evidence} {}",
                        said_by_comparison(comparison)
                    )),
                    None => evidence,
                })
            }
            (DeterministicDecision::Waiting(evidence), _) => {
                if let Some(target) = self
                    .pull_request_past_branch(task_id, branch)
                    .filter(|_| !self.task_has_independent_lines(task_id))
                {
                    return DeterministicDecision::Passed(super::bounded_evidence(format!(
                        "PR #{own} goes straight to {target}, so there is no merge into {branch} to wait for."
                    )));
                }
                decide_later_pull_request(own, branch, &self.later_pull_request(task_id, branch))
                    .unwrap_or(DeterministicDecision::Waiting(evidence))
            }
            (decision, _) => decision,
        }
    }

    /// The answer of a step that asks about a landing this change never has.
    pub(super) fn passed_over_decision(
        &self,
        project_id: &str,
        task_id: &str,
        step: &PlaybookMilestone,
    ) -> Option<DeterministicDecision> {
        if super::landing_check(step.deterministic_check.as_ref()) {
            return None;
        }
        let (branch, target) = self.pull_request_past_step(project_id, task_id, step)?;
        let own = self.own_pull_request_number(task_id)?;
        Some(DeterministicDecision::Passed(super::bounded_evidence(
            format!(
                "PR #{own} goes straight to {target}, so it never lands on {branch} and there is nothing to check there."
            ),
        )))
    }

    /// The branch `step` is about and the later one the Task's pull request
    /// goes straight to, when it goes past the step's.
    ///
    /// A step is about the last branch a step before it waits for, exactly as
    /// for the commit its agent would judge; one that reads a branch of its
    /// own has to be passed there too. A step that needs a named person is
    /// never passed: that approval is not TermLoop's to give.
    ///
    /// Independent lines pass over nothing: the line of a branch the change
    /// does not go to is simply not started.
    pub(crate) fn pull_request_past_step(
        &self,
        project_id: &str,
        task_id: &str,
        step: &PlaybookMilestone,
    ) -> Option<(String, String)> {
        if self.task_has_independent_lines(task_id) {
            return None;
        }
        let own = step
            .deterministic_check
            .as_ref()
            .and_then(|check| check.base_branch.as_deref());
        let branch = if super::landing_check(step.deterministic_check.as_ref()) {
            own?
        } else if step.gate == PlaybookGateKind::Human {
            return None;
        } else {
            self.store
                .playbook_for_project(project_id)?
                .last_awaited_branch_before(&step.id)?
        };
        if let Some(own) = own.filter(|own| *own != branch) {
            self.pull_request_past_branch(task_id, own)?;
        }
        let target = self.pull_request_past_branch(task_id, branch)?;
        Some((branch.to_owned(), target))
    }

    /// Keeps what an agent found for the two pull requests of its claim and
    /// records what the step now says. The agent's word is never the step's
    /// own answer: the same rules decide as without it.
    pub(crate) fn finish_change_comparison(
        &mut self,
        capability: &TrackerCheckCapability,
        task_id: &str,
        pair: &ChangePair,
        verdict: PlaybookStepVerdict,
        evidence: String,
        now_epoch_ms: u64,
    ) -> Result<Value, CoreError> {
        let result = match verdict {
            PlaybookStepVerdict::Passed => ChangeComparisonResult::Same,
            PlaybookStepVerdict::Blocked => ChangeComparisonResult::Missing,
            PlaybookStepVerdict::Waiting => ChangeComparisonResult::Unclear,
        };
        let evidence = plain_evidence(&evidence).trim().to_owned();
        self.record_change_comparison(task_id, pair, result, evidence, now_epoch_ms)?;
        let (verdict, evidence, answered) =
            match self.change_reached_decision(task_id, Some(&pair.target_branch)) {
                DeterministicDecision::Passed(evidence) => {
                    (PlaybookStepVerdict::Passed, evidence, true)
                }
                DeterministicDecision::Settled {
                    verdict,
                    evidence,
                    answered,
                } => (verdict, evidence, answered),
                _ => return Err(CoreError::TrackerReportStale),
            };
        self.record_decided_step(
            capability,
            StewardStepVerdict {
                task_id: task_id.to_owned(),
                verdict,
                evidence,
                due_in_seconds: None,
                waiting_on: None,
            },
            answered,
            now_epoch_ms,
        )
    }
}

fn said_by_comparison(comparison: &ChangeComparison) -> String {
    format!(
        "An agent compared {} with {}: {}",
        short_commit_oid(&comparison.first_head_oid),
        short_commit_oid(&comparison.second_head_oid),
        comparison.evidence
    )
}

/// What a step says while the change has no landing on `branch`, from its
/// later pull request. `None` when there is none to say anything about. Pure.
fn decide_later_pull_request(
    own: u64,
    branch: &str,
    later: &LaterPullRequest,
) -> Option<DeterministicDecision> {
    let settled = |verdict, evidence: String, answered| {
        Some(DeterministicDecision::Settled {
            verdict,
            evidence: super::bounded_evidence(evidence),
            answered,
        })
    };
    let waiting = |evidence| settled(PlaybookStepVerdict::Waiting, evidence, true);
    match later {
        LaterPullRequest::None => None,
        LaterPullRequest::Proven {
            number,
            merged: false,
        } => waiting(format!(
            "PR #{number} brings the change of PR #{own} to {branch} and is not merged yet."
        )),
        LaterPullRequest::Proven {
            number,
            merged: true,
        } => waiting(format!(
            "PR #{number} brought the change to {branch}, but PR #{own} itself is not merged yet."
        )),
        LaterPullRequest::Unread { number } => waiting(format!(
            "PR #{number} may bring the change of PR #{own} to {branch}; TermLoop has not read its newest commits yet."
        )),
        LaterPullRequest::Reverted { number, by } => waiting(format!(
            "PR #{number} brought the change of PR #{own} to {branch}, and PR #{by} took it back."
        )),
        LaterPullRequest::NeedsComparison(_) => {
            Some(DeterministicDecision::Fallback(Fallback::ChangeComparison))
        }
        LaterPullRequest::Compared { number, comparison } => {
            let said = said_by_comparison(comparison);
            match comparison.result {
                ChangeComparisonResult::Missing => settled(
                    PlaybookStepVerdict::Blocked,
                    format!("PR #{number} does not bring all of PR #{own} to {branch}. {said}"),
                    true,
                ),
                _ => settled(
                    PlaybookStepVerdict::Blocked,
                    format!(
                        "A person has to decide whether PR #{number} brings PR #{own} to {branch}. {said}"
                    ),
                    false,
                ),
            }
        }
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
        Some(landing) => {
            let commit = short_commit_oid(&landing.commit_oid);
            DeterministicDecision::Passed(super::bounded_evidence(
                match landing.pull_request_number {
                    Some(number) if number == own => {
                        format!("PR #{own} merged into {branch} as {commit}.")
                    }
                    Some(number) => format!(
                        "The change of PR #{own} reached {branch} as {commit} with PR #{number}."
                    ),
                    None => format!(
                        "Reached {branch} by a direct merge: {commit} contains the change of PR #{own}."
                    ),
                },
            ))
        }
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
            pull_request_number: Some(number),
            landed_at_epoch_ms: 1,
            before_followed: false,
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
        let direct = TaskLanding {
            pull_request_number: None,
            ..landing(7)
        };
        assert_eq!(
            decide_change_reached(Some("master"), Some(7), Some(&direct)),
            DeterministicDecision::Passed(
                "Reached master by a direct merge: abcdef0 contains the change of PR #7.".into()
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
