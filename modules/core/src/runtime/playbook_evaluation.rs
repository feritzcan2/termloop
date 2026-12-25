use std::collections::HashMap;

use serde_json::{Value, json};
use termloop_agents::{AgentObservation, AgentState};
use termloop_domain::PlaybookEvaluationOutcome as Outcome;

use crate::companion_integrations::playbook_runtime::StewardStepVerdict;
use crate::companion_integrations::tracker_runtime::pull_request_nudge::NUDGE_DEBOUNCE_MS;
use crate::companion_integrations::tracker_runtime::step_trials::STEP_TRIAL_CHANGED;
use crate::companion_integrations::tracker_runtime::{StewardRoutineClaim, TrackerCheckCapability};
use crate::session_launch::AgentMcpRole;
use crate::{CoreError, CoreRuntime};

pub(crate) const EVALUATOR_TEMPLATE: &str = "builtin.agent.playbook-evaluator";

/// Prefix of the correctable report refusals an authenticated evaluator may
/// read verbatim. The server surfaces these reasons instead of a bare
/// `invalidArguments`, so the evaluator can fix the report and resubmit.
pub const EVALUATION_REPORT_GUIDANCE_PREFIX: &str = "Playbook evaluation: ";

const MAX_EVALUATIONS: usize = 64;
const MAX_ACTIVITY_ENTRIES: usize = 4096;

/// An authenticated evaluator owns exactly one check. A different submitted
/// check ID is a correctable copy mistake (often an older ID from inherited
/// fork context), not a missing permission, so the refusal names the right ID.
fn submitted_check_matches(
    evaluation: &PlaybookEvaluation,
    check_id: &str,
) -> Result<(), CoreError> {
    if evaluation.capability.check_id == check_id {
        return Ok(());
    }
    Err(CoreError::InvalidParams(format!(
        "{EVALUATION_REPORT_GUIDANCE_PREFIX}checkId {check_id} is not this evaluation's check. Resubmit the same report with checkId {} exactly as playbook_evaluation_read returns it; ignore check IDs from inherited conversation.",
        evaluation.capability.check_id
    )))
}

#[derive(Default)]
pub(crate) struct PlaybookEvaluationRuntime {
    pub(crate) evaluations: HashMap<String, PlaybookEvaluation>,
    /// Deferred step checks, keyed by Routine and Task.
    pub(crate) waiting: HashMap<(String, String), PlaybookEvaluationWait>,
    activity: HashMap<String, TaskAgentActivity>,
    /// Blocked verdicts Core recorded for stuck unattended evaluators, with
    /// their Project, until the server delivers their Steward wakes.
    unattended_verdicts: Vec<(String, Value)>,
    workspaces: workspace::EvaluationWorkspacePool,
    /// `None` until first asked for after a start.
    answered_steps: Option<unchanged::AnsweredSteps>,
    /// The (Task, step) pairs whose stored block is a no that waits for the
    /// step's fixer. Lost with the daemon: the step is then asked again.
    pub(crate) noes_for_fixer: std::collections::HashSet<(String, String)>,
}

impl PlaybookEvaluationRuntime {
    pub(crate) fn journals(&self) -> &termloop_teams_containers::journals::RunJournals {
        &self.workspaces.journals
    }

    pub(crate) fn note_setup_agent_run(
        &mut self,
        run: Option<termloop_domain::EnvironmentSetupAgentRun>,
    ) {
        if let Some(running) = &mut self.workspaces.set_up {
            running.note_agent_run(run);
        }
    }
}

pub(crate) struct PlaybookEvaluationWait {
    task_id: String,
    routine_generation: u64,
    reason: String,
}

#[derive(Clone)]
pub(crate) struct PlaybookEvaluation {
    pub(crate) capability: TrackerCheckCapability,
    pub(crate) task_id: String,
    /// The forked Task Agent, or `None` for a fresh evaluator.
    pub(crate) source_session_id: Option<String>,
    pub(crate) session_id: String,
    pub(crate) runtime_epoch: u64,
    pub(crate) worktree_generation: u64,
    pub(crate) assignment: Value,
    pub(crate) read: bool,
    /// The evaluator was observed inside a turn at least once. With `read`,
    /// this is how Core tells an unattended evaluator that began working from
    /// one still sitting at a provider prompt nobody answers.
    pub(crate) started: bool,
    /// Core refused this fork's report because its check no longer matched.
    /// The fork stops on that answer, so cleanup must not wait for expiry.
    report_rejected: bool,
    /// The one reminder sent after a turn ended with this evaluation open.
    retried: bool,
    /// A fresh evaluator of a pull-request Task, which nobody watches: when
    /// it ends without a verdict, the step is recorded as blocked for a
    /// person instead of waiting to start another evaluator.
    pub(crate) unattended: bool,
    /// An unattended evaluator that runs once, non-interactively: it exits
    /// when its turn ends and takes no further input.
    pub(crate) headless: bool,
    /// When an unattended evaluator could first start: once its workspace
    /// was ready. Its start bound counts from here.
    could_start_at_epoch_ms: u64,
    /// How the evaluator process ended, once it did.
    pub(crate) exit_code: Option<u32>,
    /// The per-criterion findings of the report being applied, read when its
    /// receipt is finished.
    pub(crate) criteria: Vec<termloop_domain::PlaybookCriterionCheck>,
    /// What an unattended run was given to answer from.
    pub(crate) facts: Option<unchanged::AnswerFacts>,
    /// The conversation a Team agent looks at the step in, kept once it ends
    /// with an answer.
    pub(crate) conversation: Option<termloop_domain::PlaybookStepConversation>,
}

impl PlaybookEvaluation {
    /// Nothing goes on from what it says: no later check, and no action.
    pub(crate) fn no_longer_counts(&mut self) {
        self.facts = None;
        self.conversation = None;
    }
}

