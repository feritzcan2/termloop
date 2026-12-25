//! An admin's "Try this step": the step's agent really looks at one change,
//! and nothing follows from what it says.
//!
//! A trial is a claim like any other, so it is launched, watched, and ended
//! on the way of a real check. It is held apart from the checks of the step's
//! Routine: whatever schedules, counts, or shows those never sees it, and it
//! has no answer, wait, or retry of its own. Its receipt says what came of it;
//! only one that ended before its agent started is told from here.

use serde::Deserialize;
use termloop_domain::{
    PLAYBOOK_EVIDENCE_MAX_BYTES, PlaybookEvaluationOutcome as Outcome, PlaybookGateKind, TaskStatus,
};

use super::*;
use crate::runtime::playbook_evaluation::workspace::EvaluationWorkspaceFailure;

/// Trials of one step a client is shown, the newest.
const SHOWN_PER_STEP: usize = 5;

pub(crate) const STEP_TRIAL_CHANGED: &str =
    "The step or the pull request changed meanwhile, so this trial stopped. Try it again.";

pub(super) struct StepTrial {
    routine_id: String,
    check: ActiveTrackerCheck,
    /// Until the server takes it to start its agent.
    claim: Option<StewardRoutineClaim>,
    /// Why no agent started, and when that was known.
    failure: Option<(String, u64)>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TryStep {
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
    /// at the deadline of one that runs. One already passed is left to the
    /// loop's ordinary cadence.
    pub(super) fn trial_due_epoch_ms(&self) -> impl Iterator<Item = u64> {
        let now = termloop_platform::current_epoch_ms();
        self.step_trials.values().filter_map(move |trial| {
            if trial.claim.is_some() {
                return Some(trial.check.claimed_at_epoch_ms);
            }
            Some(trial.check.deadline_epoch_ms)
                .filter(|deadline| trial.failure.is_none() && *deadline > now)
        })
    }

    pub(super) fn retain_trials(&mut self, routine_exists: impl Fn(&str) -> bool) {
        self.step_trials
            .retain(|_, trial| routine_exists(&trial.routine_id));
    }
}

impl CoreRuntime {
    /// Has the step's agent look at this change now, wherever the change
    /// stands. A step is tried once at a time.
    pub(crate) fn try_playbook_step(&mut self, params: Value) -> Result<Value, CoreError> {
        let params: TryStep = serde_json::from_value(params)
            .map_err(|_| CoreError::InvalidParams("step to try".into()))?;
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
                "no agent answers this step, so there is nothing to try".into(),
            ));
        }
        if !self.task_is_pull_request_import(&params.task_id) {
            return Err(CoreError::InvalidParams(
                "a step is tried with a pull request".into(),
            ));
        }
        self.require_change_is_on(&params.task_id)?;
        let trials = &mut self.tracker_runtime.step_trials;
        let of_this_step = |trial: &StepTrial| {
            trial.check.step_milestone_id.as_deref() == Some(params.milestone_id.as_str())
        };
        if trials
            .values()
            .any(|trial| of_this_step(trial) && trial.failure.is_none())
        {
            return Err(CoreError::InvalidParams(
                "this step is being tried right now".into(),
            ));
        }
        trials.retain(|_, trial| !of_this_step(trial));
        let routine = self
            .store
            .tracker_configurations()
            .iter()
            .find(|routine| routine.id == step.milestone.routine_id)
            .cloned()
            .ok_or(CoreError::NotFound)?;
        let now = termloop_platform::current_epoch_ms();
        let capability = TrackerCheckCapability {
            project_id: params.project_id,
            tracker_id: routine.id.clone(),
            check_id: termloop_platform::generate_opaque_id(),
            generation: routine.generation,
            claimed_at_epoch_ms: now,
            deadline_epoch_ms: now.saturating_add(CHECK_DEADLINE_MAX_MS),
            steward_generation: 0,
            steward_session_id: String::new(),
        };
        let claim = StewardRoutineClaim {
            result: steward_claims::assigned_routine_result(
                &routine,
                &capability,
                now,
                Some(&step),
            ),
            capability: Some(capability.clone()),
        };
        let trial = StepTrial {
            routine_id: routine.id,
            check: self.active_check(&capability, Some(&step)),
            claim: Some(claim),
            failure: None,
        };
        self.tracker_runtime
            .step_trials
            .insert(capability.check_id.clone(), trial);
        Ok(json!({ "trialId": capability.check_id, "stateRevision": self.store.revision() }))
    }

    /// The trials asked for since the last call, for the server to start.
    pub fn take_requested_step_trials(&mut self) -> Vec<StewardRoutineClaim> {
        self.tracker_runtime
            .step_trials
            .values_mut()
            .filter_map(|trial| trial.claim.take())
            .collect()
    }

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

    /// The newest trials of every step, the newest first: those an admin asked
    /// for, and the step's own first run.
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
        for (check_id, trial) in &self.tracker_runtime.step_trials {
            let known = trials.iter().any(|(_, row)| row["id"] == json!(check_id));
            let (Some(milestone_id), Some(task_id)) =
                (&trial.check.step_milestone_id, &trial.check.step_task_id)
            else {
                continue;
            };
            let title = self.store.tasks().iter().find(|task| task.id == *task_id);
            let Some(title) = title.map(|task| &task.title) else {
                continue;
            };
            if known || trial.check.project_id != project_id {
                continue;
            }
            let mut row = json!({
                "id": check_id,
                "milestoneId": milestone_id,
                "taskId": task_id,
                "taskTitle": title,
                "outcome": Outcome::InProgress,
                "startedAtEpochMs": trial.check.claimed_at_epoch_ms,
                "hasRun": false,
            });
            if let Some((evidence, at)) = &trial.failure {
                row["outcome"] = json!(Outcome::Failed);
                row["finishedAtEpochMs"] = json!(at);
                row["evidence"] = json!(evidence);
            }
            trials.push((trial.check.claimed_at_epoch_ms, row));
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

/// In words for whoever tries the step; the typed reason is for a step that
/// waits.
fn why_it_cannot_start(reason: &str) -> &'static str {
    match reason {
        "evaluationCapacity" => {
            "Every work folder of this Project is in use now. Try it again when an agent is done."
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
