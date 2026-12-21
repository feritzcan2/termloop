//! What happens to an unattended evaluator, a fresh evaluator of a Task
//! imported from a pull request, that ends without a verdict. Nobody watches
//! such a Task, so instead of waiting to start another evaluator on the step's
//! next retry, the step is recorded as blocked on something TermLoop cannot
//! read. The Steward is told once, the evaluator Session is reaped by the
//! ordinary sweep, and a repeated blocked answer backs off like any other.

use serde_json::Value;

use crate::CoreRuntime;
use crate::companion_integrations::playbook_runtime::StewardStepVerdict;
use termloop_domain::{PlaybookStepVerdict, PlaybookWaitingOn, PlaybookWaitingOnKind};

pub(super) const EVALUATOR_DID_NOT_START: &str = "The Playbook evaluator could not start, so nobody checked this step. A person should look at it; TermLoop checks it again later.";
const EVALUATOR_EXITED: &str = "The Playbook evaluator exited without reporting a verdict, so nobody checked this step. A person should look at it; TermLoop checks it again later.";
const EVALUATOR_MISSED_DEADLINE: &str = "The Playbook evaluator reported no verdict before its deadline and was stopped, so nobody checked this step. A person should look at it; TermLoop checks it again later.";

impl CoreRuntime {
    pub(crate) fn mark_unattended_playbook_evaluation(&mut self, check_id: &str) {
        if let Some(evaluation) = self.playbook_evaluation.evaluations.get_mut(check_id) {
            evaluation.unattended = true;
        }
    }

    /// The blocked verdicts recorded for stuck unattended evaluators since
    /// the last call, each with its Project, so the server can wake the
    /// Steward and refresh projections as for a reported verdict.
    pub fn take_unattended_evaluation_verdicts(&mut self) -> Vec<(String, Value)> {
        std::mem::take(&mut self.playbook_evaluation.unattended_verdicts)
    }

    /// Blocks the step of every unattended evaluation whose evaluator exited
    /// or reached its claim's deadline while the claim is still current. A
    /// claim already gone leaves the evaluation to the ordinary sweep.
    pub(super) fn block_stuck_unattended_evaluations(&mut self, now: u64) {
        let stuck = self
            .playbook_evaluation
            .evaluations
            .iter()
            .filter(|(_, evaluation)| evaluation.unattended && !evaluation.report_rejected)
            .filter_map(|(id, evaluation)| {
                let exited = self.store.sessions().iter().any(|session| {
                    session.id == evaluation.session_id
                        && (session.lifecycle_state != "running"
                            || session.runtime_epoch != evaluation.runtime_epoch)
                });
                if exited {
                    Some((id.clone(), EVALUATOR_EXITED))
                } else if now >= evaluation.capability.deadline_epoch_ms {
                    Some((id.clone(), EVALUATOR_MISSED_DEADLINE))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        for (id, evidence) in stuck {
            self.block_unattended_evaluation(&id, evidence);
        }
    }

    /// Records the step of this unattended evaluation as blocked and retires
    /// the evaluation, through the same verdict path a reported verdict
    /// takes. `None`, changing nothing, when the evaluation is not unattended
    /// or its claim no longer accepts a verdict; the caller then falls back to
    /// the ordinary handling.
    pub(super) fn block_unattended_evaluation(
        &mut self,
        check_id: &str,
        evidence: &str,
    ) -> Option<Value> {
        let evaluation = self
            .playbook_evaluation
            .evaluations
            .get(check_id)
            .filter(|evaluation| evaluation.unattended)
            .cloned()?;
        let now = termloop_platform::current_epoch_ms();
        self.validate_playbook_evaluation(&evaluation, now).ok()?;
        let result = self
            .apply_playbook_step_verdicts(
                &evaluation.capability,
                vec![StewardStepVerdict {
                    task_id: evaluation.task_id.clone(),
                    verdict: PlaybookStepVerdict::Blocked,
                    evidence: evidence.to_owned(),
                    due_in_seconds: None,
                    waiting_on: Some(PlaybookWaitingOn {
                        kind: PlaybookWaitingOnKind::Other,
                        reference: None,
                        watch_id: None,
                    }),
                }],
                termloop_platform::generate_opaque_id(),
                now,
            )
            .ok()?;
        self.playbook_evaluation.evaluations.remove(check_id);
        self.mcp_authorizer.remove(&evaluation.session_id);
        self.pending_agent_forks.remove(&evaluation.session_id);
        self.playbook_evaluation
            .unattended_verdicts
            .push((evaluation.capability.project_id.clone(), result));
        // The claim is answered, so its routing result is idle, as for any
        // finished claim.
        Some(serde_json::json!({"status": "idle"}))
    }
}