#[derive(Default)]
struct TaskAgentActivity {
    task_id: String,
    worktree_generation: u64,
    runtime_epoch: u64,
    native_id: Option<String>,
    working_ms: u64,
    working_since: Option<u64>,
    last_contribution_at: u64,
    sequence: u64,
}

impl TaskAgentActivity {
    fn observe(&mut self, next: AgentObservation) {
        if next.sequence <= self.sequence {
            return;
        }
        let now = next.observed_at_epoch_ms.max(self.last_contribution_at);
        if let Some(since) = self.working_since {
            self.working_ms = self.working_ms.saturating_add(now.saturating_sub(since));
            self.last_contribution_at = now;
        }
        self.working_since = (next.state == AgentState::Working).then_some(now);
        if self.working_since.is_some() {
            self.last_contribution_at = now;
        }
        self.sequence = next.sequence;
    }

    fn score(&self, now: u64) -> (u64, u64) {
        (
            self.working_ms.saturating_add(
                self.working_since
                    .map_or(0, |since| now.saturating_sub(since)),
            ),
            self.last_contribution_at,
        )
    }
}

impl CoreRuntime {
    /// UI routing is derived from the exact live claims, never Session names or
    /// cwd. A step reports one entry per Task it is checking or deferring.
    pub(crate) fn playbook_evaluation_projections(&self, routine_id: &str) -> Vec<Value> {
        let mut projections = self
            .current_step_checks(routine_id)
            .into_iter()
            .filter_map(|capability| self.running_evaluation_projection(routine_id, &capability))
            .collect::<Vec<_>>();
        let mut waiting = self
            .playbook_evaluation
            .waiting
            .iter()
            .filter(|((routine, _), wait)| {
                routine == routine_id && self.waiting_evaluation_project(routine, wait).is_some()
            })
            .map(|(_, wait)| wait)
            .collect::<Vec<_>>();
        waiting.sort_by(|left, right| left.task_id.cmp(&right.task_id));
        projections.extend(waiting.into_iter().map(|wait| {
            json!({
                "routineId": routine_id, "taskId": wait.task_id, "mode": "waitingForTaskAgent",
                "sessionId": null, "sourceSessionId": null, "reason": wait.reason,
            })
        }));
        projections
    }

    /// The Project of a deferred check, unless it is over: checked by now, or
    /// its step or Task moved on.
    fn waiting_evaluation_project(
        &self,
        routine_id: &str,
        wait: &PlaybookEvaluationWait,
    ) -> Option<&str> {
        if self.step_task_is_checked(routine_id, &wait.task_id) {
            return None;
        }
        self.askable_step_assignment(routine_id, &wait.task_id)?;
        self.store
            .tracker_configurations()
            .iter()
            .find(|r| r.id == routine_id && r.generation == wait.routine_generation)
            .map(|r| r.project_id.as_str())
    }

    /// The Project of each check that waits for `reason`.
    pub(crate) fn evaluations_waiting_for(&self, reason: &str) -> impl Iterator<Item = &str> {
        self.playbook_evaluation
            .waiting
            .iter()
            .filter(move |(_, wait)| wait.reason == reason)
            .filter_map(|((routine_id, _), wait)| self.waiting_evaluation_project(routine_id, wait))
    }

    fn running_evaluation_projection(
        &self,
        routine_id: &str,
        capability: &TrackerCheckCapability,
    ) -> Option<Value> {
        let task_id = self.tracker_check_task_id(capability).ok()??;
        let mut projection = json!({
            "routineId": routine_id, "taskId": task_id, "mode": "starting",
            "sessionId": null, "sourceSessionId": null, "reason": null,
        });
        if let Some(evaluation) = self
            .playbook_evaluation
            .evaluations
            .get(&capability.check_id)
        {
            self.validate_playbook_evaluation(evaluation, termloop_platform::current_epoch_ms())
                .ok()?;
            projection["sourceSessionId"] = json!(evaluation.source_session_id);
            if self.store.sessions().iter().any(|session| {
                session.id == evaluation.session_id
                    && session.runtime_epoch == evaluation.runtime_epoch
                    && session.lifecycle_state == "running"
            }) && !self.pending_agent_forks.contains(&evaluation.session_id)
            {
                projection["mode"] = json!(if evaluation.source_session_id.is_some() {
                    "taskAgentFork"
                } else {
                    "freshEvaluator"
                });
                projection["sessionId"] = json!(evaluation.session_id);
            }
        }
        Some(projection)
    }

    pub(crate) fn defer_playbook_evaluation(
        &mut self,
        claim: &StewardRoutineClaim,
        reason: &str,
    ) -> Result<Value, CoreError> {
        let capability = claim
            .capability
            .as_ref()
            .ok_or(CoreError::TrackerReportStale)?;
        if self.step_trial_cannot_wait(&capability.check_id, reason) {
            return Ok(json!({"status": "idle"}));
        }
        let now = termloop_platform::current_epoch_ms();
        let configuration = self.validate_current_check(capability, now)?;
        let task_id = self
            .tracker_check_task_id(capability)?
            .ok_or(CoreError::TrackerReportStale)?;
        if !self.tell_deferred_step(capability, &task_id, &claim.result, reason, now) {
            self.finish_steward_routine_check(capability, None, now, &configuration);
        }
        // The technical error names the service; a client knows it as an agent
        // that cannot run.
        let reason = if reason == crate::outside_services::OUTSIDE_SERVICE_NOT_CONNECTED {
            crate::team_agents::TEAM_AGENT_UNAVAILABLE
        } else {
            reason
        };
        self.playbook_evaluation.waiting.insert(
            (capability.tracker_id.clone(), task_id.clone()),
            PlaybookEvaluationWait {
                task_id,
                routine_generation: configuration.generation,
                reason: reason.into(),
            },
        );
        Ok(
            json!({"status": "idle", "evaluation": {"mode": "waitingForTaskAgent", "reason": reason}}),
        )
    }

