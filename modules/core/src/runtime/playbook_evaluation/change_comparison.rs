//! The run that compares a change's two pull requests, for a "reached branch"
//! step the code alone cannot decide. It is an ordinary unattended evaluation
//! of that step with another question: its claim names the two commits, and
//! its answer is kept for exactly these two (see
//! `task_source::change_pull_requests`).

use serde_json::{Value, json};
use termloop_domain::{
    PlaybookDeterministicCheckKind, PlaybookDeterministicFallback, PlaybookStepEvaluator,
};

use crate::companion_integrations::tracker_runtime::{StewardRoutineClaim, TrackerCheckCapability};
use crate::task_source::{ChangePair, LaterPullRequest};
use crate::{CoreError, CoreRuntime};

/// Where an assignment carries its two pull requests.
const COMPARISON: &str = "comparison";
/// How long a step waits whose pull requests moved while it was routed.
const MOVED_RETRY_MS: u64 = 60_000;

/// The two pull requests this assignment compares, when it does.
pub(crate) fn pair_of(assignment: &Value) -> Option<ChangePair> {
    serde_json::from_value(assignment["step"].get(COMPARISON)?.clone()).ok()
}

impl CoreRuntime {
    fn claimed_later_pull_request(&self, capability: &TrackerCheckCapability) -> LaterPullRequest {
        let branch = self
            .claimed_step_milestone(capability)
            .and_then(|milestone| milestone.deterministic_check.as_ref())
            .filter(|check| check.kind == PlaybookDeterministicCheckKind::ChangeReachedBranch)
            .and_then(|check| check.base_branch.as_deref());
        if self.is_step_trial(&capability.check_id) {
            return LaterPullRequest::None;
        }
        match (self.claimed_step_task_id(capability), branch) {
            (Some(task_id), Some(branch))
                if !self
                    .store
                    .task_landings()
                    .iter()
                    .any(|landing| landing.task_id == task_id && landing.branch == branch) =>
            {
                self.later_pull_request(&task_id, branch)
            }
            _ => LaterPullRequest::None,
        }
    }

    /// The two pull requests the claimed step has to have compared now.
    pub(super) fn claimed_change_pair(
        &self,
        capability: &TrackerCheckCapability,
    ) -> Option<ChangePair> {
        match self.claimed_later_pull_request(capability) {
            LaterPullRequest::NeedsComparison(pair) => Some(pair),
            _ => None,
        }
    }

    /// Makes a claim about a change's later pull request the question which
    /// two pull requests to compare. `false` when there is nothing for an
    /// agent to answer: the claim is given back, and the step is decided
    /// again from what is recorded.
    pub fn ask_change_comparison(
        &mut self,
        claim: &mut StewardRoutineClaim,
    ) -> Result<bool, CoreError> {
        let Some(capability) = claim.capability.clone() else {
            return Ok(true);
        };
        if self.hand_back_off_change(&capability) {
            claim.result = json!({"status": "idle"});
            return Ok(false);
        }
        if pair_of(&claim.result).is_some() {
            return Ok(true);
        }
        let pair = match self.claimed_later_pull_request(&capability) {
            LaterPullRequest::None => return Ok(true),
            LaterPullRequest::NeedsComparison(pair) => pair,
            _ => {
                self.postpone_playbook_step(
                    &capability,
                    termloop_platform::current_epoch_ms().saturating_add(MOVED_RETRY_MS),
                );
                claim.result = json!({"status": "idle"});
                return Ok(false);
            }
        };
        let rule = comparison_rule(&pair, None, None)?;
        let Some(step) = claim.result["step"].as_object_mut() else {
            return Ok(true);
        };
        step.insert(COMPARISON.into(), json!(pair));
        step.insert("completeWhen".into(), rule.into());
        // Neither is an answer to this question.
        step.remove("rewind");
        step.remove("onNo");
        self.mark_step_evaluation(
            &capability,
            PlaybookStepEvaluator::Routine,
            Some(PlaybookDeterministicFallback::ChangeComparison),
        );
        Ok(true)
    }

    /// The claim with where each change begins, known once its workspace is.
    pub(crate) fn with_compared_bases(
        &self,
        claim: &StewardRoutineClaim,
    ) -> Result<StewardRoutineClaim, CoreError> {
        let mut claim = claim.clone();
        if let Some(pair) = pair_of(&claim.result)
            && let Some(capability) = &claim.capability
            && let Some((prepared, _)) = self.evaluation_workspace(&capability.check_id)
        {
            claim.result["step"]["completeWhen"] = comparison_rule(
                &pair,
                prepared.workspace.compared_base_commit.as_deref(),
                prepared.workspace.base_commit.as_deref(),
            )?
            .into();
        }
        Ok(claim)
    }
}

fn comparison_rule(
    pair: &ChangePair,
    first_base: Option<&str>,
    second_base: Option<&str>,
) -> Result<String, CoreError> {
    termloop_invocation::playbook_change_comparison_rule(
        &termloop_invocation::PlaybookChangeComparison {
            first_number: pair.first_number,
            first_head: &pair.first_head_oid,
            first_base,
            second_number: pair.second_number,
            second_head: &pair.second_head_oid,
            second_base,
            target_branch: &pair.target_branch,
        },
    )
    .map_err(|_| CoreError::TrackerReportStale)
}
