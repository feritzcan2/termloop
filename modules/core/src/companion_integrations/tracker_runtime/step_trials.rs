//! The checks of a step's trials that a person starts for a change.
//!
//! Where the change waits for the step's answer, the trial is the step's
//! ordinary check. Elsewhere its answer is only shown: it is a claim like any
//! other, so it is launched, watched, and ended on the way of a real check,
//! but held apart from the checks of the step's Routine. Whatever schedules,
//! counts, or shows those never sees it, and it has no answer, wait, or retry
//! of its own. Its receipt says what came of it; only one that ended before
//! its agent started is told from here.

use serde::Deserialize;
use termloop_domain::{
    PLAYBOOK_EVIDENCE_MAX_BYTES, PlaybookEvaluationOutcome as Outcome, PlaybookGateKind, TaskStatus,
};

use super::super::playbook_runtime::PlaybookStepAssignment;
use super::*;
use crate::runtime::playbook_evaluation::workspace::EvaluationWorkspaceFailure;

/// Trials of one step a client is shown, the newest.
const SHOWN_PER_STEP: usize = 5;

pub(crate) const STEP_TRIAL_CHANGED: &str =
    "The step or the pull request changed meanwhile, so this trial stopped. Run it again.";

pub(super) struct StepTrial {
    routine_id: String,
    check: ActiveTrackerCheck,
    /// Why no agent started, and when that was known.
    failure: Option<(String, u64)>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RunTrial {
    project_id: String,
    task_id: String,
    milestone_id: String,
    expected_revision: Option<u64>,
}

impl TrackerRuntimeState {
    fn running_trial(&self, routine_id: &str, check_id: &str) -> Option<&StepTrial> {
        self.step_trials
            .get(check_id)
            .filter(|trial| trial.failure.is_none() && trial.routine_id == routine_id)
    }

    pub(super) fn trial_check(
        &self,
        routine_id: &str,
        check_id: &str,
    ) -> Option<&ActiveTrackerCheck> {
        self.running_trial(routine_id, check_id)
            .map(|trial| &trial.check)
    }

    pub(super) fn trial_check_mut(&mut self, check_id: &str) -> Option<&mut ActiveTrackerCheck> {
        self.step_trials
            .get_mut(check_id)
            .map(|trial| &mut trial.check)
    }

    /// When a trial needs the server: at once for one nobody took yet, and
    /// at the deadline of one that is only shown. One already passed is left to
    /// the loop's ordinary cadence.
    pub(super) fn trial_due_epoch_ms(&self) -> impl Iterator<Item = u64> {
        let now = termloop_platform::current_epoch_ms();
        let requested = self
            .requested_trials
            .iter()
            .filter_map(|claim| Some(claim.capability.as_ref()?.claimed_at_epoch_ms));
        let running = self.step_trials.values().filter_map(move |trial| {
            Some(trial.check.deadline_epoch_ms)
                .filter(|deadline| trial.failure.is_none() && *deadline > now)
        });
        requested.chain(running)
    }