    /// The one Task whose exact worktree this ordinary Agent Session runs in.
    /// Exact launch identity only: task association is not inferred from text.
    fn task_of_task_agent(&self, session_id: &str) -> Option<(String, String)> {
        let session = self.store.sessions().iter().find(|s| s.id == session_id)?;
        if session.ask_to_source_session_id.is_some()
            || session.improver_target.is_some()
            || session.process.template_ref.as_deref() == Some(EVALUATOR_TEMPLATE)
            || self
                .store
                .steward_configurations()
                .iter()
                .any(|s| s.executor_session_id.as_deref() == Some(session_id))
        {
            return None;
        }
        let mut tasks = self.store.tasks().iter().filter(|task| {
            task.project_id == session.project_id
                && task.archived_at_epoch_ms.is_none()
                && task
                    .worktree
                    .as_ref()
                    .is_some_and(|w| w.path == session.process.cwd)
        });
        let task = tasks.next()?;
        if tasks.next().is_some() {
            return None;
        }
        Some((task.id.clone(), task.project_id.clone()))
    }

    /// Only authenticated structured observations contribute. No PTY text,
    /// session age, token estimates, or invented pre-restart activity.
    pub(crate) fn observe_task_agent_work(
        &mut self,
        session_id: &str,
        previous: Option<AgentObservation>,
        next: AgentObservation,
    ) {
        let Some((task_id, project_id)) = self.task_of_task_agent(session_id) else {
            return;
        };
        self.retry_evaluation_waiting_for_task_agent(&project_id, &task_id);
        let Some(session) = self.store.sessions().iter().find(|s| s.id == session_id) else {
            return;
        };
        let Some(task) = self.store.tasks().iter().find(|t| t.id == task_id) else {
            return;
        };
        let native_id = session
            .resume_ref
            .as_ref()
            .map(|r| r.native_session_id.clone());
        if !self.playbook_evaluation.activity.contains_key(session_id)
            && self.playbook_evaluation.activity.len() >= MAX_ACTIVITY_ENTRIES
        {
            return;
        }
        let activity = self
            .playbook_evaluation
            .activity
            .entry(session_id.to_owned())
            .or_default();
        if activity.task_id != task.id
            || activity.worktree_generation != task.worktree_generation
            || activity.runtime_epoch != session.runtime_epoch
            || activity.native_id != native_id
        {
            *activity = TaskAgentActivity {
                task_id: task.id.clone(),
                worktree_generation: task.worktree_generation,
                runtime_epoch: session.runtime_epoch,
                native_id,
                ..Default::default()
            };
        }
        if previous.is_none() {
            // A new process has no observed interval across its downtime.
            activity.working_since = None;
            activity.sequence = 0;
        }
        activity.observe(next);
    }

    /// A step check deferred because its Task had no Agent to fork, such as
    /// one claimed while that Agent was still resuming after a daemon
    /// restart, runs again once one Agent can be selected rather than after
    /// the step's whole retry delay. A Task whose Agents stay ambiguous keeps
    /// its wait, so this cannot spin.
    pub(crate) fn retry_evaluation_waiting_for_agent(&mut self, session_id: &str) {
        if let Some((task_id, project_id)) = self.task_of_task_agent(session_id) {
            self.retry_evaluation_waiting_for_task_agent(&project_id, &task_id);
        }
    }

    fn retry_evaluation_waiting_for_task_agent(&mut self, project_id: &str, task_id: &str) {
        let routines = self
            .playbook_evaluation
            .waiting
            .iter()
            .filter(|((_, waiting_task), wait)| {
                waiting_task == task_id && wait.reason == "noUnambiguousTaskAgent"
            })
            .map(|((routine, _), _)| routine.clone())
            .collect::<Vec<_>>();
        if routines.is_empty() {
            return;
        }
        let now = termloop_platform::current_epoch_ms();
        if !matches!(
            self.select_playbook_source(project_id, task_id, now),
            Ok(Some(_))
        ) {
            return;
        }
        let released = routines
            .into_iter()
            .filter(|routine| self.release_step_retry_floor(routine, task_id))
            .map(|routine| (routine, task_id.to_owned()))
            .collect::<Vec<_>>();
        self.nudge_steps_after(&released, now, NUDGE_DEBOUNCE_MS);
    }

    /// Observed working time and last contribution of one current Task Agent,
    /// counted only for its exact Task worktree generation, runtime epoch, and
    /// native conversation. An unobserved Agent scores zero.
    pub(crate) fn task_agent_activity_score(
        &self,
        task: &termloop_domain::TaskRecord,
        session: &termloop_domain::SessionRecord,
        now: u64,
    ) -> (u64, u64) {
        let id = session.id.as_str();
        self.playbook_evaluation
            .activity
            .get(id)
            .filter(|a| {
                a.task_id == task.id
                    && a.worktree_generation == task.worktree_generation
                    && a.runtime_epoch == session.runtime_epoch
                    && a.native_id.as_deref()
                        == session
                            .resume_ref
                            .as_ref()
                            .map(|r| r.native_session_id.as_str())
            })
            .map_or((0, 0), |a| {
                if self
                    .agent_observations
                    .get(id)
                    .and_then(|c| c.observation)
                    .is_some_and(|o| o.sequence == a.sequence && o.state == AgentState::Working)
                {
                    a.score(now)
                } else {
                    (a.working_ms, a.last_contribution_at)
                }
            })
    }

