//! What happens to an unattended evaluator, a fresh evaluator of a Task
//! imported from a pull request, that ends without a verdict. Nobody watches
//! such a Task, so instead of waiting to start another evaluator on the step's
//! next retry, the step is recorded as blocked on something TermLoop cannot
//! read. The Steward is told once, the evaluator Session is reaped by the
//! ordinary sweep, and a repeated blocked answer backs off like any other.

use serde_json::Value;

use crate::CoreRuntime;
use termloop_domain::PlaybookStepVerdict;

/// How each of these ends.
const CHECKED_AGAIN: &str = "; TermLoop checks it again later.";
pub(super) const EVALUATOR_DID_NOT_START: &str = "The Playbook evaluator could not start, so nobody checked this step. The server log says why. A person should look at it; TermLoop checks it again later.";
const EVALUATOR_EXITED: &str = "The Playbook evaluator exited without reporting a verdict, so nobody checked this step. A person should look at it; TermLoop checks it again later.";
const EVALUATOR_MISSED_DEADLINE: &str = "The Playbook evaluator reported no verdict before its deadline and was stopped, so nobody checked this step. A person should look at it; TermLoop checks it again later.";
/// Published as is, possibly to a public pull request, so it names no
/// terminal contents, path, or account.
const EVALUATOR_NEVER_STARTED: &str = "The Playbook evaluator agent did not start working and was stopped, so nobody checked this step. It is probably waiting at a prompt nobody can answer, such as folder trust, sign-in, subscription, or approval. An admin should run termloopctl agent status and check that the agent trusts the Project folder on the server; TermLoop checks it again later.";
/// A headless evaluator asks nobody anything, folder trust included; what
/// still stops it before work is the agent account.
const HEADLESS_EVALUATOR_NEVER_STARTED: &str = "The Playbook evaluator agent did not start working and was stopped, so nobody checked this step. Its agent account is probably not signed in or has no usable subscription. An admin should run termloopctl agent status on the server; TermLoop checks it again later.";
const HEADLESS_EVALUATOR_FAILED: &str = "The Playbook evaluator agent stopped with an error before reporting a verdict, so nobody checked this step. This is usually a sign-in or subscription problem with the agent account the server uses. An admin should run termloopctl agent status on the server; TermLoop checks it again later.";

/// How long an unattended evaluator may take from its workspace to its first
/// sign of work: a turn observed running, or its read of the step. Startup
/// and the initial prompt take seconds; a provider stopped at a first-run,
/// sign-in, or approval prompt never gets there.
pub(crate) const EVALUATOR_START_BOUND_MS: u64 = 120_000;

impl CoreRuntime {
    /// Records that an evaluator Session is inside a turn. Status comes from
    /// hooks and provider facts only, never from terminal text.
    pub(crate) fn observe_playbook_evaluator_turn(
        &mut self,
        session_id: &str,
        runtime_epoch: u64,
        state: termloop_agents::AgentState,
    ) {
        if !crate::turn_is_running(state) {
            return;
        }
        for evaluation in self.playbook_evaluation.evaluations.values_mut() {
            if evaluation.session_id == session_id && evaluation.runtime_epoch == runtime_epoch {
                evaluation.started = true;
            }
        }
    }

    /// When the next unattended evaluator that has shown no sign of work
    /// reaches its start bound, so the deadline loop wakes for it. Bounds
    /// already passed are left to the loop's ordinary cadence.
    pub(crate) fn next_unattended_evaluator_start_bound_epoch_ms(&self) -> Option<u64> {
        let now = termloop_platform::current_epoch_ms();
        self.playbook_evaluation
            .evaluations
            .values()
            .filter(|evaluation| evaluation.unattended && !evaluation.has_started())
            .map(|evaluation| {
                evaluation
                    .could_start_at_epoch_ms
                    .saturating_add(EVALUATOR_START_BOUND_MS)
            })
            .filter(|bound| *bound > now)
            .min()
    }

    pub(crate) fn mark_unattended_playbook_evaluation(
        &mut self,
        check_id: &str,
        session_id: &str,
        headless: bool,
        facts: Option<super::unchanged::AnswerFacts>,
    ) {
        let ready_at = self.occupy_evaluation_workspace(check_id, session_id);
        if let Some(evaluation) = self.playbook_evaluation.evaluations.get_mut(check_id) {
            evaluation.unattended = true;
            evaluation.headless = headless;
            evaluation.facts = facts;
            if let Some(ready_at) = ready_at {
                evaluation.could_start_at_epoch_ms = ready_at;
            }
        }
    }