    pub(super) fn retain_trials(&mut self, routine_exists: impl Fn(&str) -> bool) {
        self.step_trials
            .retain(|_, trial| routine_exists(&trial.routine_id));
        self.requested_trials.retain(|claim| {
            let capability = claim.capability.as_ref();
            capability.is_some_and(|capability| routine_exists(&capability.tracker_id))
        });
    }
}

impl CoreRuntime {
    /// Runs the trial of the agent that answers a step, with this change and
    /// now. Decided here, whether its answer counts: only where the change
    /// waits for it. A check that already runs for it becomes the trial.
    pub(crate) fn try_playbook_step(&mut self, params: Value) -> Result<Value, CoreError> {
        let params: RunTrial = serde_json::from_value(params)
            .map_err(|_| CoreError::InvalidParams("step of a trial".into()))?;
        if params
            .expected_revision
            .is_some_and(|revision| revision != self.store.revision())
        {
            return Err(CoreError::RevisionConflict);
        }
        if !self.store.tasks().iter().any(|task| {
            task.id == params.task_id
                && task.project_id == params.project_id
                && task.status == TaskStatus::Open
                && task.archived_at_epoch_ms.is_none()
        }) {
            return Err(CoreError::NotFound);
        }
        let step = self
            .step_assignment_for_trial(&params.project_id, &params.milestone_id, &params.task_id)
            .ok_or(CoreError::NotFound)?;
        if step.milestone.gate != PlaybookGateKind::Automatic
            || step.milestone.deterministic_check.is_some()
        {
            return Err(CoreError::InvalidParams(
                "no agent answers this step, so it has no trial".into(),
            ));
        }
        if !self.task_is_pull_request_import(&params.task_id) {
            return Err(CoreError::InvalidParams(
                "a trial needs a pull request".into(),
            ));
        }
        self.require_change_is_on(&params.task_id)?;
        Self::require_no_trial_at_work(&step.milestone, None)?;
        // One of an earlier question of the step may still run.
        let of_this_step = |trial: &StepTrial| {
            trial.check.step_milestone_id.as_deref() == Some(params.milestone_id.as_str())
        };
        self.tracker_runtime
            .step_trials
            .retain(|_, trial| !of_this_step(trial) || trial.failure.is_none());
        if self.tracker_runtime.step_trials.values().any(of_this_step) {
            return Err(CoreError::InvalidParams(
                "a trial of this is at work right now".into(),
            ));
        }
        let routine = self
            .tracker_configuration(&step.milestone.routine_id)
            .ok_or(CoreError::NotFound)?;
        let waits_for_it = self
            .askable_step_assignment(&routine.id, &params.task_id)
            .filter(|_| {
                routine.enabled
                    && self.playbook_automation_covers_task(&params.project_id, &params.task_id)
            });
        let counts = waits_for_it.is_some();
        // No earlier answer stands in for the one a person asked for.
        self.forget_answered_steps(std::slice::from_ref(&params.task_id));
        let running = self
            .current_step_checks(&routine.id)
            .into_iter()
            .find(|check| {
                counts && self.claimed_step_task_id(check).as_ref() == Some(&params.task_id)
            });
        let is_running = running.is_some();
        let check_id = running.map_or_else(termloop_platform::generate_opaque_id, |check| {
            check.check_id
        });
        self.begin_trial_by_hand(
            &params.project_id,
            &params.milestone_id,
            None,
            &check_id,
            &params.task_id,
            !counts,
        )?;
        if !is_running {
            let step = waits_for_it.unwrap_or(step);
            self.request_trial_check(&check_id, &routine, &step, counts);
        }
        Ok(json!({
            "trialId": check_id,
            "counts": counts,
            "stateRevision": self.store.revision(),
        }))
    }

    fn tracker_configuration(&self, routine_id: &str) -> Option<TrackerConfiguration> {
        let mut routines = self.store.tracker_configurations().iter();
        routines.find(|routine| routine.id == routine_id).cloned()
    }

    /// Claims the check and leaves it for the server to start.
    fn request_trial_check(
        &mut self,
        check_id: &str,
        routine: &TrackerConfiguration,
        step: &PlaybookStepAssignment,
        counts: bool,
    ) {
        let now = termloop_platform::current_epoch_ms();
        let capability = self.step_capability(routine, check_id.to_owned(), now);
        if counts {
            self.hold_routine_check(&routine.id, &capability, Some(step));
        } else {
            let check = self.active_check(&capability, Some(step));
            self.hold_shown_check(&routine.id, check);
        }
        let claim = StewardRoutineClaim {
            result: steward_claims::assigned_routine_result(routine, &capability, now, Some(step)),
            capability: Some(capability),
        };
        self.tracker_runtime.requested_trials.push(claim);
    }

    fn hold_shown_check(&mut self, routine_id: &str, check: ActiveTrackerCheck) {
        let trial = StepTrial {
            routine_id: routine_id.to_owned(),
            check,
            failure: None,
        };
        self.tracker_runtime
            .step_trials
            .insert(trial.check.check_id.clone(), trial);
    }

    /// Runs a trial that is only shown once more, for the same change.
    pub(crate) fn show_step_check(
        &mut self,
        check_id: &str,
        project_id: &str,
        milestone_id: &str,
        task_id: &str,
    ) {
        if let Some(step) = self.step_assignment_for_trial(project_id, milestone_id, task_id)
            && let Some(routine) = self.tracker_configuration(&step.milestone.routine_id)
        {
            self.request_trial_check(check_id, &routine, &step, false);
        }
    }

    /// Whether this check is about to start or runs.
    pub(crate) fn step_check_is_claimed(&self, routine_id: &str, check_id: &str) -> bool {
        let health = self.tracker_runtime.health.get(routine_id);
        health.is_some_and(|health| health.check(check_id).is_some())
            || self
                .tracker_runtime
                .trial_check(routine_id, check_id)
                .is_some()
    }

    /// Why a trial that is only shown never came to an agent.
    pub(crate) fn step_trial_failure(&self, check_id: &str) -> Option<&str> {
        let trial = self.tracker_runtime.step_trials.get(check_id)?;
        trial.failure.as_ref().map(|(said, _)| said.as_str())
    }