    pub(crate) fn select_playbook_source(
        &self,
        project_id: &str,
        task_id: &str,
        now: u64,
    ) -> Result<Option<String>, CoreError> {
        let task = self
            .store
            .tasks()
            .iter()
            .find(|t| t.id == task_id && t.project_id == project_id)
            .ok_or(CoreError::NotFound)?;
        let candidates = self.task_agent_status_projection_for_executor(project_id, task_id)?;
        let mut scores = Vec::new();
        for candidate in candidates.as_array().into_iter().flatten() {
            let Some(id) = candidate["sessionId"].as_str() else {
                continue;
            };
            let Some(session) = self
                .store
                .sessions()
                .iter()
                .find(|s| s.id == id && s.lifecycle_state == "running")
            else {
                continue;
            };
            let score = self.task_agent_activity_score(task, session, now);
            scores.push((id.to_owned(), score));
        }
        scores.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        match scores.as_slice() {
            [(id, _)] => Ok(Some(id.clone())),
            [(id, score), (_, second), ..] if score.0 > 0 && score != second => {
                Ok(Some(id.clone()))
            }
            _ => {
                let canonical =
                    self.task_coordination_agent_projection_for_executor(project_id, task_id)?;
                Ok(canonical["sessionId"]
                    .as_str()
                    .filter(|id| scores.iter().any(|(candidate, _)| candidate == id))
                    .map(str::to_owned))
            }
        }
    }

    pub(crate) fn reserve_playbook_evaluation(
        &mut self,
        claim: &StewardRoutineClaim,
        source: Option<String>,
        session_id: String,
        runtime_epoch: u64,
    ) -> Result<(), CoreError> {
        let mut capability = claim
            .capability
            .clone()
            .ok_or(CoreError::TrackerReportStale)?;
        self.validate_current_check(&capability, termloop_platform::current_epoch_ms())?;
        if self.playbook_evaluation.evaluations.len() >= MAX_EVALUATIONS {
            return Err(CoreError::HelperCapacityExhausted);
        }
        let task_id = self
            .tracker_check_task_id(&capability)?
            .ok_or(CoreError::TrackerReportStale)?;
        let task = self
            .store
            .tasks()
            .iter()
            .find(|t| t.id == task_id)
            .ok_or(CoreError::NotFound)?;
        let mut assignment = claim.result.clone();
        // A run that executes commands got its own deadline after the claim.
        if let Some(deadline) = self
            .check_deadline_epoch_ms(&capability)
            .filter(|deadline| *deadline != capability.deadline_epoch_ms)
        {
            capability.deadline_epoch_ms = deadline;
            assignment["leaseExpiresAtEpochMs"] = deadline.into();
        }
        self.playbook_evaluation.evaluations.insert(
            capability.check_id.clone(),
            PlaybookEvaluation {
                could_start_at_epoch_ms: capability.claimed_at_epoch_ms,
                capability,
                task_id,
                source_session_id: source,
                session_id,
                runtime_epoch,
                worktree_generation: task.worktree_generation,
                assignment,
                read: false,
                started: false,
                report_rejected: false,
                retried: false,
                unattended: false,
                headless: false,
                exit_code: None,
                criteria: Vec::new(),
                facts: None,
                conversation: None,
            },
        );
        Ok(())
    }

    pub(crate) fn validate_playbook_evaluation(
        &self,
        evaluation: &PlaybookEvaluation,
        now: u64,
    ) -> Result<(), CoreError> {
        self.validate_current_check(&evaluation.capability, now)?;
        // The check's own question is fenced by its Routine generation above.
        // The Task must still stand at the step it was claimed for; an edit to
        // another step of the same Playbook leaves this evaluation valid. A
        // trial asks its step about a Task that stands anywhere.
        let still_asked = if self.is_step_trial(&evaluation.capability.check_id) {
            self.claimed_step_milestone(&evaluation.capability)
                .is_some()
        } else {
            let claimed = self.claimed_step_milestone_id(&evaluation.capability);
            self.playbook_step_assignment_for_task(
                &evaluation.capability.tracker_id,
                &evaluation.task_id,
            )
            .is_some_and(|assignment| Some(assignment.milestone.id) == claimed)
        };
        if !still_asked
            || self
                .tracker_check_task_id(&evaluation.capability)?
                .as_deref()
                != Some(evaluation.task_id.as_str())
            || self
                .store
                .tasks()
                .iter()
                .find(|t| t.id == evaluation.task_id)
                .is_none_or(|t| {
                    t.worktree_generation != evaluation.worktree_generation
                        || t.archived_at_epoch_ms.is_some()
                        || t.status != termloop_domain::TaskStatus::Open
                })
        {
            return Err(CoreError::TrackerReportStale);
        }
        Ok(())
    }

    /// What the Task's current answer at this step already records: a
    /// declared due time and the Steward's latest request to the Task Agent.
    /// Structured facts, so the evaluator never infers them from messages.
    fn playbook_step_state_for_evaluator(&self, evaluation: &PlaybookEvaluation) -> Value {
        let milestone_id = evaluation.assignment["step"]["milestoneId"].as_str();
        // What an earlier check said is no part of a trial.
        let trial = self.is_step_trial(&evaluation.capability.check_id);
        let answer = self.store.playbook_step_progress().iter().find(|answer| {
            !trial
                && answer.task_id == evaluation.task_id
                && Some(answer.milestone_id.as_str()) == milestone_id
        });
        let recorded = answer.and_then(|answer| answer.steward_request.as_ref());
        let recorded_count = answer.map_or(0, |answer| answer.steward_request_count);
        let (steward_request, steward_request_count) = match milestone_id {
            Some(milestone_id) => self.steward_request_with_held(
                &evaluation.task_id,
                milestone_id,
                recorded,
                recorded_count,
            ),
            None => (recorded.cloned(), recorded_count),
        };
        json!({
            "nowEpochMs": termloop_platform::current_epoch_ms(),
            "dueAtEpochMs": answer.and_then(|answer| answer.due_at_epoch_ms),
            "stewardRequest": steward_request,
            "stewardRequestCount": steward_request_count,
            "waitingOn": answer
                .filter(|answer| answer.verdict != termloop_domain::PlaybookStepVerdict::Passed)
                .and_then(|answer| answer.waiting_on.as_ref()),
            "watches": self
                .store
                .playbook_for_project(&evaluation.capability.project_id)
                .map(|playbook| playbook.watches.clone())
                .unwrap_or_default(),
        })
    }