    /// Keeps how an evaluator's process ended, so a headless run that failed
    /// can say so instead of only that it ended.
    pub(crate) fn note_playbook_evaluator_exit(
        &mut self,
        session_id: &str,
        runtime_epoch: u64,
        exit_code: u32,
    ) {
        for evaluation in self.playbook_evaluation.evaluations.values_mut() {
            if evaluation.session_id == session_id && evaluation.runtime_epoch == runtime_epoch {
                evaluation.exit_code = Some(exit_code);
            }
        }
    }

    /// The blocked verdicts recorded for stuck unattended evaluators since
    /// the last call, each with its Project, so the server can wake the
    /// Steward and refresh projections as for a reported verdict.
    pub fn take_unattended_evaluation_verdicts(&mut self) -> Vec<(String, Value)> {
        std::mem::take(&mut self.playbook_evaluation.unattended_verdicts)
    }

    /// Waiting for the engine's memory costs a run no time, so its check is
    /// due that much later.
    pub(crate) fn give_back_waited_time(&mut self) {
        let evaluation = &mut self.playbook_evaluation;
        let mut later = Vec::new();
        for (id, evaluated) in &mut evaluation.evaluations {
            let lease = evaluation.workspaces.leases.get(id);
            let container = lease.and_then(|lease| lease.container.as_ref());
            let Some(ends_at) = container.map(|container| container.ends_at_epoch_ms()) else {
                continue;
            };
            if ends_at > evaluated.capability.deadline_epoch_ms {
                evaluated.capability.deadline_epoch_ms = ends_at;
                later.push(evaluated.capability.clone());
            }
        }
        for capability in later {
            self.set_check_deadline(&capability, capability.deadline_epoch_ms);
        }
    }

    /// Blocks the step of every unattended evaluation whose evaluator exited,
    /// showed no sign of work within its start bound, or reached its claim's
    /// deadline while the claim is still current. A claim already gone leaves
    /// the evaluation to the ordinary sweep.
    pub(super) fn block_stuck_unattended_evaluations(&mut self, now: u64) {
        self.give_back_waited_time();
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
                let start_bound = evaluation
                    .could_start_at_epoch_ms
                    .saturating_add(EVALUATOR_START_BOUND_MS);
                if exited {
                    let failed =
                        evaluation.headless && evaluation.exit_code.is_some_and(|code| code != 0);
                    Some((
                        id.clone(),
                        if failed {
                            HEADLESS_EVALUATOR_FAILED
                        } else {
                            EVALUATOR_EXITED
                        },
                    ))
                } else if !evaluation.has_started() && now >= start_bound {
                    Some((
                        id.clone(),
                        if evaluation.headless {
                            HEADLESS_EVALUATOR_NEVER_STARTED
                        } else {
                            EVALUATOR_NEVER_STARTED
                        },
                    ))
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
        if self.end_step_trial_evaluation(check_id, &without_later_check(evidence)) {
            return Some(serde_json::json!({"status": "idle"}));
        }
        let now = termloop_platform::current_epoch_ms();
        self.validate_playbook_evaluation(&evaluation, now).ok()?;
        let result = self
            .record_technical_error(
                &evaluation.capability,
                &evaluation.task_id,
                PlaybookStepVerdict::Blocked,
                evidence.to_owned(),
                None,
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

impl CoreRuntime {
    /// Ends a trial and its evaluator without an answer. Whether it was one.
    pub(super) fn end_step_trial_evaluation(&mut self, check_id: &str, evidence: &str) -> bool {
        if !self.stop_step_trial(check_id, evidence) {
            return false;
        }
        if let Some(evaluation) = self.playbook_evaluation.evaluations.remove(check_id) {
            self.mcp_authorizer.remove(&evaluation.session_id);
            self.pending_agent_forks.remove(&evaluation.session_id);
        }
        true
    }
}

/// Nobody comes back to a trial by itself.
fn without_later_check(evidence: &str) -> std::borrow::Cow<'_, str> {
    evidence
        .strip_suffix(CHECKED_AGAIN)
        .map_or(evidence.into(), |evidence| format!("{evidence}.").into())
}

impl super::PlaybookEvaluation {
    /// Whether the evaluator has shown a sign of work: a turn observed
    /// running, or its read of the step through its MCP role.
    fn has_started(&self) -> bool {
        self.started || self.read
    }
}