    /// Lets a trial whose answer was to count go on where the change moved on
    /// or got another commit meanwhile: from now on it is only shown. The step
    /// itself is free to be asked again.
    pub(crate) fn only_show_moved_trial(&mut self, check_id: &str) {
        let Some(evaluation) = self.playbook_evaluation.evaluations.get(check_id) else {
            return;
        };
        let now = termloop_platform::current_epoch_ms();
        let Some(milestone_id) = evaluation.assignment["step"]["milestoneId"].as_str() else {
            return;
        };
        let is_by_hand = self
            .step_of(&evaluation.capability.project_id, milestone_id)
            .is_some_and(|step| {
                step.trials
                    .iter()
                    .any(|trial| trial.action.is_none() && trial.by_hand && trial.has_run(check_id))
            });
        if !is_by_hand
            || self.is_step_trial(check_id)
            || self.validate_playbook_evaluation(evaluation, now).is_ok()
        {
            return;
        }
        let evaluation = evaluation.clone();
        let capability = &evaluation.capability;
        let check = ActiveTrackerCheck {
            step_milestone_id: evaluation.assignment["step"]["milestoneId"]
                .as_str()
                .map(str::to_owned),
            step_task_id: Some(evaluation.task_id.clone()),
            ..self.active_check(capability, None)
        };
        self.hold_shown_check(&capability.tracker_id, check);
        let goes_on = self.validate_playbook_evaluation(&evaluation, now).is_ok()
            && self
                .store
                .only_show_playbook_evaluation(&self.write_authority, check_id)
                .is_ok();
        if !goes_on {
            // It ends like any other check that is no longer asked.
            self.tracker_runtime.step_trials.remove(check_id);
            return;
        }
        if let Some(health) = self.tracker_runtime.health.get_mut(&capability.tracker_id) {
            health.remove_check(check_id);
        }
        if let Some(evaluation) = self.playbook_evaluation.evaluations.get_mut(check_id) {
            evaluation.no_longer_counts();
        }
    }

    /// The trials asked for since the last call, for the server to start.
    pub fn take_requested_step_trials(&mut self) -> Vec<StewardRoutineClaim> {
        std::mem::take(&mut self.tracker_runtime.requested_trials)
    }

    /// Whether this check is only shown.
    pub(crate) fn is_step_trial(&self, check_id: &str) -> bool {
        self.tracker_runtime.step_trials.contains_key(check_id)
    }

    /// Ends a trial nobody answered. With a receipt that one tells it; the
    /// caller ends the evaluation. Whether it was a trial.
    pub(crate) fn stop_step_trial(&mut self, check_id: &str, evidence: &str) -> bool {
        if !self.is_step_trial(check_id) {
            return false;
        }
        // A receipt that cannot be written is told as interrupted once the
        // daemon starts again.
        let _ = self.interrupt_evaluation_record(check_id, Outcome::Failed, evidence);
        let has_receipt = self
            .store
            .playbook_evaluations()
            .iter()
            .any(|record| record.id == check_id);
        if has_receipt {
            self.tracker_runtime.step_trials.remove(check_id);
        } else if let Some(trial) = self.tracker_runtime.step_trials.get_mut(check_id) {
            trial.failure = Some((evidence.to_owned(), termloop_platform::current_epoch_ms()));
        }
        true
    }

    /// The same for a claim that is no longer about what was asked.
    pub(super) fn stop_changed_step_trial(&mut self, check_id: &str) -> bool {
        self.stop_step_trial(check_id, STEP_TRIAL_CHANGED)
    }

    /// Why the agent of a trial has to wait, which a trial never does.
    pub(crate) fn step_trial_cannot_wait(&mut self, check_id: &str, reason: &str) -> bool {
        self.stop_step_trial(check_id, why_it_cannot_start(reason))
    }

    pub(crate) fn stop_step_trial_without_workspace(
        &mut self,
        check_id: &str,
        failure: EvaluationWorkspaceFailure,
    ) -> bool {
        let (problem, action) = failure.explanation();
        self.stop_step_trial(
            check_id,
            &format!("The trial could not start: {problem}. {action}."),
        )
    }

    /// Writes what the agent said into the trial's receipt, and nowhere else.
    pub(crate) fn finish_step_trial(
        &mut self,
        check_id: &str,
        outcome: Outcome,
        evidence: String,
        now_epoch_ms: u64,
    ) -> Result<Value, CoreError> {
        if evidence.trim().is_empty() || evidence.len() > PLAYBOOK_EVIDENCE_MAX_BYTES {
            return Err(CoreError::InvalidParams("evidence".into()));
        }
        let mut record = self
            .store
            .playbook_evaluations()
            .iter()
            .find(|record| record.id == check_id && record.outcome == Outcome::InProgress)
            .cloned()
            .ok_or(CoreError::TrackerReportStale)?;
        record.outcome = outcome;
        record.evidence = evidence;
        record.finished_at_epoch_ms = Some(now_epoch_ms.max(record.started_at_epoch_ms));
        record.criteria = self.staged_evaluation_criteria(check_id);
        record.commands = self.noted_run_commands(check_id);
        self.store
            .finish_playbook_evaluation(&self.write_authority, record)
            .map_err(store_error)?;
        self.tracker_runtime.step_trials.remove(check_id);
        Ok(json!({"status": "completed", "stewardReviewRequired": false}))
    }