    fn authenticated_playbook_evaluation(
        &self,
        token: &str,
    ) -> Result<PlaybookEvaluation, CoreError> {
        let principal = self.mcp_authorizer.authenticate(token)?;
        if !self.store.sessions().iter().any(|s| {
            s.id == principal.session_id()
                && s.runtime_epoch == principal.runtime_epoch()
                && s.lifecycle_state == "running"
                && s.process.template_ref.as_deref() == Some(EVALUATOR_TEMPLATE)
        }) {
            return Err(CoreError::CapabilityDenied);
        }
        let AgentMcpRole::PlaybookEvaluator { check_id } = principal.role() else {
            return Err(CoreError::CapabilityDenied);
        };
        self.playbook_evaluation
            .evaluations
            .get(check_id)
            .filter(|e| {
                e.session_id == principal.session_id()
                    && e.runtime_epoch == principal.runtime_epoch()
            })
            .cloned()
            .ok_or(CoreError::CapabilityDenied)
    }

    /// A Claude evaluator's first turn can start before its MCP server
    /// connects, and a model may stop instead of waiting. When a turn ends
    /// with the exact evaluation still open, send the visible reminder once.
    pub(crate) fn retry_open_playbook_evaluation(
        &mut self,
        session_id: &str,
        runtime_epoch: u64,
        previous: Option<AgentObservation>,
    ) {
        if !previous.is_some_and(|observation| observation.state == AgentState::Working) {
            return;
        }
        let Some(evaluation) = self
            .playbook_evaluation
            .evaluations
            .values()
            .find(|e| e.session_id == session_id && e.runtime_epoch == runtime_epoch)
            // A headless evaluator's process ends with its turn; anything
            // typed after that would reach the shell that replaces it.
            .filter(|e| !e.retried && !e.report_rejected && !e.headless)
            .cloned()
        else {
            return;
        };
        if self
            .validate_playbook_evaluation(&evaluation, termloop_platform::current_epoch_ms())
            .is_err()
        {
            return;
        }
        let Ok(prompt) = termloop_invocation::playbook_evaluator_retry_prompt() else {
            return;
        };
        if let Some(current) = self
            .playbook_evaluation
            .evaluations
            .get_mut(&evaluation.capability.check_id)
        {
            current.retried = true;
        }
        // A refused submission leaves the evaluation to its ordinary expiry.
        let _ = self.submit_generated_terminal_input(session_id, prompt.terminal_submission());
    }

    pub fn read_playbook_evaluation(&mut self, token: &str) -> Result<Value, CoreError> {
        let evaluation = self.authenticated_playbook_evaluation(token)?;
        self.only_show_moved_trial(&evaluation.capability.check_id);
        self.validate_playbook_evaluation(&evaluation, termloop_platform::current_epoch_ms())?;
        let task = self
            .task_projection_for_executor(&evaluation.capability.project_id, &evaluation.task_id)?;
        self.playbook_evaluation
            .evaluations
            .get_mut(&evaluation.capability.check_id)
            .expect("authenticated evaluation")
            .read = true;
        let step_state = self.playbook_step_state_for_evaluator(&evaluation);
        let mut read = json!({
            "assignment": evaluation.assignment,
            "task": task,
            "sourceSessionId": evaluation.source_session_id,
            "stepState": step_state,
        });
        if let Some(pull_requests) = self.known_task_pull_requests(&evaluation.task_id) {
            read["pullRequests"] = pull_requests;
        }
        Ok(read)
    }

    /// The two sample reads of a report's proposed watch, planned before the
    /// report is completed so they run outside the core lock. `None` when
    /// the report names no runnable sample.
    pub fn plan_proposed_watch_dry_run(
        &self,
        token: &str,
        check_id: &str,
        proposed_watch: &Value,
    ) -> Option<crate::companion_integrations::playbook_watch_admission::PlaybookWatchDryRunPlan>
    {
        let evaluation = self.authenticated_playbook_evaluation(token).ok()?;
        submitted_check_matches(&evaluation, check_id).ok()?;
        if self.is_step_trial(check_id) {
            return None;
        }
        let (watch, sample_reference) =
            crate::companion_integrations::playbook_watch_admission::parse_proposed_watch(
                proposed_watch.clone(),
            )
            .ok()?;
        self.plan_playbook_watch_dry_run(&evaluation.task_id, &watch, sample_reference.as_deref())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn complete_playbook_evaluation(
        &mut self,
        token: &str,
        check_id: &str,
        verdict: termloop_domain::PlaybookStepVerdict,
        evidence: String,
        criteria: Vec<termloop_domain::PlaybookCriterionCheck>,
        due_in_seconds: Option<u64>,
        waiting_on: Option<Value>,
        proposed_watch: Option<Value>,
        proposed_watch_dry_run: Option<
            crate::companion_integrations::playbook_watch_admission::PlaybookWatchDryRun,
        >,
    ) -> Result<Value, CoreError> {
        let waiting_on = waiting_on
            .map(serde_json::from_value::<termloop_domain::PlaybookWaitingOn>)
            .transpose()
            .map_err(|_| {
                CoreError::InvalidParams(format!(
                    "{EVALUATION_REPORT_GUIDANCE_PREFIX}waitingOn takes kind (githubRun, pullRequest, jiraIssue, agentWork, connector, watch, or other), reference, and watchId only."
                ))
            })?
            .map_or(Ok(None), |waiting_on| {
                if waiting_on.is_valid() {
                    Ok(Some(waiting_on))
                } else {
                    Err(CoreError::InvalidParams(format!(
                        "{EVALUATION_REPORT_GUIDANCE_PREFIX}waitingOn needs a plain reference without spaces for every kind except agentWork and other, and a watchId for kind watch."
                    )))
                }
            })?;
        let proposed_watch = proposed_watch
            .map(crate::companion_integrations::playbook_watch_admission::parse_proposed_watch)
            .transpose()?
            .map(|(watch, _)| watch);
        if proposed_watch
            .as_ref()
            .is_some_and(|watch| !watch.is_valid())
        {
            return Err(CoreError::InvalidParams(format!(
                "{EVALUATION_REPORT_GUIDANCE_PREFIX}proposedWatch.command must start with a plain executable that is not a shell or interpreter, and may use {{ref}} once per argument."
            )));
        }
        let waiting_kind = waiting_on.as_ref().map(|waiting_on| waiting_on.kind);
        let evidence = self.with_what_was_left_out(check_id, evidence);
        let blocked = (verdict == termloop_domain::PlaybookStepVerdict::Blocked)
            .then(|| (evidence.clone(), criteria.clone()));
        self.stage_playbook_evaluation_criteria(token, check_id, criteria)?;
        self.finish_playbook_evaluation_report(token, check_id, |runtime, evaluation, now| {
            if runtime.is_step_trial(check_id) {
                let outcome = match verdict {
                    termloop_domain::PlaybookStepVerdict::Passed => Outcome::Passed,
                    termloop_domain::PlaybookStepVerdict::Waiting => Outcome::Waiting,
                    termloop_domain::PlaybookStepVerdict::Blocked => Outcome::Blocked,
                };
                return runtime.finish_step_trial(check_id, outcome, evidence, now);
            }
            if let Some(pair) = change_comparison::pair_of(&evaluation.assignment) {
                return runtime.finish_change_comparison(
                    &evaluation.capability,
                    &evaluation.task_id,
                    &pair,
                    verdict,
                    evidence,
                    now,
                );
            }
            let mut result = runtime.apply_playbook_step_verdicts(
                &evaluation.capability,
                vec![StewardStepVerdict {
                    task_id: evaluation.task_id.clone(),
                    verdict,
                    evidence,
                    due_in_seconds,
                    waiting_on,
                }],
                termloop_platform::generate_opaque_id(),
                now,
            )?;
            // A refused proposal never refuses the verdict it came with. A
            // wait Core already reads itself needs no watch of the Project's.
            if let Some(watch) = proposed_watch
                && !waiting_kind.is_some_and(|kind| {
                    runtime.reads_wait_kind_itself(&evaluation.capability.project_id, kind)
                })
                && let step_id = runtime
                    .claimed_step_milestone(&evaluation.capability)
                    .map(|milestone| milestone.id.clone())
                && let Ok(Some(proposal)) = runtime.propose_playbook_watch(
                    &evaluation.task_id,
                    step_id.as_deref(),
                    watch,
                    proposed_watch_dry_run.as_ref(),
                    now,
                )
            {
                result["watchProposal"] = proposal;
            }
            runtime.remember_answered_step(evaluation);
            if let Some((evidence, criteria)) = blocked
                && let Some(milestone_id) = evaluation.assignment["step"]["milestoneId"].as_str()
                // What could not be looked at gives a fixer nothing to fix.
                && !runtime.step_has_technical_error(&evaluation.task_id, milestone_id)
            {
                runtime.request_playbook_fix(
                    &evaluation.capability.project_id,
                    &evaluation.task_id,
                    milestone_id,
                    evidence,
                    &criteria,
                );
            }
            Ok(result)
        })
    }

    /// The evaluator observed the step's send-back condition. TermLoop alone
    /// decides whether the step's limit still allows sending the Task back.
    pub fn complete_playbook_evaluation_rewind(
        &mut self,
        token: &str,
        check_id: &str,
        evidence: String,
        criteria: Vec<termloop_domain::PlaybookCriterionCheck>,
    ) -> Result<Value, CoreError> {
        self.stage_playbook_evaluation_criteria(token, check_id, criteria)?;
        let evidence = self.with_what_was_left_out(check_id, evidence);
        self.finish_playbook_evaluation_report(token, check_id, |runtime, evaluation, now| {
            if runtime.is_step_trial(check_id) {
                return runtime.finish_step_trial(check_id, Outcome::Rewound, evidence, now);
            }
            if change_comparison::pair_of(&evaluation.assignment).is_some() {
                return Err(CoreError::InvalidParams(format!(
                    "{EVALUATION_REPORT_GUIDANCE_PREFIX}a comparison is satisfied, blocked, or pending, never rewind."
                )));
            }
            runtime.apply_playbook_step_rewind(
                &evaluation.capability,
                &evaluation.task_id,
                evidence,
                termloop_platform::generate_opaque_id(),
                now,
            )
        })
    }

    fn with_what_was_left_out(&self, check_id: &str, evidence: String) -> String {
        let evaluation = self.playbook_evaluation.evaluations.get(check_id);
        let Some((evaluation, step_id)) = evaluation.and_then(|evaluation| {
            let step_id = evaluation.assignment["step"]["milestoneId"].as_str()?;
            Some((evaluation, step_id))
        }) else {
            return evidence;
        };
        let project_id = &evaluation.capability.project_id;
        self.naming_what_was_left_out(project_id, step_id, check_id, evidence)
    }

    /// Holds the report's criteria on its own authenticated evaluation so the
    /// receipt finished by the verdict carries them. A refused report leaves
    /// them staged only until the evaluator's next accepted attempt replaces them.
    fn stage_playbook_evaluation_criteria(
        &mut self,
        token: &str,
        check_id: &str,
        criteria: Vec<termloop_domain::PlaybookCriterionCheck>,
    ) -> Result<(), CoreError> {
        if !termloop_domain::playbook_criteria_are_valid(&criteria) {
            return Err(CoreError::InvalidParams("criteria".into()));
        }
        let evaluation = self.authenticated_playbook_evaluation(token)?;
        submitted_check_matches(&evaluation, check_id)?;
        if let Some(current) = self.playbook_evaluation.evaluations.get_mut(check_id) {
            current.criteria = criteria;
        }
        Ok(())
    }

    pub(crate) fn staged_evaluation_criteria(
        &self,
        check_id: &str,
    ) -> Vec<termloop_domain::PlaybookCriterionCheck> {
        self.playbook_evaluation
            .evaluations
            .get(check_id)
            .map(|evaluation| evaluation.criteria.clone())
            .unwrap_or_default()
    }

    fn finish_playbook_evaluation_report(
        &mut self,
        token: &str,
        check_id: &str,
        apply: impl FnOnce(&mut Self, &PlaybookEvaluation, u64) -> Result<Value, CoreError>,
    ) -> Result<Value, CoreError> {
        let evaluation = self.authenticated_playbook_evaluation(token)?;
        submitted_check_matches(&evaluation, check_id)?;
        if !evaluation.read {
            return Err(CoreError::InvalidParams(format!(
                "{EVALUATION_REPORT_GUIDANCE_PREFIX}call playbook_evaluation_read first, then resubmit the same report with the checkId it returns."
            )));
        }
        self.only_show_moved_trial(check_id);
        let now = termloop_platform::current_epoch_ms();
        let result = self
            .validate_playbook_evaluation(&evaluation, now)
            .and_then(|()| apply(self, &evaluation, now));
        let result = match result {
            Err(CoreError::TrackerReportStale) => {
                if let Some(evaluation) = self.playbook_evaluation.evaluations.get_mut(check_id) {
                    evaluation.report_rejected = true;
                }
                return Err(CoreError::TrackerReportStale);
            }
            result => result?,
        };
        self.keep_step_conversation(check_id);
        self.playbook_evaluation.evaluations.remove(check_id);
        self.mcp_authorizer.remove(&evaluation.session_id);
        Ok(
            json!({"projectId": evaluation.capability.project_id, "sessionId": evaluation.session_id, "result": result}),
        )
    }

    pub fn fail_playbook_evaluation_launch(&mut self, check_id: &str) -> Result<Value, CoreError> {
        if let Some(result) =
            self.block_unattended_evaluation(check_id, unattended::EVALUATOR_DID_NOT_START)
        {
            return Ok(result);
        }
        let fresh = self
            .playbook_evaluation
            .evaluations
            .get(check_id)
            .is_some_and(|evaluation| evaluation.source_session_id.is_none());
        self.interrupt_evaluation_record(
            check_id,
            termloop_domain::PlaybookEvaluationOutcome::Failed,
            if fresh {
                "The evaluator could not start."
            } else {
                "The evaluation fork could not start."
            },
        )?;
        let result = if let Some(evaluation) =
            self.playbook_evaluation.evaluations.get(check_id).cloned()
        {
            if self
                .validate_playbook_evaluation(&evaluation, termloop_platform::current_epoch_ms())
                .is_ok()
            {
                self.defer_playbook_evaluation(
                    &StewardRoutineClaim {
                        capability: Some(evaluation.capability),
                        result: evaluation.assignment,
                    },
                    if fresh {
                        "evaluatorUnavailable"
                    } else {
                        "forkUnavailable"
                    },
                )?
            } else {
                self.release_steward_routine_claim(&evaluation.capability);
                json!({"status": "idle"})
            }
        } else {
            json!({"status": "idle"})
        };
        if let Some(evaluation) = self.playbook_evaluation.evaluations.remove(check_id) {
            self.mcp_authorizer.remove(&evaluation.session_id);
            self.pending_agent_forks.remove(&evaluation.session_id);
        }
        Ok(result)
    }

    pub fn retire_playbook_evaluator_descriptor(
        &mut self,
        session_id: &str,
    ) -> Result<(), CoreError> {
        let session = self
            .store
            .sessions()
            .iter()
            .find(|s| s.id == session_id)
            .ok_or(CoreError::NotFound)?;
        if session.process.template_ref.as_deref() != Some(EVALUATOR_TEMPLATE)
            || self
                .playbook_evaluation
                .evaluations
                .values()
                .any(|e| e.session_id == session_id)
            || self.playbook_fixer.has_session(session_id)
            || self.agent_work.has_session(session_id)
            || self.workflow_assistant.has_session(session_id)
            || self.requests.has_session(session_id)
            || self.outside_actions.has_session(session_id)
            || self.step_helpers.has_session(session_id)
            || self
                .terminal
                .contains_session(session_id)
                .map_err(crate::terminal_error)?
            || self.codex_runtimes.contains_key(session_id)
            || self.resume_reservations.contains(session_id)
            || matches!(
                session.resume_failure,
                Some(
                    termloop_domain::ResumeFailureReason::RuntimeOwnershipUncertain
                        | termloop_domain::ResumeFailureReason::RuntimeConflict
                )
            )
        {
            return Err(CoreError::CapabilityDenied);
        }
        // An abandoned temporary evaluator is never resumed. With no managed
        // runtime, reservation, or uncertain ownership, retire its descriptor.
        if session.lifecycle_state != "exited" {
            self.store
                .mark_session_exited(&self.write_authority, session_id)
                .map_err(crate::store_error)?;
        }
        self.store
            .delete_session_descriptor(&self.write_authority, session_id)
            .map_err(crate::store_error)?;
        let retired = self.retire_closed_session_runtime(session_id);
        debug_assert!(retired.is_none());
        self.mcp_authorizer.remove(session_id);
        Ok(())
    }

    pub fn session_is_running(&self, session_id: &str) -> bool {
        self.store.sessions().iter().any(|session| {
            session.id == session_id
                && session.lifecycle_state == "running"
                && session.runtime_epoch == self.runtime_epoch
        })
    }

    pub fn obsolete_playbook_evaluator_sessions(&mut self) -> Result<Vec<String>, CoreError> {
        let now = termloop_platform::current_epoch_ms();
        let current = self
            .store
            .tracker_configurations()
            .iter()
            .map(|r| r.id.as_str())
            .collect::<std::collections::HashSet<_>>();
        self.playbook_evaluation
            .waiting
            .retain(|(id, _), _| current.contains(id.as_str()));
        let checks = self.playbook_evaluation.evaluations.keys().cloned();
        for check_id in checks.collect::<Vec<_>>() {
            self.only_show_moved_trial(&check_id);
        }
        self.block_stuck_unattended_evaluations(now);
        let stale = self
            .playbook_evaluation
            .evaluations
            .iter()
            .filter_map(|(id, evaluation)| {
                let exited = self.store.sessions().iter().any(|session| {
                    session.id == evaluation.session_id
                        && (session.lifecycle_state != "running"
                            || session.runtime_epoch != evaluation.runtime_epoch)
                });
                let reason = if exited && evaluation.unattended {
                    "The evaluator exited before recording a result."
                } else if exited {
                    "The fork agent exited before recording a result."
                } else if evaluation.report_rejected {
                    "The check changed before its result was recorded, so the step will be checked again."
                } else if self.validate_playbook_evaluation(evaluation, now).is_err() {
                    "The check expired or its Task, pipeline, or Steward changed before a result was recorded."
                } else {
                    return None;
                };
                // An unattended evaluator that read its step and then ended
                // without a recorded verdict did start, so "could not start"
                // would be the wrong reason and would hide the answer the step
                // already has. Its claim is handed back to wait the step's
                // retry delay. Every other evaluator is watched in its
                // terminal and leaves the step shown as waiting.
                let ended_after_reading = exited && evaluation.read && evaluation.unattended;
                Some((id.clone(), reason, ended_after_reading))
            })
            .collect::<Vec<_>>();
        for (id, reason, ended_after_reading) in stale {
            let ended = if ended_after_reading {
                reason
            } else {
                STEP_TRIAL_CHANGED
            };
            if self.end_step_trial_evaluation(&id, ended) {
                continue;
            }
            self.interrupt_evaluation_record(
                &id,
                termloop_domain::PlaybookEvaluationOutcome::Interrupted,
                reason,
            )?;
            let rejected = self
                .playbook_evaluation
                .evaluations
                .get(&id)
                .filter(|evaluation| evaluation.report_rejected)
                .cloned();
            let ended = self
                .playbook_evaluation
                .evaluations
                .get(&id)
                .filter(|_| ended_after_reading)
                .cloned();
            if let Some(evaluation) = ended {
                let retry_delay_ms = self
                    .claimed_step_milestone(&evaluation.capability)
                    .map_or(0, |milestone| {
                        milestone.retry_delay_seconds.saturating_mul(1_000)
                    });
                self.postpone_playbook_step(
                    &evaluation.capability,
                    now.saturating_add(retry_delay_ms),
                );
                self.playbook_evaluation.evaluations.remove(&id);
                self.mcp_authorizer.remove(&evaluation.session_id);
                self.pending_agent_forks.remove(&evaluation.session_id);
            } else if let Some(evaluation) = rejected {
                // The fork worked and answered a question that no longer
                // matched. Hand the claim back so the step is asked again on
                // its own cadence instead of waiting for another fork.
                self.release_steward_routine_claim(&evaluation.capability);
                self.playbook_evaluation.evaluations.remove(&id);
                self.mcp_authorizer.remove(&evaluation.session_id);
                self.pending_agent_forks.remove(&evaluation.session_id);
            } else {
                self.fail_playbook_evaluation_launch(&id)?;
            }
        }
        self.playbook_evaluation
            .activity
            .retain(|id, _| self.store.sessions().iter().any(|s| s.id == *id));
        Ok(self
            .store
            .sessions()
            .iter()
            .filter(|s| {
                // A Task archive or close owns the Sessions it parked and
                // refuses termination, so offering one here would only retry
                // forever. It returns to this sweep once the Task restores it.
                s.process.template_ref.as_deref() == Some(EVALUATOR_TEMPLATE)
                    && !self.session_is_archive_suspended(&s.id)
                    && !self.pending_agent_forks.contains(&s.id)
                    && !self
                        .playbook_evaluation
                        .evaluations
                        .values()
                        .any(|e| e.session_id == s.id)
                    && !self.playbook_fixer.has_session(&s.id)
                    && !self.agent_work.has_session(&s.id)
                    && !self.workflow_assistant.has_session(&s.id)
                    && !self.requests.has_session(&s.id)
                    && !self.outside_actions.has_session(&s.id)
                    && !self.sets_up_with_session(&s.id)
                    && !self.step_helpers.has_session(&s.id)
            })
            .map(|s| s.id.clone())
            .collect())
    }
}

pub mod cache_packages;
pub mod cache_warm_up;
pub(crate) mod change_comparison;
pub(crate) mod commit_ci;
pub mod environment_setup;
pub mod kept_builds;
pub(crate) mod pull_request_facts;
pub(crate) mod repository_rules;
pub(crate) mod review_feedback;
pub(crate) mod run_commands;
pub(crate) mod unattended;
pub(crate) mod unchanged;
pub mod workspace;
pub mod workspace_worktree;

#[cfg(test)]
pub(crate) mod tests;