    /// The newest trials of every step, the newest first: those that were only
    /// shown, and the one that counts.
    pub(crate) fn project_step_trials(&self, project_id: &str, view: &mut Value) {
        let Some(playbook) = self.store.playbook_for_project(project_id) else {
            return;
        };
        let mut trials = self
            .store
            .playbook_evaluations()
            .iter()
            .filter(|record| record.project_id == project_id)
            .filter_map(|record| {
                let is_first = self.is_first_run(record);
                (record.trial || is_first).then_some((record, is_first))
            })
            .map(|(record, is_first)| {
                let mut row = json!({
                    "id": record.id,
                    "milestoneId": record.milestone_id,
                    "taskId": record.task_id,
                    "taskTitle": record.task_title,
                    "outcome": record.outcome,
                    "startedAtEpochMs": record.started_at_epoch_ms,
                    "hasRun": true,
                });
                if let Some(at) = record.finished_at_epoch_ms {
                    row["finishedAtEpochMs"] = json!(at);
                    row["evidence"] = json!(record.evidence);
                }
                if is_first {
                    row["first"] = json!(true);
                }
                (record.started_at_epoch_ms, row)
            })
            .collect::<Vec<_>>();
        // Those whose agent did not start.
        let shown = self
            .tracker_runtime
            .step_trials
            .values()
            .map(|trial| (&trial.check, trial.failure.as_ref(), false));
        let counted = playbook.milestones.iter().filter_map(|step| {
            let trial = step
                .trials
                .iter()
                .find(|trial| trial.action.is_none() && trial.by_hand)?;
            let health = self.tracker_runtime.health.get(&step.routine_id)?;
            Some((health.check(trial.runs.last()?)?, None, true))
        });
        for (check, failure, is_first) in shown.chain(counted) {
            let check_id = &check.check_id;
            let known = trials.iter().any(|(_, row)| row["id"] == json!(check_id));
            let (Some(milestone_id), Some(task_id)) =
                (&check.step_milestone_id, &check.step_task_id)
            else {
                continue;
            };
            let title = self.store.tasks().iter().find(|task| task.id == *task_id);
            let Some(title) = title.map(|task| &task.title) else {
                continue;
            };
            if known || check.project_id != project_id {
                continue;
            }
            let mut row = json!({
                "id": check_id,
                "milestoneId": milestone_id,
                "taskId": task_id,
                "taskTitle": title,
                "outcome": Outcome::InProgress,
                "startedAtEpochMs": check.claimed_at_epoch_ms,
                "hasRun": false,
            });
            if is_first {
                row["first"] = json!(true);
            }
            if let Some((evidence, at)) = failure {
                row["outcome"] = json!(Outcome::Failed);
                row["finishedAtEpochMs"] = json!(at);
                row["evidence"] = json!(evidence);
            }
            trials.push((check.claimed_at_epoch_ms, row));
        }
        trials.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
        let mut shown = HashMap::<String, usize>::new();
        let rows = trials
            .into_iter()
            .map(|(_, row)| row)
            .filter(|row| {
                let id = row["milestoneId"].as_str().unwrap_or_default();
                let count = shown.entry(id.to_owned()).or_default();
                *count += 1;
                *count <= SHOWN_PER_STEP && playbook.milestones.iter().any(|step| step.id == id)
            })
            .collect::<Vec<_>>();
        if !rows.is_empty() {
            view["stepTrials"] = json!(rows);
        }
    }
}

/// In words for whoever started the trial; the typed reason is for a step that
/// waits.
fn why_it_cannot_start(reason: &str) -> &'static str {
    match reason {
        "evaluationCapacity" => {
            "Every work folder of this Project is in use now. Run the trial again when an agent is done."
        }
        "noEvaluatorAgent" => "This step has no agent that can answer it. Choose one for the step.",
        "teamAgentMissing" => "The agent of this step no longer exists. Choose another one.",
        "teamAgentUnavailable" => {
            "The agent of this step cannot run for this change: it is not available on this server, or it wrote the change itself."
        }
        "outsideToolNotAllowed" => {
            "The agent of this step uses a tool that an admin no longer allows."
        }
        "outsideServiceNotConnected" => {
            "The agent of this step needs a service that is not connected on this server."
        }
        "containerRuntimeUnavailable" => "The server cannot run containers now.",
        "runDiskLimit" => "The agent's commands used more disk space than this Project allows.",
        reason if reason.starts_with("run") => {
            "The container for the agent's commands could not be prepared. An admin should check the Project's run environment."
        }
        _ => "The agent could not start. An admin should look at the server log.",
    }
}

#[cfg(test)]
mod tests;
