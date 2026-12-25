//! The delivery pipeline engine: which Task is focused at which question,
//! when it may be asked again, and what one run answers.
//!
//! A step is a per-Task job. The engine keeps advancing one ready Task through
//! consecutive questions, then yields to the next ready Task when the focused
//! one waits or finishes. This prevents one broad question from sweeping every
//! Task and producing interleaved pipeline movement.
//!
//! Nothing here runs on a clock. A question exists as work only while its
//! focused Task is due; with nobody ready it is never claimed.

use std::collections::HashMap;

use crate::{CoreError, CoreRuntime};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
pub use termloop_domain::PlaybookStepVerdict;
pub(crate) mod exits;
pub(crate) use exits::exit_line;
#[cfg(test)]
pub(crate) use exits::tests as exit_tests;
mod hand_decision;
mod head_commit;
pub(crate) mod lines;
pub(crate) use hand_decision::project as project_hand_decision;
mod rewind;
pub(crate) mod steward_request;
mod technical_error;
mod watching;
pub(crate) use lines::LineProgress;
pub(crate) use rewind::RestartWatch;

use termloop_domain::{
    PendingRoutineFinding, PlaybookConfiguration, PlaybookGateKind, PlaybookLine,
    PlaybookMilestone, PlaybookPosition, PlaybookStepEvaluator, PlaybookStepProgress,
    PlaybookStewardWake, PlaybookStewardWakeReason, PlaybookTaskRoute,
    ROUTINE_PENDING_FINDINGS_MAX, ROUTINE_RECENT_SOURCE_KEYS_MAX, ROUTINE_RELATED_TASKS_MAX,
    RoutineActionHandling, TaskRecord, TaskStatus, TrackerConfiguration, TrackerReport,
    TrackerReportKind,
};

/// One Task standing at a question, and when it may be asked about again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybookWaitingTask {
    pub task_id: String,
    pub title: String,
    pub due_at_epoch_ms: u64,
    /// What the last run said about this Task, if it has been asked before.
    pub last_evidence: Option<String>,
    /// The steps before this question that the Task has already passed, in
    /// pipeline order, so a check never re-derives its own prerequisites.
    pub passed_earlier_steps: Vec<PlaybookPassedStep>,
    /// The Task Agent's own unverified report about this question, if it
    /// made one. Context for the evaluator, never proof.
    pub agent_report: Option<Value>,
}

/// One earlier step a Task has passed, as recorded. A step set by the user
/// from Task details is passed exactly like a checked one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybookPassedStep {
    pub milestone_id: String,
    pub title: String,
    pub evidence: String,
    pub decided_at_epoch_ms: u64,
}

impl PlaybookPassedStep {
    pub(crate) fn to_json(&self) -> Value {
        json!({
            "milestoneId": self.milestone_id,
            "title": self.title,
            "verdict": PlaybookStepVerdict::Passed,
            "evidence": self.evidence,
            "decidedAtEpochMs": self.decided_at_epoch_ms,
        })
    }
}

/// One question and the exact focused Task waiting at it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybookStepAssignment {
    pub project_id: String,
    pub milestone: PlaybookMilestone,
    /// Exactly one Task. The wire shape remains an array so the assignment
    /// contract can stay uniform, but the scheduler never batches Tasks.
    pub waiting: Vec<PlaybookWaitingTask>,
    /// The earliest moment this Task may be answered.
    pub due_at_epoch_ms: u64,
}

/// Where the verdict about to be recorded comes from.
enum StepAnswerKind {
    /// Somebody answered the step's question.
    Given,
    /// TermLoop stopped the step itself. It never takes the step's no exit.
    Unanswered,
    /// Nobody could answer; see `technical_error.rs`.
    TechnicalError { needs: Option<String> },
}

/// One Steward-reported answer for one Task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StewardStepVerdict {
    pub task_id: String,
    pub verdict: PlaybookStepVerdict,
    pub evidence: String,
    /// Seconds from this report until the action the unpassed step waits for
    /// comes due, when the evaluator declared one.
    pub due_in_seconds: Option<u64>,
    /// What the unpassed step waits for, when the evaluator named it. Core
    /// watches a watchable wait itself and wakes the Steward only when it
    /// changes.
    pub waiting_on: Option<termloop_domain::PlaybookWaitingOn>,
}

/// One open Task, where it stands in one line of its Project's pipeline, and
/// the answers that put it there. See `lines`.
#[derive(Clone)]
pub(crate) struct PipelineStanding<'a> {
    pub(crate) task: &'a TaskRecord,
    pub(crate) line: PlaybookLine,
    pub(crate) progress: LineProgress,
    /// Whether the step it stands at is asked.
    pub(crate) asks: bool,
    /// The same whoever's change it is: what runs already may finish while
    /// its developer is off, and nothing new starts.
    pub(crate) open: bool,
    /// Counted from the first step of the Playbook, whatever the line.
    pub(crate) position: PlaybookPosition,
    /// Of every line.
    pub(crate) answers: Vec<&'a PlaybookStepProgress>,
    /// The Task's path, when it walks a Playbook with exits.
    pub(crate) route: Option<&'a PlaybookTaskRoute>,
}

impl<'a> PipelineStanding<'a> {
    fn answer_for(&self, milestone_id: &str) -> Option<&'a PlaybookStepProgress> {
        self.answers
            .iter()
            .copied()
            .find(|answer| answer.milestone_id == milestone_id)
    }

    /// A Task that has never been asked is due the moment it arrives; one told
    /// "not yet" waits out the step's delay.
    fn due_at_epoch_ms(&self, milestone_id: &str) -> u64 {
        self.answer_for(milestone_id)
            .and_then(|answer| answer.next_attempt_at_epoch_ms)
            .unwrap_or(0)
    }

    /// The passed answers for every step before `index`, in the order the
    /// Task walked them.
    fn passed_earlier_steps(
        &self,
        milestones: &[PlaybookMilestone],
        index: usize,
    ) -> Vec<PlaybookPassedStep> {
        let earlier: Vec<&PlaybookMilestone> = match self.route {
            Some(route) => route
                .steps_before(&milestones[index].id)
                .filter_map(|id| milestones.iter().find(|milestone| milestone.id == id))
                .collect(),
            None => milestones[self.line.start..index].iter().collect(),
        };
        earlier
            .into_iter()
            .filter_map(|milestone| {
                let answer = self.answer_for(&milestone.id)?;
                (answer.routine_id == milestone.routine_id
                    && answer.verdict == PlaybookStepVerdict::Passed)
                    .then(|| PlaybookPassedStep {
                        milestone_id: milestone.id.clone(),
                        title: milestone.title.clone(),
                        evidence: answer.evidence.clone(),
                        decided_at_epoch_ms: answer.decided_at_epoch_ms,
                    })
            })
            .collect()
    }
}

impl CoreRuntime {
    /// Sets one open Task at an exact level of its Project's active pipeline,
    /// as decided on the server's own connection without a reason.
    pub fn set_task_playbook_position(
        &mut self,
        project_id: &str,
        task_id: &str,
        passed_milestone_count: u64,
        expected_playbook_revision: u64,
        expected_revision: u64,
        decided_at_epoch_ms: u64,
    ) -> Result<Value, CoreError> {
        self.set_task_playbook_position_by(
            project_id,
            task_id,
            passed_milestone_count,
            expected_playbook_revision,
            expected_revision,
            termloop_domain::PlaybookHandDecision::local(),
            decided_at_epoch_ms,
        )
    }

    /// Sets one open Task at an exact level of its Project's active pipeline.
    /// Position remains derived state: the command atomically rebuilds this
    /// Task's current answers so exactly the first `passed_milestone_count`
    /// questions are passed and every later answer is absent. Each step this
    /// decision newly passes records who passed it and why; on a Task
    /// imported from a pull request it holds for the current head commit only.
    /// The move takes no exit, so it spends no step entry and forgets none,
    /// except that a stopped Task starts counting again.
    ///
    /// With independent lines the move stays in the line the change is said
    /// to stand in, see `moved_line`, and every other line keeps its answers
    /// and its path.
    #[allow(clippy::too_many_arguments)]
    pub fn set_task_playbook_position_by(
        &mut self,
        project_id: &str,
        task_id: &str,
        passed_milestone_count: u64,
        expected_playbook_revision: u64,
        expected_revision: u64,
        decision: termloop_domain::PlaybookHandDecision,
        decided_at_epoch_ms: u64,
    ) -> Result<Value, CoreError> {
        let decision = hand_decision::admitted(self.product, decision)?;
        if expected_revision != self.store.revision() {
            return Err(CoreError::RevisionConflict);
        }
        let task = self
            .store
            .tasks()
            .iter()
            .find(|task| task.id == task_id)
            .ok_or(CoreError::NotFound)?;
        if task.project_id != project_id {
            return Err(CoreError::NotFound);
        }
        if task.archived_at_epoch_ms.is_some() {
            return Err(CoreError::TaskArchived {
                task_id: task_id.to_owned(),
            });
        }
        if task.status != TaskStatus::Open {
            return Err(CoreError::InvalidParams(
                "Task must be open to change its delivery pipeline position".into(),
            ));
        }
        self.require_change_is_on(task_id)?;

        let playbook = self
            .store
            .playbook_for_project(project_id)
            .ok_or(CoreError::NotFound)?
            .clone();
        if playbook.revision != expected_playbook_revision {
            return Err(CoreError::RevisionConflict);
        }
        let passed_milestone_count = usize::try_from(passed_milestone_count)
            .map_err(|_| CoreError::InvalidParams("passedMilestoneCount".into()))?;
        if passed_milestone_count > playbook.milestones.len() {
            return Err(CoreError::InvalidParams("passedMilestoneCount".into()));
        }

        let current_answers = self
            .store
            .playbook_step_progress()
            .iter()
            .filter(|answer| answer.task_id == task_id)
            .cloned()
            .collect::<Vec<_>>();
        let standing =
            lines::moved_line(self.task_line_standings(task_id), passed_milestone_count)?;
        let line = standing.line;
        // On its branch already, the line's first step answers itself.
        let passed_milestone_count = if passed_milestone_count == line.start
            && line.starts_on_branch
            && standing.progress == LineProgress::Started
            && standing.position != PlaybookPosition::At(line.start)
        {
            line.start + 1
        } else {
            passed_milestone_count
        };
        let previous_position = standing.position;
        let was_stopped = previous_position == PlaybookPosition::Stopped;
        let from_passed = match previous_position {
            PlaybookPosition::At(index) => index,
            PlaybookPosition::Done => line.end,
            PlaybookPosition::Stopped => standing
                .route
                .and_then(|route| route.last_exit.as_ref())
                .and_then(|exit| {
                    playbook
                        .milestones
                        .iter()
                        .position(|milestone| milestone.id == exit.milestone_id)
                })
                .unwrap_or(line.start),
        };
        let route = self
            .walking_route(&playbook, &line, task_id, previous_position)
            .map(|known| PlaybookTaskRoute {
                entries: if was_stopped {
                    Vec::new()
                } else {
                    known.entries
                },
                ..line.route_in_order(
                    task_id,
                    &playbook.milestones,
                    passed_milestone_count - line.start,
                )
            });
        // A person passing a pull request's step vouches for the commit they
        // looked at, exactly like an agent's verdict.
        let reviewed_head_oid = self
            .pull_request_task_head_oid(task_id)
            .filter(|oid| termloop_domain::valid_commit_oid(oid))
            .map(str::to_owned);
        let of_other_lines = current_answers
            .iter()
            .filter(|answer| line.leaves_out(&playbook.milestones, &answer.milestone_id))
            .cloned();
        let answers = playbook.milestones[line.start..passed_milestone_count]
            .iter()
            .map(|milestone| {
                current_answers
                    .iter()
                    .find(|answer| {
                        answer.milestone_id == milestone.id
                            && answer.routine_id == milestone.routine_id
                            && answer.verdict == PlaybookStepVerdict::Passed
                            // Commits pushed while the Task was stopped took no
                            // pass back; the person now vouches for the head.
                            && (!was_stopped
                                || answer.reviewed_head_oid.is_none()
                                || answer.reviewed_head_oid == reviewed_head_oid)
                    })
                    .cloned()
                    .unwrap_or_else(|| {
                        let (steward_request, steward_request_count) =
                            self.steward_request_with_held(task_id, &milestone.id, None, 0);
                        PlaybookStepProgress {
                            reviewed_head_oid: reviewed_head_oid.clone(),
                            hand_decision: Some(decision.clone()),
                            reading_only: false,
                            task_id: task_id.to_owned(),
                            milestone_id: milestone.id.clone(),
                            routine_id: milestone.routine_id.clone(),
                            verdict: PlaybookStepVerdict::Passed,
                            evidence: "Position set manually from Task details.".into(),
                            decided_at_epoch_ms,
                            next_attempt_at_epoch_ms: None,
                            evaluator: termloop_domain::PlaybookStepEvaluator::User,
                            deterministic_fallback: None,
                            rewind_count: 0,
                            pull_request_number: None,
                            due_at_epoch_ms: None,
                            steward_request,
                            steward_request_count,
                            on_enter_sent_at_epoch_ms: None,
                            backoff_delay_ms: None,
                            waiting_on: None,
                            waiting_since_epoch_ms: None,
                            answered_for: None,
                            technical_error: None,
                        }
                    })
            })
            .chain(of_other_lines)
            .collect::<Vec<_>>();
        let next_step = playbook.milestones[..line.end].get(passed_milestone_count);
        // Answers keep attribution only on the steps this decision newly
        // passes; the Task's last manual move records every hand-given move,
        // backward and same-position ones included.
        let manual_move = hand_decision::manual_move(
            task_id,
            decision,
            from_passed,
            passed_milestone_count,
            &playbook,
            decided_at_epoch_ms,
        );

        self.store
            .set_task_playbook_position_by_hand(
                &self.write_authority,
                project_id,
                task_id,
                answers,
                manual_move,
                route,
                expected_revision,
            )
            .map_err(crate::store_error)?;
        // The manually passed steps took their held requests over; only the
        // step the Task now stands at may still be waiting for its first answer.
        self.pending_playbook_steward_requests.release_steps(
            task_id,
            line.steps(&playbook.milestones),
            next_step.map(|milestone| milestone.id.as_str()),
        );

        // A report claimed before this explicit user decision must not arrive
        // later and move the Task again. Cancelling the old standing question
        // fences that claim; the newly selected question is due immediately.
        // A check running for a different Task at that step is independent of
        // this move and keeps its claim.
        if let PlaybookPosition::At(index) = previous_position {
            self.tracker_runtime
                .cancel_step_task_check(&playbook.milestones[index].routine_id, task_id);
        }
        if let Some(milestone) = next_step {
            self.tracker_runtime
                .schedule_tracker_now(&milestone.routine_id, decided_at_epoch_ms);
        }

        let mut result = json!({
            "taskId": task_id,
            "passedMilestoneCount": passed_milestone_count,
            "stateRevision": self.store.revision(),
        });
        if was_stopped {
            result["stepEntriesReset"] = json!(true);
        }
        Ok(result)
    }

    /// Where every open Task of this Project stands in every line, from one
    /// pass over the stored answers. Every question of the pipeline is read
    /// from this, so each Task's position is derived once rather than once per
    /// Routine.
    pub(crate) fn pipeline_standings<'a>(
        &'a self,
        playbook: &PlaybookConfiguration,
    ) -> Vec<PipelineStanding<'a>> {
        self.standings_of(playbook, |_| true)
    }

    fn standings_of<'a>(
        &'a self,
        playbook: &PlaybookConfiguration,
        of: impl Fn(&TaskRecord) -> bool,
    ) -> Vec<PipelineStanding<'a>> {
        self.standings_of_any(playbook, |task| {
            task.status == TaskStatus::Open && task.archived_at_epoch_ms.is_none() && of(task)
        })
    }

    /// The same for Tasks that are closed or archived too.
    fn standings_of_any<'a>(
        &'a self,
        playbook: &PlaybookConfiguration,
        of: impl Fn(&TaskRecord) -> bool,
    ) -> Vec<PipelineStanding<'a>> {
        let tasks = self
            .store
            .tasks()
            .iter()
            .filter(|task| task.project_id == playbook.project_id && of(task))
            .collect::<Vec<_>>();
        let mut by_task: HashMap<&str, Vec<&PlaybookStepProgress>> = tasks
            .iter()
            .map(|task| (task.id.as_str(), Vec::new()))
            .collect();
        for progress in self.store.playbook_step_progress() {
            if let Some(answers) = by_task.get_mut(progress.task_id.as_str()) {
                answers.push(progress);
            }
        }
        let lines = playbook.lines();
        tasks
            .into_iter()
            .flat_map(|task| {
                let answers = by_task.remove(task.id.as_str()).unwrap_or_default();
                let on_since = self.task_on_since(task);
                lines
                    .iter()
                    .map(|line| {
                        self.line_standing(playbook, *line, task, on_since, answers.clone())
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    fn line_standing<'a>(
        &'a self,
        playbook: &PlaybookConfiguration,
        line: PlaybookLine,
        task: &'a TaskRecord,
        on_since: Option<u64>,
        answers: Vec<&'a PlaybookStepProgress>,
    ) -> PipelineStanding<'a> {
        let route = self
            .store
            .playbook_line_route(&task.id, line.key(&playbook.milestones));
        let (progress, open) =
            self.line_progress(playbook, &line, &task.id, &answers, route, on_since);
        let position = if progress == LineProgress::Started {
            line.position(&playbook.milestones, &answers, route)
        } else {
            PlaybookPosition::At(line.start)
        };
        PipelineStanding {
            task,
            line,
            progress,
            asks: open
                && on_since.is_some_and(|since| {
                    self.chain_goes_on(playbook, &task.id, position, &answers, since)
                }),
            open,
            position,
            answers,
            route,
        }
    }

    /// The one position of an open Task on its Project's active pipeline, with
    /// its answers. With independent lines this is only what a client without
    /// them is told: what acts on a step asks for the line of that step.
    pub(crate) fn task_playbook_position(
        &self,
        task_id: &str,
    ) -> Option<(PlaybookPosition, Vec<PlaybookStepProgress>)> {
        let standings = self.task_line_standings(task_id);
        if standings.is_empty() {
            return None;
        }
        let standing = lines::single_standing(standings);
        Some((
            standing.position,
            standing.answers.into_iter().cloned().collect(),
        ))
    }

    /// The evaluator models of the step this Task stands at, when that step
    /// is evaluated by `routine_id` and names its own. `None` follows the
    /// Project's Playbook evaluator settings.
    pub(crate) fn playbook_step_evaluator_models(
        &self,
        task_id: &str,
        routine_id: &str,
    ) -> Option<termloop_domain::PlaybookStepEvaluatorModels> {
        self.task_line_standings(task_id)
            .iter()
            .filter_map(|standing| self.step_at(standing))
            .find(|milestone| milestone.routine_id == routine_id)?
            .evaluator_models
            .clone()
    }

    /// The automatic steps this open Task is asked right now, one in each of
    /// its lines at most, as their Routines and their own stored due times.
    /// Human gates and finished lines have none.
    pub(crate) fn playbook_automatic_steps_for_task(&self, task_id: &str) -> Vec<(String, u64)> {
        self.task_line_standings(task_id)
            .iter()
            .filter(|standing| standing.asks)
            .filter_map(|standing| {
                let milestone = self.step_at(standing)?;
                (milestone.gate == PlaybookGateKind::Automatic).then(|| {
                    (
                        milestone.routine_id.clone(),
                        standing.due_at_epoch_ms(&milestone.id),
                    )
                })
            })
            .collect()
    }

    /// The first of them, which is the only one without independent lines.
    #[cfg(test)]
    pub(crate) fn playbook_automatic_step_for_task(&self, task_id: &str) -> Option<(String, u64)> {
        self.playbook_automatic_steps_for_task(task_id)
            .into_iter()
            .next()
    }

    /// The pipeline this Routine's Project is walking, if both still exist.
    fn routine_playbook(&self, routine_id: &str) -> Option<&PlaybookConfiguration> {
        let routine = self
            .store
            .tracker_configurations()
            .iter()
            .find(|routine| routine.id == routine_id)?;
        self.store.playbook_for_project(&routine.project_id)
    }

    /// The next question this step Routine asks, for the next Task standing at
    /// it whose own check is not already running.
    ///
    /// Each Task is independent: Tasks at other steps never compete for this
    /// step, and a Task being checked never blocks another. Ready Tasks sort
    /// before delayed Tasks, then by the same rank/id ordering used on the
    /// Task board. A single run contains exactly one Task and one question.
    pub(crate) fn playbook_step_assignment(
        &self,
        routine_id: &str,
    ) -> Option<PlaybookStepAssignment> {
        if let Some(task_id) = self.step_run_now_task_id(routine_id)
            && !self.step_task_is_checked(routine_id, task_id)
        {
            return self.askable_step_assignment(routine_id, task_id);
        }
        let playbook = self.routine_playbook(routine_id)?;
        let standings = self.pipeline_standings(playbook);
        let mut focused: Option<((u64, u64, String), PlaybookStepAssignment)> = None;
        for standing in standings {
            let PlaybookPosition::At(index) = standing.position else {
                continue;
            };
            let milestone = &playbook.milestones[index];
            if milestone.routine_id != routine_id
                || !standing.asks
                || self.step_task_is_checked(routine_id, &standing.task.id)
                || self.playbook_task_left_out(&playbook.project_id, &standing.task.id)
                || self
                    .held_by_pull_request(&standing.task.id, milestone)
                    .is_some()
            {
                continue;
            }
            // A failed or expired check delays only its own Task.
            // A pull-request nudge only brings the wait forward; a failed
            // check's back-off still holds.
            let due_at_epoch_ms = standing
                .due_at_epoch_ms(&milestone.id)
                .min(self.step_nudge_epoch_ms(routine_id, &standing.task.id))
                .max(self.step_retry_not_before_epoch_ms(routine_id, &standing.task.id));
            let priority = (
                due_at_epoch_ms,
                standing.task.rank,
                standing.task.id.clone(),
            );
            let assignment = PlaybookStepAssignment {
                project_id: playbook.project_id.clone(),
                milestone: milestone.clone(),
                waiting: vec![PlaybookWaitingTask {
                    task_id: standing.task.id.clone(),
                    title: standing.task.title.clone(),
                    due_at_epoch_ms,
                    last_evidence: standing
                        .answer_for(&milestone.id)
                        .map(|answer| answer.evidence.clone())
                        .filter(|evidence| !evidence.is_empty()),
                    passed_earlier_steps: standing
                        .passed_earlier_steps(&playbook.milestones, index),
                    agent_report: self
                        .current_agent_step_report(&standing.task.id, milestone)
                        .map(|report| report.evaluator_context()),
                }],
                due_at_epoch_ms,
            };
            if focused
                .as_ref()
                .is_none_or(|(current_priority, _)| priority < *current_priority)
            {
                focused = Some((priority, assignment));
            }
        }
        focused.map(|(_, assignment)| assignment)
    }

    /// The same, while the question may be asked anew. A check that already
    /// runs may still answer one that is not: its pull request merged since.
    pub(crate) fn askable_step_assignment(
        &self,
        routine_id: &str,
        task_id: &str,
    ) -> Option<PlaybookStepAssignment> {
        self.playbook_step_assignment_for_task(routine_id, task_id)
            .filter(|assignment| self.step_is_asked(task_id, &assignment.milestone.id))
    }

    /// The current question for one explicitly selected Task, provided this
    /// Routine owns that exact question.
    pub(crate) fn playbook_step_assignment_for_task(
        &self,
        routine_id: &str,
        task_id: &str,
    ) -> Option<PlaybookStepAssignment> {
        let playbook = self.routine_playbook(routine_id)?;
        let standing = self
            .standings_of(playbook, |task| task.id == task_id)
            .into_iter()
            .find(|standing| {
                standing.progress == LineProgress::Started
                    && standing.stands_at_routine(&playbook.milestones, routine_id)
            })?;
        let PlaybookPosition::At(index) = standing.position else {
            return None;
        };
        let milestone = &playbook.milestones[index];
        if self.playbook_task_left_out(&playbook.project_id, task_id) {
            return None;
        }
        let due_at_epoch_ms = standing.due_at_epoch_ms(&milestone.id);
        Some(PlaybookStepAssignment {
            project_id: playbook.project_id.clone(),
            milestone: milestone.clone(),
            waiting: vec![PlaybookWaitingTask {
                task_id: standing.task.id.clone(),
                title: standing.task.title.clone(),
                due_at_epoch_ms,
                last_evidence: standing
                    .answer_for(&milestone.id)
                    .map(|answer| answer.evidence.clone())
                    .filter(|evidence| !evidence.is_empty()),
                passed_earlier_steps: standing.passed_earlier_steps(&playbook.milestones, index),
                agent_report: self
                    .current_agent_step_report(&standing.task.id, milestone)
                    .map(|report| report.evaluator_context()),
            }],
            due_at_epoch_ms,
        })
    }

    /// The question of a step for a Task that need not stand there. What an
    /// earlier check of the step said is left out, so that it is asked anew.
    pub(crate) fn step_assignment_for_trial(
        &self,
        project_id: &str,
        milestone_id: &str,
        task_id: &str,
    ) -> Option<PlaybookStepAssignment> {
        let playbook = self.store.playbook_for_project(project_id)?;
        let index = playbook
            .milestones
            .iter()
            .position(|milestone| milestone.id == milestone_id)?;
        let standing = self.task_line_of_step(task_id, milestone_id)?;
        Some(PlaybookStepAssignment {
            project_id: project_id.to_owned(),
            milestone: playbook.milestones[index].clone(),
            waiting: vec![PlaybookWaitingTask {
                task_id: standing.task.id.clone(),
                title: standing.task.title.clone(),
                due_at_epoch_ms: 0,
                last_evidence: None,
                passed_earlier_steps: standing.passed_earlier_steps(&playbook.milestones, index),
                agent_report: None,
            }],
            due_at_epoch_ms: 0,
        })
    }

    /// When this on-demand Routine next has something to answer, or `None`
    /// when no Task stands at any question it owns.
    ///
    /// Only the Routine owning the focused Task's current question has work.
    /// Every other step stays unscheduled until that Task waits or completes.
    pub(crate) fn playbook_step_due_epoch_ms(&self, routine_id: &str) -> Option<u64> {
        self.playbook_step_assignment(routine_id)
            .map(|assignment| assignment.due_at_epoch_ms)
    }

    /// The question this exact claim was issued for, as the step of the
    /// pipeline it belongs to.
    pub(crate) fn claimed_step_milestone(
        &self,
        capability: &super::tracker_runtime::TrackerCheckCapability,
    ) -> Option<&PlaybookMilestone> {
        let milestone_id = self.claimed_step_milestone_id(capability)?;
        self.routine_playbook(&capability.tracker_id)?
            .milestones
            .iter()
            .find(|milestone| milestone.id == milestone_id)
    }

    pub(crate) fn step_waiting_finding_is_current(
        &self,
        configuration: &TrackerConfiguration,
        finding: &PendingRoutineFinding,
    ) -> bool {
        if configuration.trigger_mode.is_scheduled()
            || finding.routine_generation != configuration.generation
            || finding.related_task_ids.len() != 1
        {
            return false;
        }
        let Some(playbook) = self.store.playbook_for_project(&configuration.project_id) else {
            return false;
        };
        self.standings_of(playbook, |task| task.id == finding.related_task_ids[0])
            .into_iter()
            .find(|standing| {
                standing.asks && standing.stands_at_routine(&playbook.milestones, &configuration.id)
            })
            .is_some_and(|standing| {
                super::tracker_runtime::is_routine_problem_source_key(&finding.source_key)
                    || self
                        .step_at(&standing)
                        .and_then(|milestone| standing.answer_for(&milestone.id))
                        .is_some_and(|answer| {
                            matches!(
                                answer.verdict,
                                PlaybookStepVerdict::Waiting | PlaybookStepVerdict::Blocked
                            ) && answer.evidence == finding.evidence
                        })
            })
    }

    /// The steps the Task of a current step-waiting finding has already
    /// passed, so the Steward reads its prerequisites instead of inferring
    /// them from the evidence text. `None` for any other finding.
    pub(crate) fn step_finding_passed_earlier_steps(
        &self,
        configuration: &TrackerConfiguration,
        finding: &PendingRoutineFinding,
    ) -> Option<Vec<PlaybookPassedStep>> {
        if configuration.trigger_mode.is_scheduled() || finding.related_task_ids.len() != 1 {
            return None;
        }
        let playbook = self.store.playbook_for_project(&configuration.project_id)?;
        let standing = self
            .standings_of(playbook, |task| task.id == finding.related_task_ids[0])
            .into_iter()
            .find(|standing| standing.stands_at_routine(&playbook.milestones, &configuration.id))?;
        let PlaybookPosition::At(index) = standing.position else {
            return None;
        };
        Some(standing.passed_earlier_steps(&playbook.milestones, index))
    }

    /// Records one run's answer for its exact focused Task and finishes the
    /// claim. This is the on-demand counterpart of
    /// `complete_steward_routine`: a step check reports verdicts, not findings.
    pub fn report_steward_step_verdicts(
        &mut self,
        capability: &super::tracker_runtime::TrackerCheckCapability,
        verdicts: Vec<StewardStepVerdict>,
        report_id: String,
        completed_at_epoch_ms: u64,
    ) -> Result<Value, CoreError> {
        if self
            .playbook_evaluation
            .evaluations
            .contains_key(&capability.check_id)
        {
            return Err(CoreError::CapabilityDenied);
        }
        self.apply_playbook_step_verdicts(capability, verdicts, report_id, completed_at_epoch_ms)
    }

    /// The Steward fallback's counterpart of an evaluator's send-back report.
    pub fn report_steward_step_rewind(
        &mut self,
        capability: &super::tracker_runtime::TrackerCheckCapability,
        task_id: &str,
        evidence: String,
        report_id: String,
        completed_at_epoch_ms: u64,
    ) -> Result<Value, CoreError> {
        if self
            .playbook_evaluation
            .evaluations
            .contains_key(&capability.check_id)
        {
            return Err(CoreError::CapabilityDenied);
        }
        self.apply_playbook_step_rewind(
            capability,
            task_id,
            evidence,
            report_id,
            completed_at_epoch_ms,
        )
    }

    pub(crate) fn apply_playbook_step_verdicts(
        &mut self,
        capability: &super::tracker_runtime::TrackerCheckCapability,
        verdicts: Vec<StewardStepVerdict>,
        report_id: String,
        completed_at_epoch_ms: u64,
    ) -> Result<Value, CoreError> {
        self.record_step_verdicts(
            capability,
            verdicts,
            report_id,
            completed_at_epoch_ms,
            StepAnswerKind::Given,
        )
    }

    /// Records a block that nobody gave as an answer, such as an evaluator
    /// that never reported. It never takes the step's no exit.
    pub(crate) fn block_unanswered_playbook_step(
        &mut self,
        capability: &super::tracker_runtime::TrackerCheckCapability,
        verdict: StewardStepVerdict,
        report_id: String,
        completed_at_epoch_ms: u64,
    ) -> Result<Value, CoreError> {
        self.record_step_verdicts(
            capability,
            vec![verdict],
            report_id,
            completed_at_epoch_ms,
            StepAnswerKind::Unanswered,
        )
    }

    fn record_step_verdicts(
        &mut self,
        capability: &super::tracker_runtime::TrackerCheckCapability,
        verdicts: Vec<StewardStepVerdict>,
        report_id: String,
        completed_at_epoch_ms: u64,
        kind: StepAnswerKind,
    ) -> Result<Value, CoreError> {
        let answered = matches!(kind, StepAnswerKind::Given);
        let mut configuration = self.validate_current_check(capability, completed_at_epoch_ms)?;
        if configuration.trigger_mode.is_scheduled() {
            return Err(CoreError::InvalidParams("verdicts".into()));
        }
        // The question answered is the one this claim was issued for. The
        // board may have moved on since; answering the newest question with a
        // run that read the old one would record a verdict nobody asked for.
        // Only the claimed Task's own position decides that. Another Task
        // moving or becoming due never invalidates this Task's answer.
        let milestone_id = self
            .claimed_step_milestone_id(capability)
            .ok_or(CoreError::TrackerReportStale)?;
        let task_id = self
            .claimed_step_task_id(capability)
            .ok_or(CoreError::TrackerReportStale)?;
        let assignment = self
            .playbook_step_assignment_for_task(&capability.tracker_id, &task_id)
            .filter(|assignment| {
                assignment.milestone.id == milestone_id && assignment.waiting[0].task_id == task_id
            })
            .ok_or(CoreError::TrackerReportStale)?;
        if verdicts.len() != assignment.waiting.len() {
            return Err(CoreError::TrackerReportInvalid);
        }
        // Who answered is a property of the claim: a deterministic read marks
        // its claim before recording through this same path, and a Routine
        // run carries any reason the deterministic read could not decide.
        let (evaluator, deterministic_fallback) = self.claimed_step_evaluation(capability);
        // An agent's answer holds for the pull request head it was given; a
        // deterministic read is re-read from the host on every check.
        let reviewed_head_oid = (evaluator == PlaybookStepEvaluator::Routine)
            .then(|| self.claimed_step_head_oid(capability))
            .flatten();
        let mut answers = Vec::with_capacity(verdicts.len());
        let mut reached_due = Vec::with_capacity(verdicts.len());
        let mut previous_waits = Vec::with_capacity(verdicts.len());
        let watches = self
            .store
            .playbook_for_project(&assignment.project_id)
            .map(|playbook| playbook.watches.clone())
            .unwrap_or_default();
        for verdict in &verdicts {
            let evidence = plain_evidence(&verdict.evidence);
            let evidence = evidence.trim();
            if evidence.is_empty()
                || evidence.len() > termloop_domain::PLAYBOOK_EVIDENCE_MAX_BYTES
                || !assignment
                    .waiting
                    .iter()
                    .any(|task| task.task_id == verdict.task_id)
                || answers
                    .iter()
                    .any(|answer: &PlaybookStepProgress| answer.task_id == verdict.task_id)
            {
                return Err(CoreError::TrackerReportInvalid);
            }
            if verdict
                .due_in_seconds
                .is_some_and(|seconds| seconds > termloop_domain::PLAYBOOK_DUE_IN_MAX_SECONDS)
                || verdict
                    .waiting_on
                    .as_ref()
                    .is_some_and(|waiting_on| !waiting_on.is_valid())
            {
                return Err(CoreError::TrackerReportInvalid);
            }
            let previous = self.store.playbook_step_progress().iter().find(|answer| {
                answer.task_id == verdict.task_id && answer.milestone_id == assignment.milestone.id
            });
            let unpassed = verdict.verdict != PlaybookStepVerdict::Passed;
            // The wait this answer continues: an earlier unpassed answer at
            // the same step for the same Routine. A pass ends it.
            let previous_wait = previous.filter(|answer| {
                answer.verdict != PlaybookStepVerdict::Passed
                    && answer.routine_id == assignment.milestone.routine_id
            });
            let waiting_on = verdict.waiting_on.clone().filter(|_| unpassed);
            let waiting_since_epoch_ms = unpassed.then(|| {
                previous_wait.map_or(completed_at_epoch_ms, |answer| {
                    answer
                        .waiting_since_epoch_ms
                        .unwrap_or(answer.decided_at_epoch_ms)
                })
            });
            let backoff_delay_ms = repeated_answer_delay_ms(
                &assignment.milestone,
                previous,
                verdict.verdict,
                evaluator,
            );
            // A wait Core can watch itself needs the evaluator again only as a
            // slow fallback: the watch brings the check forward on a change.
            let watchable = waiting_on
                .as_ref()
                .is_some_and(|waiting_on| waiting_on.watch_arguments(&watches).is_some())
                && !self.check_waits_for_another_look(
                    &capability.check_id,
                    verdict.verdict,
                    waiting_on.as_ref(),
                );
            let due_at_epoch_ms = (verdict.verdict != PlaybookStepVerdict::Passed)
                .then(|| {
                    stable_due_at_epoch_ms(
                        previous.and_then(|answer| answer.due_at_epoch_ms),
                        verdict.due_in_seconds.map(|seconds| {
                            completed_at_epoch_ms.saturating_add(seconds.saturating_mul(1_000))
                        }),
                        completed_at_epoch_ms,
                    )
                })
                .flatten();
            // The due time this check reached: the one it keeps, or the one
            // it replaces with a declaration further ahead, which was still
            // reached first.
            let reached = |due: Option<u64>| due.filter(|due| *due <= completed_at_epoch_ms);
            reached_due.push(
                reached(due_at_epoch_ms)
                    .or_else(|| reached(previous.and_then(|answer| answer.due_at_epoch_ms))),
            );
            let (steward_request, steward_request_count) = self.steward_request_with_held(
                &verdict.task_id,
                &assignment.milestone.id,
                previous.and_then(|answer| answer.steward_request.as_ref()),
                previous.map_or(0, |answer| answer.steward_request_count),
            );
            answers.push(PlaybookStepProgress {
                task_id: verdict.task_id.clone(),
                milestone_id: assignment.milestone.id.clone(),
                routine_id: assignment.milestone.routine_id.clone(),
                verdict: verdict.verdict,
                evidence: evidence.to_owned(),
                decided_at_epoch_ms: completed_at_epoch_ms,
                next_attempt_at_epoch_ms: unpassed.then(|| {
                    let delayed = completed_at_epoch_ms.saturating_add(if watchable {
                        backoff_delay_ms.max(WATCHED_WAIT_FALLBACK_DELAY_MS)
                    } else {
                        backoff_delay_ms
                    });
                    // A declared due time still ahead is checked then, however
                    // far the step's own delay has backed off, but never sooner
                    // than the minimum spacing: an evaluator re-declaring
                    // "due in a minute" must not turn the step into a poll.
                    due_at_epoch_ms
                        .filter(|due| *due > completed_at_epoch_ms)
                        .map_or(delayed, |due| {
                            delayed.min(
                                due.max(completed_at_epoch_ms.saturating_add(DUE_MIN_SPACING_MS)),
                            )
                        })
                }),
                evaluator,
                deterministic_fallback,
                // The send-back limit counts across this step's answers, so
                // a later pass or wait never resets it.
                rewind_count: previous.map_or(0, |answer| answer.rewind_count),
                pull_request_number: previous.and_then(|answer| answer.pull_request_number),
                due_at_epoch_ms,
                steward_request,
                steward_request_count,
                on_enter_sent_at_epoch_ms: previous_wait
                    .filter(|_| unpassed)
                    .and_then(|answer| answer.on_enter_sent_at_epoch_ms),
                backoff_delay_ms: unpassed.then_some(backoff_delay_ms),
                waiting_on,
                waiting_since_epoch_ms,
                reviewed_head_oid: reviewed_head_oid.clone(),
                hand_decision: None,
                reading_only: evaluator == PlaybookStepEvaluator::Routine
                    && self.check_only_reads(&capability.check_id),
                answered_for: self
                    .answered_for(&capability.check_id)
                    .filter(|_| answered && unpassed),
                technical_error: self.technical_error_of(
                    &assignment.project_id,
                    verdict,
                    &kind,
                    previous,
                    completed_at_epoch_ms,
                ),
            });
            previous_waits.push(previous_wait.cloned());
        }
        // Only a step's own evaluator asks its fixer.
        let for_fixer = self
            .playbook_evaluation
            .evaluations
            .contains_key(&capability.check_id)
            // One comparing two pull requests says nothing a fixer of the
            // first could act on.
            && deterministic_fallback
                != Some(termloop_domain::PlaybookDeterministicFallback::ChangeComparison);
        // A run answers for exactly one Task.
        let route_move = answers.first().filter(|_| answered).and_then(|answer| {
            self.planned_exit(
                &assignment.project_id,
                answer,
                for_fixer,
                completed_at_epoch_ms,
            )
        });
        let actions = answers.first().filter(|_| answered).map(|answer| {
            self.planned_actions(
                &assignment.project_id,
                answer,
                for_fixer,
                completed_at_epoch_ms,
            )
        });
        let exit_taken = route_move.as_ref().map(|moved| moved.taken.clone());
        let step_answers = answers
            .iter()
            .map(|answer| {
                (
                    (answer.task_id.clone(), answer.milestone_id.clone()),
                    answered
                        && for_fixer
                        && exit_taken.is_none()
                        && answer.technical_error.is_none()
                        && answer.verdict == PlaybookStepVerdict::Blocked,
                )
            })
            .collect::<Vec<_>>();
        let mut new_pending_findings = Vec::new();
        let mut steward_review_required = false;
        let every_check = assignment.milestone.steward_delivery
            == termloop_domain::PlaybookStewardDelivery::EveryCheck;
        // An already-visible proposal owns the decision channel: a finding the
        // Steward has already been shown stays quiet behind it.
        let proposal_pending = self.companion_has_pending_proposal(&configuration.project_id);
        // Nobody acts on an answer that came in after its developer was
        // turned off.
        let acts = self.change_is_on(&task_id);
        let mut wakes = Vec::with_capacity(answers.len());
        for (index, answer) in answers.iter().enumerate() {
            if answer.verdict == PlaybookStepVerdict::Passed {
                configuration
                    .pending_routine_findings
                    .retain(|finding| !finding.related_task_ids.contains(&answer.task_id));
                wakes.push(steward_wake(acts, PlaybookStewardWakeReason::StepPassed));
                continue;
            }
            // The Task left the step on its no: there is no wait to review.
            if exit_taken.is_some() {
                configuration
                    .pending_routine_findings
                    .retain(|finding| !finding.related_task_ids.contains(&answer.task_id));
                wakes.push(steward_wake(acts, PlaybookStewardWakeReason::ExitTaken));
                continue;
            }
            // A finding is the wait's state, never its prose: the verdict,
            // what it waits for, the due time it reached, and whether it has
            // stalled. The same state checked again wakes nobody.
            let due_reached = reached_due[index];
            let previous_wait = previous_waits[index].as_ref();
            let stalled = is_stalled(answer.waiting_since_epoch_ms, answer.decided_at_epoch_ms);
            let source_key =
                step_waiting_source_key(&assignment.milestone.id, answer, due_reached, stalled);
            let change = wait_change(previous_wait, answer, due_reached, stalled);
            let existing_index = configuration
                .pending_routine_findings
                .iter()
                .position(|finding| finding.related_task_ids.contains(&answer.task_id));
            let title = assignment
                .waiting
                .iter()
                .find(|task| task.task_id == answer.task_id)
                .map(|task| task.title.as_str())
                .unwrap_or(answer.task_id.as_str());
            let summary = waiting_summary(title, &assignment.milestone.title, answer, stalled);
            if change == PlaybookStewardWakeReason::Unchanged && !every_check {
                // Nothing the Steward decides on moved. A finding it is
                // already holding keeps its current observation, silently.
                if let Some(existing_index) = existing_index {
                    let existing = &mut configuration.pending_routine_findings[existing_index];
                    existing.source_key = source_key.clone();
                    existing.summary = summary;
                    existing.evidence = answer.evidence.clone();
                }
                if !configuration.recent_source_keys.contains(&source_key) {
                    configuration.recent_source_keys.push(source_key);
                }
                wakes.push(steward_wake(false, PlaybookStewardWakeReason::Unchanged));
                continue;
            }
            // A step delivering every check hands even an unchanged wait over.
            let change = if change == PlaybookStewardWakeReason::Unchanged {
                PlaybookStewardWakeReason::EveryCheck
            } else {
                change
            };
            if !acts || configuration.action_handling == RoutineActionHandling::Off {
                // A wait can come back to a state seen before, and a repeated
                // key would have the store refuse the whole answer.
                if !configuration.recent_source_keys.contains(&source_key) {
                    configuration.recent_source_keys.push(source_key);
                }
                wakes.push(steward_wake(
                    false,
                    PlaybookStewardWakeReason::ActionHandlingOff,
                ));
                continue;
            }
            if let Some(existing_index) = existing_index {
                // The change refines the decision the Steward already holds:
                // it keeps its identity and carries the new state.
                let existing = &mut configuration.pending_routine_findings[existing_index];
                existing.source_key = source_key.clone();
                existing.summary = summary;
                existing.evidence = answer.evidence.clone();
                existing.source_references.clear();
                existing.created_at_epoch_ms = completed_at_epoch_ms;
                if !configuration.recent_source_keys.contains(&source_key) {
                    configuration.recent_source_keys.push(source_key);
                }
                steward_review_required |= !proposal_pending;
                wakes.push(if proposal_pending {
                    steward_wake(false, PlaybookStewardWakeReason::ProposalPending)
                } else {
                    steward_wake(true, change)
                });
                continue;
            }
            // A change measured against this step's own previous answer
            // always wakes, even back to a state seen before (A → B → A). Only
            // a first answer is matched against what the Steward already handled.
            let source_seen = configuration.recent_source_keys.contains(&source_key);
            let already_handled = previous_wait.is_none() && source_seen;
            if already_handled && !every_check {
                wakes.push(steward_wake(
                    false,
                    PlaybookStewardWakeReason::AlreadyHandled,
                ));
                continue;
            }
            if configuration.pending_routine_findings.len() + new_pending_findings.len()
                >= ROUTINE_PENDING_FINDINGS_MAX
            {
                // Leave the source unprocessed so a later retry can surface it
                // after the bounded current review queue has capacity.
                wakes.push(steward_wake(
                    false,
                    PlaybookStewardWakeReason::FindingQueueFull,
                ));
                continue;
            }
            if !source_seen {
                configuration.recent_source_keys.push(source_key.clone());
            }
            steward_review_required |= !proposal_pending;
            wakes.push(if proposal_pending {
                steward_wake(false, PlaybookStewardWakeReason::ProposalPending)
            } else if already_handled {
                steward_wake(true, PlaybookStewardWakeReason::EveryCheck)
            } else {
                steward_wake(true, change)
            });
            new_pending_findings.push(PendingRoutineFinding {
                id: format!("{report_id}-{index}"),
                source_key,
                routine_generation: configuration.generation,
                summary,
                evidence: answer.evidence.clone(),
                source_references: vec![],
                related_task_ids: vec![answer.task_id.clone()],
                created_at_epoch_ms: completed_at_epoch_ms,
            });
        }
        if configuration.recent_source_keys.len() > ROUTINE_RECENT_SOURCE_KEYS_MAX {
            configuration.recent_source_keys.drain(
                ..configuration
                    .recent_source_keys
                    .len()
                    .saturating_sub(ROUTINE_RECENT_SOURCE_KEYS_MAX),
            );
        }
        configuration
            .pending_routine_findings
            .extend(new_pending_findings.iter().cloned());

        let passed = answers
            .iter()
            .filter(|answer| answer.verdict == PlaybookStepVerdict::Passed)
            .collect::<Vec<_>>();
        let message = std::iter::once(format!(
            "{} — {} of {} Task(s) passed.",
            assignment.milestone.title,
            passed.len(),
            answers.len(),
        ))
        .chain(answers.iter().zip(&wakes).map(|(answer, wake)| {
            format!(
                "- {} {}: {}\n  Steward {}: {}.",
                answer.task_id,
                match answer.verdict {
                    PlaybookStepVerdict::Passed => "passed",
                    PlaybookStepVerdict::Waiting => "pending",
                    PlaybookStepVerdict::Blocked => "blocked",
                },
                answer.evidence,
                if wake.requested {
                    "asked to review"
                } else {
                    "not woken"
                },
                wake.reason.describe(),
            )
        }))
        .chain(exit_taken.iter().map(exit_line))
        .collect::<Vec<_>>()
        .join("\n");
        let report = TrackerReport {
            id: report_id,
            project_id: capability.project_id.clone(),
            routine_id: capability.tracker_id.clone(),
            check_id: capability.check_id.clone(),
            generation: capability.generation,
            kind: TrackerReportKind::Success,
            message,
            source_references: Vec::new(),
            // Only a Task that moved is named.
            related_task_ids: answers
                .iter()
                .filter(|answer| {
                    answer.verdict == PlaybookStepVerdict::Passed || exit_taken.is_some()
                })
                .take(ROUTINE_RELATED_TASKS_MAX)
                .map(|answer| answer.task_id.clone())
                .collect(),
            created_at_epoch_ms: completed_at_epoch_ms,
        };
        if !report.is_valid() {
            return Err(CoreError::TrackerReportInvalid);
        }
        configuration.last_check_started_at_epoch_ms = Some(capability.claimed_at_epoch_ms);
        configuration.last_attempt_at_epoch_ms = Some(completed_at_epoch_ms);
        configuration.last_successful_report_at_epoch_ms = Some(completed_at_epoch_ms);
        configuration.updated_at_epoch_ms = completed_at_epoch_ms;
        self.store
            .record_playbook_step_progress_with_routine(
                &self.write_authority,
                &assignment.project_id,
                answers.clone(),
                configuration.clone(),
                self.completed_evaluation_record(&capability.check_id, &answers[0])
                    .map(|mut record| {
                        record.steward_wake = Some(wakes[0]);
                        record.exit_taken = exit_taken.clone();
                        record
                    }),
                route_move,
                actions.unwrap_or_default(),
                self.store.revision(),
            )
            .map_err(verdict_not_recorded)?;
        self.finish_steward_step_check(capability, completed_at_epoch_ms, &configuration);
        for answer in &answers {
            self.pending_playbook_steward_requests
                .release(&answer.task_id, &answer.milestone_id);
            self.settle_agent_step_report(
                &answer.task_id,
                &answer.milestone_id,
                capability.claimed_at_epoch_ms,
                // A Task that left the step has nothing more to be checked there.
                if exit_taken.is_some() {
                    PlaybookStepVerdict::Passed
                } else {
                    answer.verdict
                },
                completed_at_epoch_ms,
            );
        }
        for (step, is_no) in step_answers {
            if is_no {
                self.playbook_evaluation.noes_for_fixer.insert(step);
            } else {
                self.playbook_evaluation.noes_for_fixer.remove(&step);
            }
        }
        if exit_taken.is_some() {
            self.ask_step_after_exit(&task_id, &milestone_id, completed_at_epoch_ms);
        }
        self.push_runtime_report(report);
        // The pull request may have moved on while this answer was being
        // checked; then it is asked again about the current head. The answer
        // itself is already committed, so a refused release only leaves it
        // for the next source refresh to retry.
        let _ = self.release_superseded_head_verdicts(&[task_id], completed_at_epoch_ms);
        let still_waiting = answers.len() - passed.len();
        let blocked = answers
            .iter()
            .filter(|answer| answer.verdict == PlaybookStepVerdict::Blocked)
            .count();
        let mut result = json!({
            "status": "verdictsRecorded",
            "milestoneId": assignment.milestone.id,
            "passedCount": passed.len(),
            "waitingCount": still_waiting,
            "blockedCount": blocked,
            "newPendingFindingCount": new_pending_findings.len(),
            "stewardReviewRequired": steward_review_required,
            "stewardWakes": answers.iter().zip(&wakes).map(|(answer, wake)| json!({
                "taskId": answer.task_id,
                "requested": wake.requested,
                "reason": wake.reason,
            })).collect::<Vec<_>>(),
            "stateRevision": self.store.revision(),
        });
        if let Some(exit) = exit_taken {
            result["exitTaken"] = json!(exit);
        }
        Ok(result)
    }

    /// The board's current runtime state: who is standing where, and when each
    /// question is asked again. Derived on every read; nothing here is stored.
    pub fn playbook_runtime(&self, params: Value) -> Result<Value, CoreError> {
        let project_id = crate::required_string(&params, "projectId")?;
        if !self.project_exists(&project_id) {
            return Err(CoreError::NotFound);
        }
        let Some(playbook) = self.store.playbook_for_project(&project_id) else {
            let mut view = json!({
                "activePipelineName": "",
                "processingTaskId": null,
                "processingTaskIds": [],
                "evaluation": null,
                "evaluations": [],
                "steps": [],
                "doneTaskIds": [],
                "stateRevision": self.store.revision(),
            });
            self.project_off_changes(&project_id, &mut view);
            return Ok(view);
        };
        let mut waiting_at = vec![Vec::<String>::new(); playbook.milestones.len()];
        let mut done_task_ids = Vec::new();
        // Whoever knows lines reads them in `taskLines`; the rest of the view
        // gives each Task its one position.
        let every_line = self.pipeline_standings(playbook);
        let singles = lines::single_standings(&every_line);
        for standing in &singles {
            match standing.position {
                PlaybookPosition::At(index) => waiting_at[index].push(standing.task.id.clone()),
                PlaybookPosition::Done => done_task_ids.push(standing.task.id.clone()),
                // Named with its reason in `stoppedTasks`.
                PlaybookPosition::Stopped => {}
            }
        }
        let project_task_ids = self
            .store
            .tasks()
            .iter()
            .filter(|task| task.project_id == project_id)
            .map(|task| task.id.as_str())
            .collect::<std::collections::HashSet<_>>();
        let steps = playbook
            .milestones
            .iter()
            .enumerate()
            .map(|(index, milestone)| {
                let progress = self
                    .store
                    .playbook_step_progress()
                    .iter()
                    .filter(|entry| {
                        entry.milestone_id == milestone.id
                            && entry.routine_id == milestone.routine_id
                            && project_task_ids.contains(entry.task_id.as_str())
                    })
                    .map(|entry| {
                        let mut row = json!({
                            "taskId": entry.task_id,
                            "verdict": entry.verdict,
                            "evidence": entry.evidence,
                            "decidedAtEpochMs": entry.decided_at_epoch_ms,
                            "nextAttemptAtEpochMs": entry.next_attempt_at_epoch_ms,
                            "evaluator": entry.evaluator,
                            "deterministicFallback": entry.deterministic_fallback,
                            "rewindCount": entry.rewind_count,
                            "pullRequestNumber": entry.pull_request_number,
                        });
                        // The schema has no null for either: a row without a
                        // wait omits both.
                        if let Some(waiting_on) = &entry.waiting_on {
                            row["waitingOn"] = json!(waiting_on);
                        }
                        if let Some(since) = entry.waiting_since_epoch_ms {
                            row["waitingSinceEpochMs"] = json!(since);
                        }
                        if let Some(oid) = &entry.reviewed_head_oid {
                            row["reviewedHeadOid"] = json!(oid);
                        }
                        if entry.reading_only {
                            row["readingOnly"] = json!(true);
                        }
                        hand_decision::project(entry, &mut row);
                        technical_error::project(entry, &mut row);
                        row
                    })
                    .collect::<Vec<_>>();
                let standing_here = every_line
                    .iter()
                    .filter(|standing| standing.position == PlaybookPosition::At(index))
                    .map(|standing| standing.task.id.clone())
                    .collect::<Vec<_>>();
                let mut step = json!({
                    "milestoneId": milestone.id,
                    "routineId": milestone.routine_id,
                    "agentReports": self.agent_step_report_projections(milestone, &standing_here),
                    "waitingTaskIds": waiting_at[index],
                    "progress": progress,
                    "nextAttemptAtEpochMs": self
                        .tracker_runtime_next_due_epoch_ms(&milestone.routine_id),
                });
                if milestone
                    .team_agent_id
                    .as_deref()
                    .is_some_and(|agent| self.only_reads_here(&project_id, agent))
                {
                    step["readingOnly"] = json!(true);
                }
                step
            })
            .collect::<Vec<_>>();
        // Every Task with its own running check is processing at once.
        let processing_task_ids = playbook
            .milestones
            .iter()
            .flat_map(|milestone| self.current_step_checks(&milestone.routine_id))
            .filter_map(|capability| self.claimed_step_task_id(&capability))
            .fold(Vec::new(), |mut ids, task_id| {
                if !ids.contains(&task_id) {
                    ids.push(task_id);
                }
                ids
            });
        let mut evaluations = playbook
            .milestones
            .iter()
            .flat_map(|milestone| self.playbook_evaluation_projections(&milestone.routine_id))
            .collect::<Vec<_>>();
        evaluations.sort_by_key(|value| value["mode"] == "waitingForTaskAgent");
        let last_manual_moves = self
            .store
            .playbook_manual_moves()
            .iter()
            .filter(|manual_move| project_task_ids.contains(manual_move.task_id.as_str()))
            .map(hand_decision::project_manual_move)
            .collect::<Vec<_>>();
        // A pipeline that asks nothing has nobody standing on it; every open
        // Task is reported as done rather than invented into a first step.
        let mut view = json!({
            "activePipelineName": playbook.active_pipeline_name,
            "processingTaskId": processing_task_ids.first(),
            "processingTaskIds": processing_task_ids,
            "evaluation": evaluations.first(),
            "evaluations": evaluations,
            "steps": steps,
            "doneTaskIds": done_task_ids,
            "stateRevision": self.store.revision(),
        });
        // Omitted when no Task was moved by hand, so the view reads as before.
        if !last_manual_moves.is_empty() {
            view["lastManualMoves"] = json!(last_manual_moves);
        }
        self.project_routes(&singles, &mut view);
        self.project_lines(playbook, &every_line, &mut view);
        self.project_off_changes(&project_id, &mut view);
        self.project_playbook_fixers(&project_id, &mut view);
        self.project_playbook_actions(&project_id, &mut view);
        self.project_step_trials(&project_id, &mut view);
        Ok(view)
    }
}

/// The longest a repeated unchanged Routine answer pushes its next check out,
/// unless the step's own delay is already longer.
const REPEATED_ANSWER_DELAY_MAX_MS: u64 = 30 * 60 * 1_000;

/// How long to wait before asking a Routine the same question again.
///
/// Each Routine answer runs a whole evaluator Agent, so a step that keeps
/// answering the same unpassed verdict doubles its wait from the step's own
/// delay up to `REPEATED_ANSWER_DELAY_MAX_MS`. The previous wait is read back
/// from the stored answer, so nothing new is persisted. A different verdict, a
/// deterministic answer, or a Playbook edit restarts from the step's delay,
/// and a nudge still brings the next check forward.
pub(crate) fn repeated_answer_delay_ms(
    milestone: &PlaybookMilestone,
    previous: Option<&PlaybookStepProgress>,
    verdict: PlaybookStepVerdict,
    evaluator: PlaybookStepEvaluator,
) -> u64 {
    let base = milestone.retry_delay_seconds.saturating_mul(1_000);
    if evaluator != PlaybookStepEvaluator::Routine {
        return base;
    }
    previous
        .filter(|answer| {
            answer.routine_id == milestone.routine_id
                && answer.verdict == verdict
                && answer.evaluator == PlaybookStepEvaluator::Routine
        })
        .and_then(|answer| {
            answer.backoff_delay_ms.or_else(|| {
                answer
                    .next_attempt_at_epoch_ms
                    .map(|next| next.saturating_sub(answer.decided_at_epoch_ms))
            })
        })
        .map_or(base, |previous_delay| {
            previous_delay
                .saturating_mul(2)
                .clamp(base, base.max(REPEATED_ANSWER_DELAY_MAX_MS))
        })
}

/// How far apart two declared due times may be and still name the same
/// moment. Evaluators declare due times relative to their own run, so the
/// same deadline drifts by the time between checks.
const DUE_AT_STABILITY_MS: u64 = 10 * 60 * 1_000;

/// Keeps a step's due identity across checks. A check that declares nothing
/// keeps the earlier due time, a declaration naming the same moment keeps the
/// earlier one, and once a due time is reached only a declaration clearly
/// beyond it names a new occurrence, so re-declaring "due now" after the due
/// time does not make a new finding on every check.
fn stable_due_at_epoch_ms(
    previous: Option<u64>,
    declared: Option<u64>,
    checked_at_epoch_ms: u64,
) -> Option<u64> {
    let Some(declared) = declared else {
        return previous;
    };
    let same_moment = previous.is_some_and(|previous| {
        if previous <= checked_at_epoch_ms {
            declared <= checked_at_epoch_ms.saturating_add(DUE_AT_STABILITY_MS)
        } else {
            previous.abs_diff(declared) <= DUE_AT_STABILITY_MS
        }
    });
    Some(if same_moment {
        previous.unwrap_or(declared)
    } else {
        declared
    })
}

fn steward_wake(requested: bool, reason: PlaybookStewardWakeReason) -> PlaybookStewardWake {
    PlaybookStewardWake { requested, reason }
}

/// How long a Task may wait at one step before the Steward hears that it has
/// stalled. It hears that once per wait.
const STALLED_AFTER_MS: u64 = 4 * 60 * 60 * 1_000;

/// How long a wait Core watches itself goes before the evaluator is asked
/// again anyway, in case the watch misses what the step needs.
pub(crate) const WATCHED_WAIT_FALLBACK_DELAY_MS: u64 = 2 * 60 * 60 * 1_000;

/// The nearest a declared due time can bring the next check.
pub(crate) const DUE_MIN_SPACING_MS: u64 = 5 * 60 * 1_000;

fn is_stalled(waiting_since_epoch_ms: Option<u64>, checked_at_epoch_ms: u64) -> bool {
    waiting_since_epoch_ms
        .is_some_and(|since| checked_at_epoch_ms.saturating_sub(since) >= STALLED_AFTER_MS)
}

/// What changed in this wait since the previous answer at the same step, in
/// the order the Steward most needs to hear it. A first answer is new only
/// when it already says something the Steward acts on.
fn wait_change(
    previous: Option<&PlaybookStepProgress>,
    answer: &PlaybookStepProgress,
    due_reached: Option<u64>,
    stalled: bool,
) -> PlaybookStewardWakeReason {
    let waiting_on = |progress: &PlaybookStepProgress| {
        progress
            .waiting_on
            .as_ref()
            .map(termloop_domain::PlaybookWaitingOn::identity)
    };
    let Some(previous) = previous else {
        return if answer.verdict == PlaybookStepVerdict::Blocked {
            PlaybookStewardWakeReason::NewFinding
        } else if due_reached.is_some() {
            PlaybookStewardWakeReason::DueReached
        } else if answer.waiting_on.is_some() {
            PlaybookStewardWakeReason::WaitingOnChanged
        } else if stalled {
            PlaybookStewardWakeReason::Stalled
        } else {
            PlaybookStewardWakeReason::Unchanged
        };
    };
    let previous_due_reached = previous
        .due_at_epoch_ms
        .filter(|due| *due <= previous.decided_at_epoch_ms);
    if previous.verdict != answer.verdict {
        PlaybookStewardWakeReason::VerdictChanged
    } else if waiting_on(previous) != waiting_on(answer) {
        PlaybookStewardWakeReason::WaitingOnChanged
    } else if due_reached.is_some() && due_reached != previous_due_reached {
        PlaybookStewardWakeReason::DueReached
    } else if stalled
        && !is_stalled(
            previous.waiting_since_epoch_ms,
            previous.decided_at_epoch_ms,
        )
    {
        PlaybookStewardWakeReason::Stalled
    } else {
        PlaybookStewardWakeReason::Unchanged
    }
}

fn waiting_summary(
    title: &str,
    milestone_title: &str,
    answer: &PlaybookStepProgress,
    stalled: bool,
) -> String {
    let state = match (&answer.waiting_on, answer.verdict) {
        (Some(waiting_on), _)
            if waiting_on.kind == termloop_domain::PlaybookWaitingOnKind::Connector =>
        {
            format!(
                "cannot be evaluated: {} is unavailable",
                waiting_on.reference.as_deref().unwrap_or("a connector")
            )
        }
        (Some(waiting_on), _) => format!(
            "waits for {}{}",
            waiting_on.kind.label(),
            waiting_on
                .reference
                .as_deref()
                .map(|reference| format!(" {reference}"))
                .unwrap_or_default()
        ),
        (None, PlaybookStepVerdict::Blocked) => "is blocked".to_owned(),
        (None, _) => "is waiting".to_owned(),
    };
    format!(
        "{title} {state} at “{milestone_title}”{}.",
        if stalled { " and has stalled" } else { "" }
    )
}

/// One waiting finding's identity: the wait's state, never the evaluator's
/// wording, so rephrased evidence is the same finding.
fn step_waiting_source_key(
    milestone_id: &str,
    answer: &PlaybookStepProgress,
    due_reached_at_epoch_ms: Option<u64>,
    stalled: bool,
) -> String {
    let verdict = match answer.verdict {
        PlaybookStepVerdict::Passed => "passed",
        PlaybookStepVerdict::Waiting => "waiting",
        PlaybookStepVerdict::Blocked => "blocked",
    };
    let waiting_on = answer.waiting_on.as_ref().map_or_else(
        || "none".to_owned(),
        termloop_domain::PlaybookWaitingOn::identity,
    );
    let due = due_reached_at_epoch_ms.map_or_else(|| "none".to_owned(), |due| due.to_string());
    let mut digest = Sha256::new();
    for part in [
        milestone_id,
        answer.task_id.as_str(),
        verdict,
        waiting_on.as_str(),
        due.as_str(),
        if stalled { "stalled" } else { "current" },
    ] {
        digest.update(part.as_bytes());
        digest.update([0]);
    }
    let digest = digest.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        write!(&mut hex, "{byte:02x}").expect("writing to String cannot fail");
    }
    format!("step-waiting:{hex}")
}

/// Evidence as an agent wrote it, with the control characters a stored
/// answer refuses made plain: a line break stays a line break, anything else
/// (a tab, a carriage return) becomes a space. Refusing the whole verdict
/// over a tab would leave the step unanswered for a formatting detail.
pub(crate) fn plain_evidence(text: &str) -> String {
    text.replace("\r\n", "\n")
        .chars()
        .map(|character| {
            if character.is_control() && character != '\n' {
                ' '
            } else {
                character
            }
        })
        .collect()
}

/// A verdict the store refused, named by what refused it so the evaluator and
/// the daemon log can say why. A revision conflict stays what it is.
fn verdict_not_recorded(error: termloop_store::StoreError) -> CoreError {
    let refused_by = match error {
        termloop_store::StoreError::InvalidState { rule } => rule,
        termloop_store::StoreError::ConstraintViolation => "the answer or its evaluation record",
        termloop_store::StoreError::NotFound => "a missing Routine or evaluation record",
        termloop_store::StoreError::Io(_) => "the state file write",
        other => return crate::store_error(other),
    };
    CoreError::PlaybookVerdictNotRecorded { refused_by }
}
#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;
    use termloop_domain::{
        AgentLaunchSelection, PlaybookConfiguration, PlaybookGateKind, PlaybookMilestone,
        ProcessDescriptor, RoutineTriggerMode, SessionKind, SessionRecord, StewardAgentId,
        StewardConfiguration, TaskRecord, TrackerConfiguration,
    };
    use termloop_store::{Store, issue_core_write_authority_for_composition};
    use termloop_terminal::TerminalService;

    const NOW: u64 = 1_000_000;

    fn milestone(id: &str, routine_id: &str, retry: u64) -> PlaybookMilestone {
        PlaybookMilestone {
            id: id.into(),
            title: format!("{id} completed"),
            gate: PlaybookGateKind::Automatic,
            routine_id: routine_id.into(),
            retry_delay_seconds: retry,
            approver: None,
            deterministic_check: None,
            agent_report: Default::default(),
            rewind: None,
            restart_on_new_pull_request: false,
            keep_watching: false,
            evaluator_models: None,
            team_agent_id: None,
            fixer_team_agent_id: None,
            fixer_job: None,
            active_hours: None,
            steward_delivery: Default::default(),
            on_enter: None,
            check_id: None,
            on_yes: Default::default(),
            on_no: Default::default(),
            on_yes_actions: Vec::new(),
            on_no_actions: Vec::new(),
            trials: Vec::new(),
        }
    }

    /// A Project with two stages, evaluated by two step Routines in one enabled
    /// Steward, and two open Tasks on it.
    pub(crate) fn pipeline_runtime() -> (CoreRuntime, std::path::PathBuf, String) {
        pipeline_runtime_with_steward(true)
    }

    /// The same Project, optionally without any Steward configuration.
    pub(crate) fn pipeline_runtime_with_steward(
        steward: bool,
    ) -> (CoreRuntime, std::path::PathBuf, String) {
        let root = std::env::temp_dir().join(format!(
            "termloop-core-playbook-runtime-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let mut runtime = CoreRuntime::new(
            Store::open(root.join("state.json")).unwrap(),
            issue_core_write_authority_for_composition(),
            TerminalService::default(),
            1,
        )
        .unwrap();
        let project_id = runtime
            .handle(
                "project.create",
                json!({"name":"Pipeline","folderPath":root}),
            )
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        if steward {
            let revision = runtime.store.revision();
            runtime
                .store
                .set_steward_configuration(
                    &runtime.write_authority,
                    StewardConfiguration {
                        playbook_evaluator: Default::default(),
                        auto_compaction: Default::default(),
                        project_id: project_id.clone(),

                        agent_id: StewardAgentId::Codex,
                        model: "default".into(),
                        permission: "bypassPermissions".into(),
                        reasoning: "default".into(),
                        enabled: true,

                        system_prompt: String::new(),
                        executor_session_id: None,
                        generation: 1,
                        updated_at_epoch_ms: 100,
                        always_approved_actions: Vec::new(),
                    },
                    revision,
                )
                .unwrap();
            runtime
                .store
                .attach_steward_executor_session(
                    &runtime.write_authority,
                    SessionRecord {
                        id: "steward-session".into(),
                        project_id: project_id.clone(),
                        name: Some("Pipeline Steward".into()),
                        kind: SessionKind::Agent,
                        process: ProcessDescriptor {
                            program: "codex".into(),
                            args: vec![],
                            cwd: root.to_string_lossy().into_owned(),
                            agent_id: Some("codex".into()),
                            template_ref: Some("builtin.steward.executor".into()),
                            template_version: Some(10),
                        },
                        launch_selection: AgentLaunchSelection::default(),
                        lifecycle_state: "running".into(),
                        runtime_epoch: 1,
                        archived_at_epoch_ms: None,
                        ask_to_source_session_id: None,
                        fork_source_session_id: None,
                        run_configuration_id: None,
                        improver_target: None,
                        ask_to_continuation: None,
                        resume_ref: None,
                        resume_launch_guard: None,
                        resume_failure: None,
                        hidden_in_archive: false,
                    },
                    &project_id,
                    1,
                    100,
                )
                .unwrap();
        }
        for routine_id in ["routine-pr", "routine-deploy"] {
            let revision = runtime.store.revision();
            runtime
                .store
                .set_tracker_configuration(
                    &runtime.write_authority,
                    TrackerConfiguration {
                        id: routine_id.into(),
                        project_id: project_id.clone(),
                        trigger_mode: RoutineTriggerMode::OnDemand,
                        name: routine_id.into(),
                        prompt: "Answer the pipeline question for the focused Task.".into(),
                        steward_instructions: String::new(),

                        enabled: true,
                        schedule_interval_seconds: 60,
                        generation: 1,
                        context_markdown: String::new(),
                        context_revision: 1,
                        recent_source_keys: vec![],
                        related_task_ids: vec![],
                        action_handling: termloop_domain::RoutineActionHandling::Off,
                        pending_routine_findings: vec![],
                        last_check_started_at_epoch_ms: None,
                        last_attempt_at_epoch_ms: None,
                        last_successful_report_at_epoch_ms: None,
                        updated_at_epoch_ms: 100,
                    },
                    revision,
                )
                .unwrap();
        }
        for task_id in ["task-1", "task-2"] {
            runtime
                .store
                .insert_task(
                    &runtime.write_authority,
                    TaskRecord {
                        id: task_id.into(),
                        project_id: project_id.clone(),
                        title: task_id.into(),
                        brief: None,
                        developer_notes: vec![],
                        status: termloop_domain::TaskStatus::Open,
                        archived_at_epoch_ms: None,
                        branch: None,
                        worktree: None,
                        worktree_generation: 0,
                        steward_brief_markdown: String::new(),
                        steward_brief_revision: 1,
                        rank: 0,
                        created_at_epoch_ms: 1,
                        updated_at_epoch_ms: 1,
                    },
                )
                .unwrap();
        }
        let revision = runtime.store.revision();
        runtime
            .store
            .set_playbook_configuration(
                &runtime.write_authority,
                PlaybookConfiguration {
                    project_id: project_id.clone(),
                    revision: 1,
                    active_pipeline_name: "Ship to production".into(),
                    milestones: vec![
                        milestone("pr-open", "routine-pr", 600),
                        milestone("deployed", "routine-deploy", 3600),
                    ],
                    saved_pipelines: Vec::new(),
                    active_hours: None,
                    updated_at_epoch_ms: 100,
                    watches: Vec::new(),
                    max_step_entries: None,
                    change_path: None,
                    independent_lines: None,
                },
                revision,
            )
            .unwrap();
        (runtime, root, project_id)
    }

    pub(crate) const HEAD_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    pub(crate) const HEAD_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    /// Pull request 7 of acme/widgets, as a trusted refresh observes it.
    pub(crate) fn pull_request_seven(
        root: &std::path::Path,
        head_oid: Option<&str>,
        updated_at: u64,
    ) -> crate::TaskSourceObservation {
        crate::TaskSourceObservation {
            candidates: vec![crate::TaskSourceCandidateSnapshot {
                external_id: "7".into(),
                external_ref: "acme/widgets#7".into(),
                url: "https://github.com/acme/widgets/pull/7".into(),
                title: "Fix login".into(),
                description: None,
                status_name: "Open".into(),
                assignee_display: Some("octo-cat".into()),
                updated_at: updated_at.to_string(),
                issue_type_name: None,
                epic_key: None,
                epic_summary: None,
                pull_request: Some(crate::TaskSourcePullRequestFacts {
                    number: 7,
                    repository_owner: "acme".into(),
                    repository_name: "widgets".into(),
                    base_branch: "main".into(),
                    head: termloop_domain::TaskBranchBinding {
                        repository_root: root.to_string_lossy().into_owned(),
                        name: "feature/7".into(),
                    },
                    draft: false,
                    opened_by: Some(termloop_providers::PullRequestOpener {
                        login: "octo-cat".into(),
                        bot: false,
                        opened_at_epoch_ms: Some(1),
                    }),
                    head_oid: head_oid.map(str::to_owned),
                }),
            }],
            truncated: false,
            landings: None,
            watched: None,
            changes: None,
            releases: None,
            opened: Vec::new(),
            opened_failure: None,
        }
    }

    /// One refresh of the `pr-source` pull-request source that observes pull
    /// request 7 at `head_oid`.
    pub(crate) fn refresh_pull_request_seven(
        runtime: &mut CoreRuntime,
        root: &std::path::Path,
        head_oid: Option<&str>,
        updated_at: u64,
        now: u64,
    ) {
        let generation = runtime
            .task_source_view_by_id("pr-source")
            .unwrap()
            .configuration
            .generation;
        let plan = runtime
            .prepare_task_source_refresh("pr-source", generation, now)
            .unwrap();
        runtime
            .apply_task_source_refresh(
                plan,
                crate::TaskSourceRefreshOutcome::Observed(Box::new(pull_request_seven(
                    root, head_oid, updated_at,
                ))),
                now,
            )
            .unwrap();
    }

    /// Adds an enabled pull-request source to the Project and imports pull
    /// request 7, observed at `head_oid`, as the open Task `pr-task`.
    pub(crate) fn import_pull_request_task(
        runtime: &mut CoreRuntime,
        root: &std::path::Path,
        project_id: &str,
        head_oid: Option<&str>,
    ) {
        let revision = runtime.state_revision();
        runtime
            .create_pull_request_task_source(
                "pr-source".into(),
                project_id,
                "Team pull requests".into(),
                vec!["main".into()],
                "review",
                5,
                300,
                revision,
                10,
                false,
                false,
            )
            .unwrap();
        refresh_pull_request_seven(runtime, root, head_oid, 1_007, 20);
        let candidate = runtime
            .task_source_candidates("pr-source")
            .unwrap()
            .into_iter()
            .find(|candidate| candidate.candidate.external_id == "7")
            .unwrap();
        let revision = runtime.state_revision();
        runtime
            .import_task_source_candidate(
                "pr-source",
                "7",
                candidate.observed_generation,
                candidate.observation_sequence,
                revision,
                "pr-task".into(),
                30,
            )
            .unwrap();
    }

    #[test]
    fn executor_projection_carries_only_current_answers_and_waiting_step_definitions() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        for task_id in ["task-1", "task-2"] {
            let revision = runtime.state_revision();
            runtime
                .set_task_playbook_position(&project_id, task_id, 1, 1, revision, NOW)
                .unwrap();
        }
        runtime
            .store
            .set_task_status(
                &runtime.write_authority,
                "task-1",
                termloop_domain::TaskStatus::Closed,
                NOW + 1,
            )
            .unwrap();
        let task_ids = |values: &Value| {
            let mut ids = values
                .as_array()
                .unwrap()
                .iter()
                .map(|value| {
                    value
                        .get("taskId")
                        .unwrap_or(value)
                        .as_str()
                        .unwrap()
                        .to_owned()
                })
                .collect::<Vec<_>>();
            ids.sort();
            ids
        };

        let executor = runtime
            .playbook_projection_for_executor(&project_id, &[])
            .unwrap();
        let steps = &executor["runtime"]["steps"];
        // Passed-step evidence and closed Tasks' answers are not carried.
        assert_eq!(steps[0]["progress"], json!([]));
        assert_eq!(steps[0]["passedTaskIds"], json!(["task-2"]));
        assert_eq!(steps[1]["waitingTaskIds"], json!(["task-2"]));
        assert_eq!(steps[1]["passedTaskIds"], json!([]));
        // Only the step an open Task waits at keeps its long definition.
        let milestones = &executor["playbook"]["milestones"];
        assert_eq!(milestones[0]["definitionOmitted"], true);
        assert!(milestones[0].get("completeWhen").is_none());
        assert!(milestones[0]["whileWaiting"].get("instructions").is_none());
        assert!(milestones[0]["whileWaiting"].get("mode").is_some());
        assert!(milestones[1].get("definitionOmitted").is_none());
        assert!(milestones[1]["completeWhen"].is_string());
        assert!(milestones[1]["whileWaiting"]["instructions"].is_string());

        // An earlier stage can be requested explicitly; unknown IDs fail.
        let requested = runtime
            .playbook_projection_for_executor(&project_id, &["pr-open".into()])
            .unwrap();
        assert!(requested["playbook"]["milestones"][0]["completeWhen"].is_string());
        assert!(matches!(
            runtime.playbook_projection_for_executor(&project_id, &["missing".into()]),
            Err(CoreError::InvalidParams(field)) if field == "milestoneIds"
        ));

        // The client-facing runtime read keeps every recorded answer.
        let board = runtime
            .playbook_runtime(json!({"projectId": project_id}))
            .unwrap();
        assert_eq!(
            task_ids(&board["steps"][0]["progress"]),
            vec!["task-1", "task-2"]
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn task_position_set_rebuilds_answers_and_fences_an_older_claim() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        let initial_revision = runtime.state_revision();

        let moved = runtime
            .set_task_playbook_position(&project_id, "task-1", 1, 1, initial_revision, NOW)
            .unwrap();
        assert_eq!(moved["passedMilestoneCount"], 1);
        let runtime_view = runtime
            .playbook_runtime(json!({"projectId": project_id}))
            .unwrap();
        assert_eq!(
            runtime_view["steps"][0]["waitingTaskIds"],
            json!(["task-2"])
        );
        assert_eq!(
            runtime_view["steps"][1]["waitingTaskIds"],
            json!(["task-1"])
        );
        assert_eq!(
            runtime_view["steps"][0]["progress"][0]["evidence"],
            "Position set manually from Task details."
        );

        assert!(matches!(
            runtime.set_task_playbook_position(
                &project_id,
                "task-1",
                0,
                1,
                initial_revision,
                NOW + 1,
            ),
            Err(CoreError::RevisionConflict)
        ));
        assert!(matches!(
            runtime.set_task_playbook_position(
                &project_id,
                "task-1",
                3,
                1,
                runtime.state_revision(),
                NOW + 1,
            ),
            Err(CoreError::InvalidParams(_))
        ));

        let revision = runtime.state_revision();
        runtime
            .set_task_playbook_position(&project_id, "task-1", 0, 1, revision, NOW + 2)
            .unwrap();
        let claim = runtime
            .claim_next_playbook_step_or_idle(&project_id, "position-claim".into(), NOW + 2)
            .unwrap();
        let capability = claim.capability.unwrap();
        assert_eq!(capability.tracker_id, "routine-pr");

        // Setting the same visible level is still an explicit reset: it drops
        // retry evidence and fences the answer already in flight.
        let revision = runtime.state_revision();
        runtime
            .set_task_playbook_position(&project_id, "task-1", 0, 1, revision, NOW + 3)
            .unwrap();
        assert!(matches!(
            runtime.report_steward_step_verdicts(
                &capability,
                vec![StewardStepVerdict {
                    task_id: "task-1".into(),
                    verdict: PlaybookStepVerdict::Passed,
                    evidence: "This answer was claimed before the reset.".into(),
                    due_in_seconds: None,
                    waiting_on: None,
                }],
                "stale-position-report".into(),
                NOW + 4,
            ),
            Err(CoreError::TrackerReportStale)
        ));

        let revision = runtime.state_revision();
        runtime
            .set_task_playbook_position(&project_id, "task-1", 2, 1, revision, NOW + 5)
            .unwrap();
        let runtime_view = runtime
            .playbook_runtime(json!({"projectId": project_id}))
            .unwrap();
        assert_eq!(runtime_view["doneTaskIds"], json!(["task-1"]));
        assert_eq!(
            runtime
                .store
                .playbook_step_progress()
                .iter()
                .filter(|answer| answer.task_id == "task-1")
                .count(),
            2
        );

        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn another_task_taking_focus_never_rejects_the_claimed_tasks_answer() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        let first = runtime
            .claim_next_playbook_step_or_idle(&project_id, "first".into(), NOW)
            .unwrap()
            .capability
            .unwrap();
        runtime
            .report_steward_step_verdicts(
                &first,
                vec![StewardStepVerdict {
                    task_id: "task-1".into(),
                    verdict: PlaybookStepVerdict::Waiting,
                    evidence: "No PR yet.".into(),
                    due_in_seconds: None,
                    waiting_on: None,
                }],
                "first-report".into(),
                NOW + 1,
            )
            .unwrap();
        // Task 1 now waits for its retry, so Task 2 takes the next claim.
        let second = runtime
            .claim_next_playbook_step_or_idle(&project_id, "second".into(), NOW + 2)
            .unwrap()
            .capability
            .unwrap();
        assert_eq!(
            runtime.claimed_step_task_id(&second).as_deref(),
            Some("task-2")
        );
        // Resetting Task 1 makes it due again and the board's focus moves to
        // it while Task 2's check is still running.
        let revision = runtime.state_revision();
        runtime
            .set_task_playbook_position(&project_id, "task-1", 0, 1, revision, NOW + 3)
            .unwrap();
        runtime
            .report_steward_step_verdicts(
                &second,
                vec![StewardStepVerdict {
                    task_id: "task-2".into(),
                    verdict: PlaybookStepVerdict::Passed,
                    evidence: "PR 7 is open.".into(),
                    due_in_seconds: None,
                    waiting_on: None,
                }],
                "second-report".into(),
                NOW + 4,
            )
            .unwrap();
        assert!(runtime.store.playbook_step_progress().iter().any(|answer| {
            answer.task_id == "task-2"
                && answer.milestone_id == "pr-open"
                && answer.verdict == PlaybookStepVerdict::Passed
        }));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn get_next_retires_a_claim_for_a_step_the_playbook_replaced() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        let old_claim = runtime
            .claim_next_playbook_step_or_idle(&project_id, "old-step-check".into(), NOW)
            .unwrap();
        let old_capability = old_claim.capability.unwrap();
        assert_eq!(old_claim.result["step"]["milestoneId"], "pr-open");

        // Simulate a durable Playbook replacement that lands while the Steward
        // is still inspecting the old step. Runtime cleanup is intentionally
        // skipped here: get-next is the recovery boundary for this state.
        let mut playbook = runtime
            .store
            .playbook_for_project(&project_id)
            .unwrap()
            .clone();
        playbook.revision += 1;
        playbook.milestones[0].id = "pr-open-replaced".into();
        playbook.updated_at_epoch_ms = NOW + 1;
        let revision = runtime.store.revision();
        runtime
            .store
            .set_playbook_configuration(&runtime.write_authority, playbook, revision)
            .unwrap();

        let fresh_claim = runtime
            .claim_next_playbook_step_or_idle(&project_id, "fresh-step-check".into(), NOW + 2)
            .unwrap();
        let fresh_capability = fresh_claim.capability.unwrap();
        assert_eq!(fresh_capability.check_id, "fresh-step-check");
        assert_ne!(fresh_capability.check_id, old_capability.check_id);
        assert_eq!(
            fresh_claim.result["step"]["milestoneId"],
            "pr-open-replaced"
        );
        assert!(matches!(
            runtime.report_steward_step_verdicts(
                &old_capability,
                vec![StewardStepVerdict {
                    task_id: "task-1".into(),
                    verdict: PlaybookStepVerdict::Passed,
                    evidence: "This answer belongs to the replaced step.".into(),
                    due_in_seconds: None,
                    waiting_on: None,
                }],
                "stale-old-step-report".into(),
                NOW + 3,
            ),
            Err(CoreError::TrackerReportStale)
        ));

        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn get_next_retires_a_claim_when_focus_changes_at_the_same_step() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        let old_claim = runtime
            .claim_next_playbook_step_or_idle(&project_id, "task-1-check".into(), NOW)
            .unwrap();
        let old_capability = old_claim.capability.unwrap();
        assert_eq!(old_claim.result["step"]["milestoneId"], "pr-open");
        assert_eq!(old_claim.result["step"]["tasks"][0]["taskId"], "task-1");
        assert_eq!(
            old_claim.result["step"]["tasks"][0]["lastEvidenceKind"],
            "previousEvaluation"
        );
        assert_eq!(
            old_claim.result["step"]["tasks"][0]["lastEvidenceIndependentlyVerified"],
            false
        );
        assert_eq!(
            old_claim.result["step"]["tasks"][0]["passedEarlierSteps"],
            json!([])
        );
        assert_eq!(
            old_claim.result["step"]["taskRead"],
            json!({
                "requiredBeforeVerdict": true,
                "tool": "playbook_evaluation_read",
                "arguments": {},
            })
        );
        assert_eq!(
            runtime
                .tracker_check_task_id(&old_capability)
                .unwrap()
                .as_deref(),
            Some("task-1")
        );

        // Closing the focused Task changes the assignment to task-2 without
        // changing the milestone. Simulate the durable mutation without the
        // normal runtime cleanup so get-next proves its own recovery boundary.
        runtime
            .store
            .set_task_status(
                &runtime.write_authority,
                "task-1",
                TaskStatus::Closed,
                NOW + 1,
            )
            .unwrap();

        let fresh_claim = runtime
            .claim_next_playbook_step_or_idle(&project_id, "task-2-check".into(), NOW + 2)
            .unwrap();
        assert_eq!(
            fresh_claim.capability.as_ref().unwrap().check_id,
            "task-2-check"
        );
        assert_eq!(fresh_claim.result["step"]["milestoneId"], "pr-open");
        assert_eq!(fresh_claim.result["step"]["tasks"][0]["taskId"], "task-2");
        assert!(matches!(
            runtime.report_steward_step_verdicts(
                &old_capability,
                vec![StewardStepVerdict {
                    task_id: "task-1".into(),
                    verdict: PlaybookStepVerdict::Passed,
                    evidence: "This answer belongs to the former focused Task.".into(),
                    due_in_seconds: None,
                    waiting_on: None,
                }],
                "stale-task-1-report".into(),
                NOW + 3,
            ),
            Err(CoreError::TrackerReportStale)
        ));

        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_step_claim_leaves_the_waiting_policy_to_the_steward() {
        for mode in [
            RoutineActionHandling::Off,
            RoutineActionHandling::Ask,
            RoutineActionHandling::Auto,
        ] {
            let (mut runtime, root, project_id) = pipeline_runtime();
            let mut routine = runtime
                .store
                .tracker_configurations()
                .iter()
                .find(|routine| routine.id == "routine-pr")
                .unwrap()
                .clone();
            routine.action_handling = mode;
            routine.steward_instructions = if mode == RoutineActionHandling::Off {
                String::new()
            } else {
                "Restore this Task's linked issue through its authorized forward transitions."
                    .into()
            };
            runtime
                .store
                .set_tracker_configuration(
                    &runtime.write_authority,
                    routine,
                    runtime.state_revision(),
                )
                .unwrap();
            let first = runtime
                .claim_next_playbook_step_or_idle(&project_id, "policy-1".into(), NOW)
                .unwrap();
            // The evaluator observes only; the waiting response is the
            // Steward's and never reaches the evaluation assignment.
            assert!(first.result["step"].get("whileWaiting").is_none());
            assert_eq!(first.result["step"]["tasks"][0]["taskId"], "task-1");
            // The other Task at the step gets its own independent claim.
            let second = runtime
                .claim_next_playbook_step_or_idle(&project_id, "policy-2".into(), NOW + 1)
                .unwrap();
            assert_ne!(second.capability, first.capability);
            assert_eq!(second.result["step"]["tasks"][0]["taskId"], "task-2");
            assert!(second.result["step"].get("whileWaiting").is_none());
            drop(runtime);
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn failed_step_cooldown_holds_back_only_its_own_task() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        runtime
            .set_task_playbook_position(&project_id, "task-2", 1, 1, runtime.state_revision(), NOW)
            .unwrap();
        // Each Task at its own step gets an independent claim.
        let mut claims = (0..2)
            .map(|index| {
                runtime
                    .claim_next_playbook_step_or_idle(&project_id, format!("stage-{index}"), NOW)
                    .unwrap()
            })
            .collect::<Vec<_>>();
        claims.sort_by_key(|claim| claim.result["step"]["tasks"][0]["taskId"].to_string());
        assert_eq!(claims[0].result["step"]["tasks"][0]["taskId"], "task-1");
        assert_eq!(claims[0].result["routine"]["id"], "routine-pr");
        assert_eq!(claims[1].result["step"]["tasks"][0]["taskId"], "task-2");
        assert_eq!(claims[1].result["routine"]["id"], "routine-deploy");
        assert_eq!(
            runtime
                .playbook_runtime(json!({"projectId": project_id}))
                .unwrap()["processingTaskIds"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        runtime
            .report_steward_routine_problem(
                claims[0].capability.as_ref().unwrap(),
                "PR provider is unavailable".into(),
                vec![],
                "problem".into(),
                NOW + 1,
            )
            .unwrap();
        // task-1 now waits out its own cooldown; task-2's check is untouched.
        let next = runtime
            .claim_next_playbook_step_or_idle(&project_id, "idle".into(), NOW + 2)
            .unwrap();
        assert_eq!(next.result["status"], "idle");
        assert!(runtime.tracker_check_is_current(claims[1].capability.as_ref().unwrap()));
        drop(runtime);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn blocked_task_yields_to_ready_work_then_waits_without_replaying() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        for (index, (task_id, routine_id, verdict)) in [
            ("task-1", "routine-pr", PlaybookStepVerdict::Blocked),
            ("task-2", "routine-pr", PlaybookStepVerdict::Passed),
            ("task-2", "routine-deploy", PlaybookStepVerdict::Passed),
        ]
        .into_iter()
        .enumerate()
        {
            let now = NOW + index as u64 * 1_000;
            let claim = runtime
                .claim_next_playbook_step_or_idle(&project_id, format!("drain-{index}"), now)
                .unwrap();
            assert_eq!(claim.result["step"]["tasks"][0]["taskId"], task_id);
            assert_eq!(claim.result["routine"]["id"], routine_id);
            runtime
                .report_steward_step_verdicts(
                    &claim.capability.unwrap(),
                    vec![StewardStepVerdict {
                        task_id: task_id.into(),
                        verdict,
                        evidence: format!("Verified outcome for {task_id} at {routine_id}"),
                        due_in_seconds: None,
                        waiting_on: None,
                    }],
                    format!("report-{index}"),
                    now + 1,
                )
                .unwrap();
        }
        let idle = runtime
            .claim_next_playbook_step_or_idle(&project_id, "drain-idle".into(), NOW + 3_000)
            .unwrap();
        assert_eq!(idle.result["status"], "idle");
        assert!(idle.capability.is_none());
        let projection = runtime
            .playbook_runtime(json!({"projectId": project_id}))
            .unwrap();
        assert_eq!(projection["doneTaskIds"], json!(["task-2"]));
        assert_eq!(projection["steps"][0]["waitingTaskIds"], json!(["task-1"]));
        drop(runtime);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn tasks_advance_through_steps_independently() {
        let (mut runtime, root, project_id) = pipeline_runtime();

        // Both Tasks are at the first stage. Each claim carries exactly one
        // Task, the first in board order first.
        let claim = runtime
            .claim_next_playbook_step_or_idle(&project_id, "check-1".into(), NOW)
            .unwrap();
        assert_eq!(claim.result["status"], "assigned");
        assert_eq!(claim.result["routine"]["id"], "routine-pr");
        assert_eq!(claim.result["step"]["milestoneId"], "pr-open");
        assert_eq!(claim.result["step"]["title"], "pr-open completed");
        assert!(claim.result["step"].get("question").is_none());
        assert_eq!(
            claim.result["step"]["finishWith"],
            "playbook_evaluation_complete"
        );
        assert_eq!(
            claim.result["step"]["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .map(|task| task["taskId"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>(),
            vec!["task-1"]
        );
        assert_eq!(
            runtime
                .playbook_runtime(json!({"projectId": project_id}))
                .unwrap()["processingTaskId"],
            "task-1"
        );
        let capability = claim.capability.expect("a step check issues a capability");

        // task-2 does not wait for task-1: it gets its own claim at once.
        let second = runtime
            .claim_next_playbook_step_or_idle(&project_id, "check-2".into(), NOW)
            .unwrap();
        assert_eq!(second.result["routine"]["id"], "routine-pr");
        assert_eq!(second.result["step"]["tasks"][0]["taskId"], "task-2");
        assert_eq!(
            runtime
                .playbook_runtime(json!({"projectId": project_id}))
                .unwrap()["processingTaskIds"],
            json!(["task-1", "task-2"])
        );

        // Passing advances only the Task it answered for.
        let recorded = runtime
            .report_steward_step_verdicts(
                &capability,
                vec![StewardStepVerdict {
                    task_id: "task-1".into(),
                    verdict: PlaybookStepVerdict::Passed,
                    evidence: "PR #12 is open against main.".into(),
                    due_in_seconds: None,
                    waiting_on: None,
                }],
                "report-1".into(),
                NOW + 1_000,
            )
            .unwrap();
        assert_eq!(recorded["passedCount"], 1);
        let runtime_view = runtime
            .playbook_runtime(json!({"projectId": project_id}))
            .unwrap();
        assert_eq!(runtime_view["processingTaskIds"], json!(["task-2"]));
        let steps = runtime_view["steps"].as_array().unwrap();
        assert_eq!(steps[0]["waitingTaskIds"], json!(["task-2"]));
        assert_eq!(steps[1]["waitingTaskIds"], json!(["task-1"]));

        // task-1 moves on to its next question while task-2's check runs.
        let next = runtime
            .claim_next_playbook_step_or_idle(&project_id, "check-3".into(), NOW + 2_000)
            .unwrap();
        assert_eq!(next.result["routine"]["id"], "routine-deploy");
        assert_eq!(next.result["step"]["tasks"][0]["taskId"], "task-1");
        assert!(runtime.tracker_check_is_current(second.capability.as_ref().unwrap()));
        runtime
            .report_steward_step_verdicts(
                second.capability.as_ref().unwrap(),
                vec![StewardStepVerdict {
                    task_id: "task-2".into(),
                    verdict: PlaybookStepVerdict::Passed,
                    evidence: "PR #13 is open against main.".into(),
                    due_in_seconds: None,
                    waiting_on: None,
                }],
                "report-2".into(),
                NOW + 3_000,
            )
            .unwrap();
        assert!(runtime.store.playbook_step_progress().iter().any(|answer| {
            answer.task_id == "task-2" && answer.verdict == PlaybookStepVerdict::Passed
        }));

        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn steps_reach_their_evaluators_without_waking_or_waiting_for_the_steward() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        // The Steward's own next-assignment call never hands it a step.
        let steward_claim = runtime
            .claim_next_steward_routine(&project_id, "steward-session", "steward".into(), NOW)
            .unwrap();
        assert!(steward_claim.capability.is_none());
        // The Steward is in the middle of a long turn.
        runtime.agent_observations.insert(
            "steward-session".into(),
            crate::AgentObservationCapability {
                token: Some("steward-token".into()),
                runtime_epoch: 1,
                last_signal: None,
                defer_generated_input_until_hook_response: false,
                last_notification_type: None,
                pending_wakes: Default::default(),
                subagents: Default::default(),
                observation: Some(termloop_agents::reduce_observation(
                    None,
                    termloop_agents::AgentSignal::PromptSubmitted,
                    termloop_agents::AgentSignalSource::Hook,
                    1,
                    NOW,
                )),
                pending_generated_input: None,
            },
        );
        // A due step never wakes the Steward, and its busy turn never hides
        // the step from the supervisor.
        assert!(runtime.admit_due_steward_wakes(NOW).is_empty());
        assert!(
            runtime
                .next_tracker_schedule_epoch_ms()
                .is_some_and(|due| due <= NOW)
        );
        let claims = runtime.admit_due_playbook_steps(NOW);
        let mut tasks = claims
            .iter()
            .map(|claim| claim.result["step"]["tasks"][0]["taskId"].as_str().unwrap())
            .collect::<Vec<_>>();
        tasks.sort_unstable();
        assert_eq!(tasks, ["task-1", "task-2"]);
        // A Task already being checked is never claimed twice.
        assert!(runtime.admit_due_playbook_steps(NOW + 1).is_empty());

        // A claim whose evaluator could not be routed is handed back with a
        // floor, so it is retried later instead of at once.
        let postponed = claims.last().unwrap().capability.clone().unwrap();
        let postponed_task = runtime.claimed_step_task_id(&postponed).unwrap();
        runtime.postpone_playbook_step(&postponed, NOW + 30_000);
        assert!(runtime.admit_due_playbook_steps(NOW + 2).is_empty());
        let retried = runtime.admit_due_playbook_steps(NOW + 30_000);
        assert_eq!(retried.len(), 1);
        assert_eq!(
            retried[0].result["step"]["tasks"][0]["taskId"],
            postponed_task.as_str()
        );
        let claims = [claims[0].clone(), retried[0].clone()];

        // Retiring the Steward's session for a relaunch keeps every running
        // step check valid.
        let mut steward = runtime.store.steward_configurations()[0].clone();
        steward.executor_session_id = None;
        steward.generation += 1;
        runtime
            .store
            .set_steward_configuration(&runtime.write_authority, steward, runtime.state_revision())
            .unwrap();
        for claim in &claims {
            assert!(runtime.tracker_check_is_current(claim.capability.as_ref().unwrap()));
        }

        // Turning the Steward off pauses the Project's Playbook automation.
        let mut steward = runtime.store.steward_configurations()[0].clone();
        steward.enabled = false;
        runtime
            .store
            .set_steward_configuration(&runtime.write_authority, steward, runtime.state_revision())
            .unwrap();
        for claim in &claims {
            assert!(!runtime.tracker_check_is_current(claim.capability.as_ref().unwrap()));
        }
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_question_nobody_is_waiting_at_is_not_work() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        let revision = runtime.state_revision();
        runtime
            .set_task_playbook_position(&project_id, "task-1", 1, 1, revision, NOW)
            .unwrap();
        let revision = runtime.state_revision();
        runtime
            .set_task_playbook_position(&project_id, "task-2", 1, 1, revision, NOW)
            .unwrap();

        // Nobody is left at the first question, so it has no next moment at
        // all — it is not scheduled, not merely far away.
        assert!(runtime.playbook_step_due_epoch_ms("routine-pr").is_none());

        // Both Tasks moved to the second question, but it still claims them
        // one at a time.
        let next = runtime
            .claim_next_playbook_step_or_idle(&project_id, "check-2".into(), NOW + 2_000)
            .unwrap();
        assert_eq!(next.result["routine"]["id"], "routine-deploy");
        assert_eq!(next.result["step"]["tasks"][0]["taskId"], "task-1");
        runtime
            .report_steward_step_verdicts(
                &next.capability.unwrap(),
                vec![StewardStepVerdict {
                    task_id: "task-1".into(),
                    verdict: PlaybookStepVerdict::Passed,
                    evidence: "Deployed commit matches the branch head.".into(),
                    due_in_seconds: None,
                    waiting_on: None,
                }],
                "report-2".into(),
                NOW + 3_000,
            )
            .unwrap();
        let final_claim = runtime
            .claim_next_playbook_step_or_idle(&project_id, "check-3".into(), NOW + 4_000)
            .unwrap();
        assert_eq!(final_claim.result["step"]["tasks"][0]["taskId"], "task-2");
        runtime
            .report_steward_step_verdicts(
                &final_claim.capability.unwrap(),
                vec![StewardStepVerdict {
                    task_id: "task-2".into(),
                    verdict: PlaybookStepVerdict::Passed,
                    evidence: "Deployed commit matches the branch head.".into(),
                    due_in_seconds: None,
                    waiting_on: None,
                }],
                "report-3".into(),
                NOW + 5_000,
            )
            .unwrap();

        // With every question answered the pipeline has no work left, so the
        // Steward is idle rather than looping on a clock.
        let idle = runtime
            .claim_next_playbook_step_or_idle(&project_id, "check-4".into(), NOW + 6_000)
            .unwrap();
        assert_eq!(idle.result["status"], "idle");
        assert!(idle.capability.is_none());

        let view = runtime
            .playbook_runtime(json!({"projectId": project_id}))
            .unwrap();
        assert_eq!(view["doneTaskIds"], json!(["task-1", "task-2"]));
        assert_eq!(view["steps"][0]["waitingTaskIds"], json!([]));

        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn run_now_overrides_the_step_delay_but_invents_no_work() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        let claim = runtime
            .claim_next_playbook_step_or_idle(&project_id, "check-1".into(), NOW)
            .unwrap();
        let capability = claim.capability.unwrap();
        runtime
            .report_steward_step_verdicts(
                &capability,
                vec![StewardStepVerdict {
                    task_id: "task-1".into(),
                    verdict: PlaybookStepVerdict::Waiting,
                    evidence: "No branch pushed yet.".into(),
                    due_in_seconds: None,
                    waiting_on: None,
                }],
                "report-1".into(),
                NOW + 1_000,
            )
            .unwrap();

        // A waiting focused Task yields immediately to the next ready Task,
        // even though both use the same Routine.
        let switched = runtime
            .claim_next_playbook_step_or_idle(&project_id, "check-2".into(), NOW + 2_000)
            .unwrap();
        assert_eq!(switched.result["step"]["tasks"][0]["taskId"], "task-2");
        runtime
            .report_steward_step_verdicts(
                &switched.capability.unwrap(),
                vec![StewardStepVerdict {
                    task_id: "task-2".into(),
                    verdict: PlaybookStepVerdict::Waiting,
                    evidence: "No branch pushed yet.".into(),
                    due_in_seconds: None,
                    waiting_on: None,
                }],
                "report-2".into(),
                NOW + 3_000,
            )
            .unwrap();

        // Both Tasks now wait out their own 10-minute delay.
        let idle = runtime
            .claim_next_playbook_step_or_idle(&project_id, "idle".into(), NOW + 4_000)
            .unwrap();
        assert_eq!(idle.result["status"], "idle");

        // "Run now" is the user overriding exactly that delay.
        assert!(runtime.run_routine_now("routine-pr", NOW + 5_000).unwrap());
        let forced = runtime
            .claim_next_playbook_step_or_idle(&project_id, "check-3".into(), NOW + 5_000)
            .unwrap();
        assert_eq!(forced.result["routine"]["id"], "routine-pr");
        assert_eq!(forced.result["step"]["tasks"][0]["taskId"], "task-1");

        // The override lasts one run: finishing puts the step back on its own
        // delay rather than leaving it permanently hot.
        let capability = forced.capability.unwrap();
        runtime
            .report_steward_step_verdicts(
                &capability,
                vec![StewardStepVerdict {
                    task_id: "task-1".into(),
                    verdict: PlaybookStepVerdict::Waiting,
                    evidence: "Still nothing pushed.".into(),
                    due_in_seconds: None,
                    waiting_on: None,
                }],
                "report-3".into(),
                NOW + 6_000,
            )
            .unwrap();
        assert_eq!(
            runtime
                .claim_next_playbook_step_or_idle(&project_id, "check-4".into(), NOW + 7_000,)
                .unwrap()
                .result["status"],
            "idle"
        );

        // A claim handed back unused spends nothing: the run never happened, so
        // the user's "Run now" is still waiting to.
        assert!(runtime.run_routine_now("routine-pr", NOW + 8_000).unwrap());
        let handed_back = runtime
            .claim_next_playbook_step_or_idle(&project_id, "check-5".into(), NOW + 8_000)
            .unwrap();
        assert!(runtime.release_steward_routine_claim(&handed_back.capability.unwrap()));
        assert_eq!(
            runtime
                .claim_next_playbook_step_or_idle(&project_id, "check-6".into(), NOW + 9_000,)
                .unwrap()
                .result["routine"]["id"],
            "routine-pr"
        );

        // And a question nobody stands at cannot be run at all — the button
        // says so instead of reporting a run the schedule would drop.
        assert!(matches!(
            runtime.run_routine_now("routine-deploy", NOW + 10_000),
            Err(CoreError::PlaybookStepIdle)
        ));

        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_repeated_unchanged_answer_backs_off_until_the_answer_changes() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        // task-2 is done, so every claim is task-1's own.
        let revision = runtime.state_revision();
        runtime
            .set_task_playbook_position(&project_id, "task-2", 2, 1, revision, NOW)
            .unwrap();
        let answer = |runtime: &mut CoreRuntime, check: &str, verdict, at: u64| {
            let claim = runtime
                .claim_next_playbook_step_or_idle(&project_id, check.into(), at)
                .unwrap();
            assert_eq!(claim.result["step"]["tasks"][0]["taskId"], "task-1");
            runtime
                .report_steward_step_verdicts(
                    &claim.capability.unwrap(),
                    vec![StewardStepVerdict {
                        task_id: "task-1".into(),
                        verdict,
                        evidence: format!("{check}: no pull request yet"),
                        due_in_seconds: None,
                        waiting_on: None,
                    }],
                    format!("report-{check}"),
                    at,
                )
                .unwrap();
            let (_, due) = runtime.playbook_automatic_step_for_task("task-1").unwrap();
            due - at
        };
        // The step's own 10-minute delay doubles per unchanged answer, then
        // holds at 30 minutes.
        let mut at = NOW;
        let mut delays = Vec::new();
        for check in ["c1", "c2", "c3", "c4"] {
            let delay = answer(&mut runtime, check, PlaybookStepVerdict::Waiting, at);
            delays.push(delay);
            at += delay;
        }
        assert_eq!(delays, [600_000, 1_200_000, 1_800_000, 1_800_000]);
        // A different verdict is a new situation and starts from the step's
        // own delay again.
        assert_eq!(
            answer(&mut runtime, "c5", PlaybookStepVerdict::Blocked, at),
            600_000
        );
        // A nudge still asks early despite the back-off.
        at += 1;
        assert!(runtime.nudge_playbook_steps(&["task-1".into()], at));
        let nudged = runtime
            .claim_next_playbook_step_or_idle(&project_id, "nudged".into(), at + 15_000)
            .unwrap();
        assert_eq!(nudged.result["step"]["tasks"][0]["taskId"], "task-1");
        drop(runtime);
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_pull_request_change_asks_only_that_tasks_waiting_step_early() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        let claim = runtime
            .claim_next_playbook_step_or_idle(&project_id, "first".into(), NOW)
            .unwrap();
        assert_eq!(claim.result["step"]["tasks"][0]["taskId"], "task-1");
        runtime
            .report_steward_step_verdicts(
                &claim.capability.unwrap(),
                vec![StewardStepVerdict {
                    task_id: "task-1".into(),
                    verdict: PlaybookStepVerdict::Waiting,
                    evidence: "No pull request yet".into(),
                    due_in_seconds: None,
                    waiting_on: None,
                }],
                "report-first".into(),
                NOW + 1,
            )
            .unwrap();
        let (routine_id, waiting_until) =
            runtime.playbook_automatic_step_for_task("task-1").unwrap();
        assert_eq!(routine_id, "routine-pr");
        assert!(waiting_until > NOW + 60_000);
        // The nudge waits out the debounce, then outranks the step delay for
        // task-1 alone.
        assert!(runtime.nudge_playbook_steps(&["task-1".into()], NOW + 2));
        assert!(!runtime.nudge_playbook_steps(&["task-unknown".into()], NOW + 3));
        let early = NOW + 2 + 15_000;
        assert_eq!(
            runtime
                .claim_next_playbook_step_or_idle(&project_id, "debounced".into(), early - 1)
                .unwrap()
                .result["step"]["tasks"][0]["taskId"],
            "task-2"
        );
        let nudged = runtime
            .claim_next_playbook_step_or_idle(&project_id, "nudged".into(), early)
            .unwrap();
        assert_eq!(nudged.result["step"]["tasks"][0]["taskId"], "task-1");
        // A claim consumes the nudge; a Task already being checked takes none.
        assert_eq!(
            runtime.step_nudge_epoch_ms("routine-pr", "task-1"),
            u64::MAX
        );
        assert!(!runtime.nudge_playbook_steps(&["task-1".into()], early + 1));
        drop(runtime);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn task_detail_run_now_targets_that_exact_task() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        let revision = runtime.state_revision();
        runtime
            .set_task_playbook_position(&project_id, "task-1", 1, 1, revision, NOW)
            .unwrap();

        // task-1 stands at the second question, so the first question cannot
        // be run for it.
        assert!(matches!(
            runtime.run_task_routine_now("routine-pr", "task-1", NOW + 1_000),
            Err(CoreError::PlaybookStepIdle)
        ));

        // Task details names task-2 explicitly. That one-shot request outranks
        // the normal focused question and claims exactly the selected Task.
        assert!(
            runtime
                .run_task_routine_now("routine-pr", "task-2", NOW + 2_000)
                .unwrap()
        );
        let claim = runtime
            .claim_next_playbook_step_or_idle(&project_id, "task-detail-check".into(), NOW + 2_000)
            .unwrap();
        assert_eq!(claim.result["routine"]["id"], "routine-pr");
        assert_eq!(claim.result["step"]["tasks"][0]["taskId"], "task-2");
        assert_eq!(
            runtime
                .playbook_runtime(json!({"projectId": project_id}))
                .unwrap()["processingTaskId"],
            "task-2"
        );

        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn run_now_skips_only_its_own_tasks_wait() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        // Both Tasks at the first step answer waiting and sit out their delay.
        for (index, task_id) in ["task-1", "task-2"].into_iter().enumerate() {
            let claim = runtime
                .claim_next_playbook_step_or_idle(&project_id, format!("check-{index}"), NOW)
                .unwrap();
            assert_eq!(claim.result["step"]["tasks"][0]["taskId"], task_id);
            runtime
                .report_steward_step_verdicts(
                    claim.capability.as_ref().unwrap(),
                    vec![StewardStepVerdict {
                        task_id: task_id.into(),
                        verdict: PlaybookStepVerdict::Waiting,
                        evidence: "No branch pushed yet.".into(),
                        due_in_seconds: None,
                        waiting_on: None,
                    }],
                    format!("report-{index}"),
                    NOW + 1_000,
                )
                .unwrap();
        }
        let waiting_until = runtime.next_tracker_schedule_epoch_ms().unwrap();
        assert!(waiting_until > NOW + 2_000);

        // Task details checks task-2 now. task-1 keeps waiting even though the
        // same step was made due, and the schedule returns to task-1's own time
        // instead of staying hot while task-2 is checked.
        assert!(
            runtime
                .run_task_routine_now("routine-pr", "task-2", NOW + 2_000)
                .unwrap()
        );
        let mut claims = Vec::new();
        while let Some(claim) = runtime
            .claim_next_playbook_step(&project_id, format!("run-{}", claims.len()), NOW + 2_000)
            .unwrap()
        {
            claims.push(claim);
        }
        assert_eq!(claims.len(), 1);
        assert_eq!(claims[0].result["step"]["tasks"][0]["taskId"], "task-2");
        assert_eq!(
            runtime.next_tracker_schedule_epoch_ms(),
            Some(waiting_until)
        );

        // An unnamed "Run now" from the step likewise starts a single check.
        runtime
            .report_steward_step_verdicts(
                claims[0].capability.as_ref().unwrap(),
                vec![StewardStepVerdict {
                    task_id: "task-2".into(),
                    verdict: PlaybookStepVerdict::Waiting,
                    evidence: "Still nothing pushed.".into(),
                    due_in_seconds: None,
                    waiting_on: None,
                }],
                "report-run".into(),
                NOW + 3_000,
            )
            .unwrap();
        assert!(runtime.run_routine_now("routine-pr", NOW + 4_000).unwrap());
        let mut unnamed = Vec::new();
        while let Some(claim) = runtime
            .claim_next_playbook_step(&project_id, format!("step-{}", unnamed.len()), NOW + 4_000)
            .unwrap()
        {
            unnamed.push(claim);
        }
        assert_eq!(unnamed.len(), 1);
        assert!(runtime.next_tracker_schedule_epoch_ms().unwrap() > NOW + 4_000);

        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_verdict_answers_only_the_claimed_question_for_the_focused_task() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        let claim = runtime
            .claim_next_playbook_step_or_idle(&project_id, "check-1".into(), NOW)
            .unwrap();
        let capability = claim.capability.unwrap();

        // A Task that is not standing at this question cannot be answered for.
        assert!(matches!(
            runtime.report_steward_step_verdicts(
                &capability,
                vec![StewardStepVerdict {
                    task_id: "task-missing".into(),
                    verdict: PlaybookStepVerdict::Passed,
                    evidence: "Invented.".into(),
                    due_in_seconds: None,
                    waiting_on: None,
                }],
                "report-1".into(),
                NOW + 1_000,
            ),
            Err(CoreError::TrackerReportInvalid)
        ));

        // `passed` always carries the evidence it rests on.
        assert!(matches!(
            runtime.report_steward_step_verdicts(
                &capability,
                vec![StewardStepVerdict {
                    task_id: "task-1".into(),
                    verdict: PlaybookStepVerdict::Passed,
                    evidence: "   ".into(),
                    due_in_seconds: None,
                    waiting_on: None,
                }],
                "report-1".into(),
                NOW + 1_000,
            ),
            Err(CoreError::TrackerReportInvalid)
        ));

        // A claim that never answered still backs off, so a Steward that
        // finishes without verdicts cannot spin on the same question.
        let configuration = runtime
            .store
            .tracker_configurations()
            .iter()
            .find(|routine| routine.id == "routine-pr")
            .cloned()
            .unwrap();
        runtime.finish_steward_routine_check(&capability, None, NOW + 1_000, &configuration);
        let next = runtime
            .claim_next_playbook_step_or_idle(&project_id, "check-2".into(), NOW + 2_000)
            .unwrap();
        // Only task-1 backs off. task-2 at the same question is independent.
        assert_eq!(next.result["routine"]["id"], "routine-pr");
        assert_eq!(next.result["step"]["tasks"][0]["taskId"], "task-2");

        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_check_and_its_waiting_finding_carry_the_tasks_passed_earlier_steps() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        for task_id in ["task-1", "task-2"] {
            let revision = runtime.state_revision();
            runtime
                .set_task_playbook_position(&project_id, task_id, 1, 1, revision, NOW - 1)
                .unwrap();
        }
        let mut routine = runtime
            .store
            .tracker_configurations()
            .iter()
            .find(|routine| routine.id == "routine-deploy")
            .cloned()
            .unwrap();
        routine.action_handling = termloop_domain::RoutineActionHandling::Ask;
        routine.steward_instructions = "Ask the Task Agent to deploy.".into();
        let revision = runtime.state_revision();
        runtime
            .store
            .set_tracker_configuration(&runtime.write_authority, routine, revision)
            .unwrap();

        // A step set manually from Task details is passed like a checked one,
        // and the check is told so instead of re-deriving it.
        let manual_step = json!([{
            "milestoneId": "pr-open",
            "title": "pr-open completed",
            "verdict": "passed",
            "evidence": "Position set manually from Task details.",
            "decidedAtEpochMs": NOW - 1,
        }]);
        let claim = runtime
            .claim_next_playbook_step_or_idle(&project_id, "check-1".into(), NOW)
            .unwrap();
        assert_eq!(claim.result["step"]["milestoneId"], "deployed");
        assert_eq!(claim.result["step"]["tasks"][0]["taskId"], "task-1");
        assert_eq!(
            claim.result["step"]["tasks"][0]["passedEarlierSteps"],
            manual_step
        );

        runtime
            .report_steward_step_verdicts(
                &claim.capability.unwrap(),
                vec![StewardStepVerdict {
                    task_id: "task-1".into(),
                    verdict: PlaybookStepVerdict::Blocked,
                    evidence: "No deployment after the merge.".into(),
                    due_in_seconds: None,
                    waiting_on: None,
                }],
                "report-1".into(),
                NOW + 1_000,
            )
            .unwrap();
        let findings = runtime.read_routine_findings(&project_id).unwrap();
        assert_eq!(findings["routines"][0]["routineId"], "routine-deploy");
        assert_eq!(
            findings["routines"][0]["findings"][0]["relatedTaskIds"],
            json!(["task-1"])
        );
        assert_eq!(
            findings["routines"][0]["findings"][0]["passedEarlierSteps"],
            manual_step
        );

        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_changed_wait_refreshes_the_pending_steward_decision_but_reworded_evidence_does_not() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        let revision = runtime.state_revision();
        runtime
            .set_task_playbook_position(&project_id, "task-2", 2, 1, revision, NOW - 1)
            .unwrap();
        let mut routine = runtime
            .store
            .tracker_configurations()
            .iter()
            .find(|routine| routine.id == "routine-pr")
            .cloned()
            .unwrap();
        routine.action_handling = termloop_domain::RoutineActionHandling::Ask;
        routine.steward_instructions =
            "If review is still missing, consider asking the configured reviewer.".into();
        let revision = runtime.state_revision();
        runtime
            .store
            .set_tracker_configuration(&runtime.write_authority, routine, revision)
            .unwrap();

        let claim = runtime
            .claim_next_playbook_step_or_idle(&project_id, "check-1".into(), NOW)
            .unwrap();
        assert!(claim.result["routine"].get("actionHandling").is_none());
        assert!(claim.result["routine"].get("stewardInstructions").is_none());
        let first = runtime
            .report_steward_step_verdicts(
                &claim.capability.unwrap(),
                vec![StewardStepVerdict {
                    task_id: "task-1".into(),
                    verdict: PlaybookStepVerdict::Waiting,
                    evidence: "No matching pull-request approval is visible.".into(),
                    due_in_seconds: None,
                    waiting_on: Some(pull_request_wait("12")),
                }],
                "report-1".into(),
                NOW + 1_000,
            )
            .unwrap();
        assert_eq!(first["newPendingFindingCount"], 1);
        assert_eq!(first["stewardReviewRequired"], true);
        let findings = runtime.read_routine_findings(&project_id).unwrap();
        assert_eq!(findings["routines"][0]["routineId"], "routine-pr");
        assert_eq!(findings["routines"][0]["whileWaiting"]["mode"], "ask");
        assert_eq!(
            findings["routines"][0]["whileWaiting"]["instructions"],
            "If review is still missing, consider asking the configured reviewer."
        );
        let first_finding_id = findings["routines"][0]["findings"][0]["id"]
            .as_str()
            .unwrap()
            .to_owned();

        assert!(runtime.run_routine_now("routine-pr", NOW + 2_000).unwrap());
        let changed_claim = runtime
            .claim_next_playbook_step_or_idle(&project_id, "check-2".into(), NOW + 2_000)
            .unwrap();
        let changed = runtime
            .report_steward_step_verdicts(
                &changed_claim.capability.unwrap(),
                vec![StewardStepVerdict {
                    task_id: "task-1".into(),
                    verdict: PlaybookStepVerdict::Waiting,
                    evidence: "The PR exists, but its required reviewer has not approved it."
                        .into(),
                    due_in_seconds: None,
                    waiting_on: Some(pull_request_wait("12")),
                }],
                "report-2".into(),
                NOW + 3_000,
            )
            .unwrap();
        // Reworded evidence for the same wait is the same finding: it is
        // refreshed in place and wakes nobody.
        assert_eq!(changed["newPendingFindingCount"], 0);
        assert_eq!(changed["stewardReviewRequired"], false);
        assert_eq!(changed["stewardWakes"][0]["reason"], "unchanged");
        let findings = runtime.read_routine_findings(&project_id).unwrap();
        assert_eq!(
            findings["routines"][0]["findings"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            findings["routines"][0]["findings"][0]["id"],
            first_finding_id
        );
        assert_eq!(
            findings["routines"][0]["findings"][0]["evidence"],
            "The PR exists, but its required reviewer has not approved it."
        );

        assert!(runtime.run_routine_now("routine-pr", NOW + 4_000).unwrap());
        let duplicate_claim = runtime
            .claim_next_playbook_step_or_idle(&project_id, "check-3".into(), NOW + 4_000)
            .unwrap();
        let duplicate = runtime
            .report_steward_step_verdicts(
                &duplicate_claim.capability.unwrap(),
                vec![StewardStepVerdict {
                    task_id: "task-1".into(),
                    verdict: PlaybookStepVerdict::Waiting,
                    evidence: "The PR exists, but its required reviewer has not approved it."
                        .into(),
                    due_in_seconds: None,
                    waiting_on: Some(pull_request_wait("13")),
                }],
                "report-3".into(),
                NOW + 5_000,
            )
            .unwrap();
        // Waiting for something else refreshes the same decision and wakes
        // the Steward once.
        assert_eq!(duplicate["newPendingFindingCount"], 0);
        assert_eq!(duplicate["stewardReviewRequired"], true);
        assert_eq!(duplicate["stewardWakes"][0]["reason"], "waitingOnChanged");
        assert_eq!(
            runtime.read_routine_findings(&project_id).unwrap()["routines"][0]["findings"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        runtime
            .append_companion_message(
                &project_id,
                "steward",
                "proposal",
                super::super::transcript::CompanionMessageRefsInput {
                    routine_finding_id: Some(first_finding_id.clone()),
                    ..Default::default()
                },
                "I can request the missing review.".into(),
                NOW + 5_500,
            )
            .unwrap();
        assert!(runtime.run_routine_now("routine-pr", NOW + 6_000).unwrap());
        let proposed_claim = runtime
            .claim_next_playbook_step_or_idle(&project_id, "check-4".into(), NOW + 6_000)
            .unwrap();
        let proposed = runtime
            .report_steward_step_verdicts(
                &proposed_claim.capability.unwrap(),
                vec![StewardStepVerdict {
                    task_id: "task-1".into(),
                    verdict: PlaybookStepVerdict::Waiting,
                    evidence: "The PR exists, but its required reviewer has not approved it."
                        .into(),
                    due_in_seconds: None,
                    waiting_on: Some(pull_request_wait("13")),
                }],
                "report-4".into(),
                NOW + 7_000,
            )
            .unwrap();
        assert_eq!(proposed["stewardReviewRequired"], false);

        assert!(runtime.run_routine_now("routine-pr", NOW + 8_000).unwrap());
        let passed_claim = runtime
            .claim_next_playbook_step_or_idle(&project_id, "check-5".into(), NOW + 8_000)
            .unwrap();
        let passed = runtime
            .report_steward_step_verdicts(
                &passed_claim.capability.unwrap(),
                vec![StewardStepVerdict {
                    task_id: "task-1".into(),
                    verdict: PlaybookStepVerdict::Passed,
                    evidence: "The required approval is now visible.".into(),
                    due_in_seconds: None,
                    waiting_on: None,
                }],
                "report-5".into(),
                NOW + 9_000,
            )
            .unwrap();
        assert_eq!(passed["passedCount"], 1);
        assert_eq!(passed["newPendingFindingCount"], 0);
        assert_eq!(
            runtime.read_routine_findings(&project_id).unwrap()["routines"],
            json!([])
        );

        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn blocked_step_outcome_stays_current_for_steward_follow_up() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        let mut routine = runtime
            .store
            .tracker_configurations()
            .iter()
            .find(|routine| routine.id == "routine-pr")
            .cloned()
            .unwrap();
        routine.action_handling = termloop_domain::RoutineActionHandling::Ask;
        routine.steward_instructions = "Offer to restore the missing provider access.".into();
        let revision = runtime.state_revision();
        runtime
            .store
            .set_tracker_configuration(&runtime.write_authority, routine, revision)
            .unwrap();

        let claim = runtime
            .claim_next_playbook_step_or_idle(&project_id, "blocked-1".into(), NOW)
            .unwrap();
        let completed = runtime
            .report_steward_step_verdicts(
                &claim.capability.unwrap(),
                vec![StewardStepVerdict {
                    task_id: "task-1".into(),
                    verdict: PlaybookStepVerdict::Blocked,
                    evidence: "The required provider connector is unavailable.".into(),
                    due_in_seconds: None,
                    waiting_on: None,
                }],
                "blocked-report".into(),
                NOW + 1_000,
            )
            .unwrap();

        assert_eq!(completed["passedCount"], 0);
        assert_eq!(completed["blockedCount"], 1);
        assert_eq!(completed["stewardReviewRequired"], true);
        let findings = runtime.read_routine_findings(&project_id).unwrap();
        assert_eq!(findings["routines"][0]["whileWaiting"]["mode"], "ask");
        assert_eq!(
            findings["routines"][0]["findings"][0]["evidence"],
            "The required provider connector is unavailable."
        );

        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn step_problem_is_task_related_deduplicated_and_recoverable_by_the_steward() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        let mut routine = runtime
            .store
            .tracker_configurations()
            .iter()
            .find(|routine| routine.id == "routine-pr")
            .cloned()
            .unwrap();
        routine.action_handling = termloop_domain::RoutineActionHandling::Auto;
        routine.steward_instructions = "Restore the missing evidence path.".into();
        let revision = runtime.state_revision();
        runtime
            .store
            .set_tracker_configuration(&runtime.write_authority, routine, revision)
            .unwrap();

        let claim = runtime
            .claim_next_playbook_step_or_idle(&project_id, "problem-1".into(), NOW)
            .unwrap()
            .capability
            .unwrap();
        let first = runtime
            .report_steward_routine_problem(
                &claim,
                "The exact Task provider projection is unavailable.".into(),
                vec!["provider://pull-request".into()],
                "problem-report-1".into(),
                NOW + 1_000,
            )
            .unwrap();
        assert_eq!(first["relatedTaskIds"], json!(["task-1"]));
        assert_eq!(first["reportCreated"], true);
        assert_eq!(first["newPendingFindingCount"], 1);
        assert_eq!(first["stewardReviewRequired"], true);
        let findings = runtime.read_routine_findings(&project_id).unwrap();
        assert_eq!(
            findings["routines"][0]["findings"][0]["relatedTaskIds"],
            json!(["task-1"])
        );

        assert!(runtime.run_routine_now("routine-pr", NOW + 2_000).unwrap());
        let duplicate_claim = runtime
            .claim_next_playbook_step_or_idle(&project_id, "problem-2".into(), NOW + 2_000)
            .unwrap()
            .capability
            .unwrap();
        let duplicate = runtime
            .report_steward_routine_problem(
                &duplicate_claim,
                "The exact Task provider projection is unavailable.".into(),
                vec!["provider://pull-request".into()],
                "problem-report-2".into(),
                NOW + 3_000,
            )
            .unwrap();
        assert_eq!(duplicate["reportCreated"], false);
        assert_eq!(duplicate["newPendingFindingCount"], 0);
        assert_eq!(duplicate["stewardReviewRequired"], true);
        assert_eq!(
            runtime
                .list_tracker_runtime(json!({"projectId":project_id}))
                .unwrap()["reports"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_waiting_finding_cannot_be_resolved_after_the_task_moves() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        let mut routine = runtime
            .store
            .tracker_configurations()
            .iter()
            .find(|routine| routine.id == "routine-pr")
            .cloned()
            .unwrap();
        routine.action_handling = termloop_domain::RoutineActionHandling::Auto;
        routine.steward_instructions = "Notify the configured reviewer.".into();
        let revision = runtime.state_revision();
        runtime
            .store
            .set_tracker_configuration(&runtime.write_authority, routine, revision)
            .unwrap();
        let claim = runtime
            .claim_next_playbook_step_or_idle(&project_id, "check-1".into(), NOW)
            .unwrap();
        runtime
            .report_steward_step_verdicts(
                &claim.capability.unwrap(),
                vec![StewardStepVerdict {
                    task_id: "task-1".into(),
                    verdict: PlaybookStepVerdict::Waiting,
                    evidence: "Approval is absent.".into(),
                    due_in_seconds: None,
                    waiting_on: Some(pull_request_wait("12")),
                }],
                "report-1".into(),
                NOW + 1_000,
            )
            .unwrap();
        let finding_id =
            runtime.read_routine_findings(&project_id).unwrap()["routines"][0]["findings"][0]["id"]
                .as_str()
                .unwrap()
                .to_owned();

        let revision = runtime.state_revision();
        runtime
            .set_task_playbook_position(&project_id, "task-1", 1, 1, revision, NOW + 2_000)
            .unwrap();
        assert_eq!(
            runtime.read_routine_findings(&project_id).unwrap()["routines"],
            json!([])
        );
        assert!(
            runtime
                .store
                .tracker_configurations()
                .iter()
                .find(|routine| routine.id == "routine-pr")
                .unwrap()
                .pending_routine_findings
                .is_empty()
        );
        assert!(matches!(
            runtime.resolve_routine_finding(&project_id, &finding_id, "completed", NOW + 3_000,),
            Err(CoreError::NotFound)
        ));

        std::fs::remove_dir_all(root).ok();
    }

    fn pull_request_wait(number: &str) -> termloop_domain::PlaybookWaitingOn {
        termloop_domain::PlaybookWaitingOn {
            kind: termloop_domain::PlaybookWaitingOnKind::PullRequest,
            reference: Some(number.into()),
            watch_id: None,
        }
    }

    /// Reports `evidence` as task-1's blocked answer at the PR step under an
    /// automatic Routine and returns that finding's ID. Each check waits on
    /// its own pull request, so every call is a state the Steward has not seen.
    fn waiting_finding(
        runtime: &mut CoreRuntime,
        project_id: &str,
        check_id: &str,
        evidence: &str,
        at: u64,
    ) -> String {
        let claim = runtime
            .claim_next_playbook_step_or_idle(project_id, check_id.into(), at)
            .unwrap();
        runtime
            .report_steward_step_verdicts(
                &claim.capability.unwrap(),
                vec![StewardStepVerdict {
                    task_id: "task-1".into(),
                    verdict: PlaybookStepVerdict::Blocked,
                    evidence: evidence.into(),
                    due_in_seconds: None,
                    waiting_on: Some(pull_request_wait(check_id)),
                }],
                format!("report-{check_id}"),
                at + 1_000,
            )
            .unwrap();
        runtime.read_routine_findings(project_id).unwrap()["routines"][0]["findings"][0]["id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn auto_handled_pipeline() -> (CoreRuntime, std::path::PathBuf, String) {
        let (mut runtime, root, project_id) = pipeline_runtime();
        let mut routine = runtime
            .store
            .tracker_configurations()
            .iter()
            .find(|routine| routine.id == "routine-pr")
            .cloned()
            .unwrap();
        routine.action_handling = termloop_domain::RoutineActionHandling::Auto;
        routine.steward_instructions = "Move the Jira ticket to In Progress.".into();
        let revision = runtime.state_revision();
        runtime
            .store
            .set_tracker_configuration(&runtime.write_authority, routine, revision)
            .unwrap();
        // task-2 is done, so every claim is task-1's own.
        let revision = runtime.state_revision();
        runtime
            .set_task_playbook_position(&project_id, "task-2", 2, 1, revision, NOW)
            .unwrap();
        (runtime, root, project_id)
    }

    fn steward_message(
        runtime: &mut CoreRuntime,
        project_id: &str,
        kind: &str,
        finding_id: &str,
        at: u64,
    ) -> Value {
        runtime
            .append_steward_suggestion(
                "steward-session",
                project_id,
                kind,
                crate::companion_integrations::transcript::CompanionMessageRefsInput {
                    task_id: None,
                    session_id: None,
                    routine_finding_id: Some(finding_id.into()),
                    routine_finding_ids: vec![],
                },
                "The Jira ticket is now In Progress.".into(),
                at,
            )
            .unwrap()
    }

    #[test]
    fn a_steward_update_disposing_a_waiting_finding_rechecks_its_step_once() {
        let (mut runtime, root, project_id) = auto_handled_pipeline();
        let finding_id = waiting_finding(&mut runtime, &project_id, "check-1", "Open.", NOW);

        let update = steward_message(
            &mut runtime,
            &project_id,
            "update",
            &finding_id,
            NOW + 2_000,
        );
        assert_eq!(update["stepCheckRequested"], true);
        // A single finished Steward action needs no debounce window.
        let nudged_at = NOW + 2_000 + 3_000;
        assert_eq!(
            runtime.step_nudge_epoch_ms("routine-pr", "task-1"),
            nudged_at
        );

        // The re-check still waits; a second disposal at the same step keeps
        // the step's own delay so dismissal cannot loop the evaluator.
        let finding_id = waiting_finding(
            &mut runtime,
            &project_id,
            "check-2",
            "Still open.",
            nudged_at,
        );
        let update = steward_message(
            &mut runtime,
            &project_id,
            "update",
            &finding_id,
            nudged_at + 2_000,
        );
        assert_eq!(update["stepCheckRequested"], false);
        assert_eq!(
            runtime.step_nudge_epoch_ms("routine-pr", "task-1"),
            u64::MAX
        );

        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_completed_resolution_rechecks_its_step_but_a_dismissal_does_not() {
        let (mut runtime, root, project_id) = auto_handled_pipeline();
        let finding_id = waiting_finding(&mut runtime, &project_id, "check-1", "Open.", NOW);
        let dismissed = runtime
            .resolve_routine_finding(&project_id, &finding_id, "dismissed", NOW + 2_000)
            .unwrap();
        assert_eq!(dismissed["stepCheckRequested"], false);
        // The resolution names its Task so the Steward's receipt lands on it.
        assert_eq!(dismissed["taskId"], "task-1");
        assert!(
            dismissed["summary"]
                .as_str()
                .is_some_and(|text| !text.is_empty())
        );
        assert_eq!(
            runtime.step_nudge_epoch_ms("routine-pr", "task-1"),
            u64::MAX
        );

        let (mut runtime, root_completed, project_id) = auto_handled_pipeline();
        let finding_id = waiting_finding(&mut runtime, &project_id, "check-1", "Open.", NOW);
        let completed = runtime
            .resolve_routine_finding(&project_id, &finding_id, "completed", NOW + 2_000)
            .unwrap();
        assert_eq!(completed["stepCheckRequested"], true);
        assert!(runtime.step_nudge_epoch_ms("routine-pr", "task-1") < u64::MAX);

        std::fs::remove_dir_all(root).ok();
        std::fs::remove_dir_all(root_completed).ok();
    }

    #[test]
    fn an_attention_disposal_keeps_the_steps_own_delay() {
        let (mut runtime, root, project_id) = auto_handled_pipeline();
        let finding_id = waiting_finding(&mut runtime, &project_id, "check-1", "Open.", NOW);
        let attention = steward_message(
            &mut runtime,
            &project_id,
            "attention",
            &finding_id,
            NOW + 2_000,
        );
        assert_eq!(attention["stepCheckRequested"], false);
        assert_eq!(
            runtime.step_nudge_epoch_ms("routine-pr", "task-1"),
            u64::MAX
        );

        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_dismissed_waiting_finding_returns_when_the_evidence_changes() {
        const DAY: u64 = 24 * 60 * 60 * 1_000;
        let (mut runtime, root, project_id) = auto_handled_pipeline();
        let finding_id = waiting_finding(&mut runtime, &project_id, "check-1", "Open.", NOW);
        runtime
            .resolve_routine_finding(&project_id, &finding_id, "dismissed", NOW + 2_000)
            .unwrap();

        // A step's evidence may carry what the Steward must do next, so a
        // dismissal covers only the evidence it was made against.
        let claim = runtime
            .claim_next_playbook_step_or_idle(&project_id, "check-2".into(), NOW + DAY)
            .unwrap();
        runtime
            .report_steward_step_verdicts(
                &claim.capability.expect("the waiting Task is due again"),
                vec![StewardStepVerdict {
                    task_id: "task-1".into(),
                    verdict: PlaybookStepVerdict::Waiting,
                    evidence: "INVESTIGATION REQUEST DUE: deploy finished an hour ago.".into(),
                    due_in_seconds: None,
                    waiting_on: None,
                }],
                "report-check-2".into(),
                NOW + DAY + 1_000,
            )
            .unwrap();
        let findings = runtime.read_routine_findings(&project_id).unwrap();
        let findings = findings["routines"][0]["findings"].as_array().unwrap();
        assert_eq!(findings.len(), 1);
        assert_ne!(findings[0]["id"], finding_id.as_str());

        std::fs::remove_dir_all(root).ok();
    }

    fn report_waiting(
        runtime: &mut CoreRuntime,
        project_id: &str,
        check_id: &str,
        evidence: &str,
        due_in_seconds: Option<u64>,
        at: u64,
    ) -> Value {
        report_wait_on(
            runtime,
            project_id,
            check_id,
            evidence,
            due_in_seconds,
            None,
            at,
        )
    }

    pub(crate) fn report_wait_on(
        runtime: &mut CoreRuntime,
        project_id: &str,
        check_id: &str,
        evidence: &str,
        due_in_seconds: Option<u64>,
        waiting_on: Option<termloop_domain::PlaybookWaitingOn>,
        at: u64,
    ) -> Value {
        let claim = runtime
            .claim_next_playbook_step_or_idle(project_id, check_id.into(), at)
            .unwrap();
        runtime
            .report_steward_step_verdicts(
                &claim.capability.expect("the waiting Task is due"),
                vec![StewardStepVerdict {
                    task_id: "task-1".into(),
                    verdict: PlaybookStepVerdict::Waiting,
                    evidence: evidence.into(),
                    due_in_seconds,
                    waiting_on,
                }],
                format!("report-{check_id}"),
                at + 1_000,
            )
            .unwrap()
    }

    fn task_1_progress(runtime: &CoreRuntime) -> PlaybookStepProgress {
        runtime
            .store
            .playbook_step_progress()
            .iter()
            .find(|answer| {
                answer.task_id == "task-1" && answer.verdict != PlaybookStepVerdict::Passed
            })
            .cloned()
            .unwrap()
    }

    #[test]
    fn rephrased_evidence_never_wakes_the_steward_but_a_stall_does_once() {
        const HOUR: u64 = 60 * 60 * 1_000;
        let (mut runtime, root, project_id) = auto_handled_pipeline();
        let first = report_waiting(
            &mut runtime,
            &project_id,
            "check-1",
            "No review.",
            None,
            NOW,
        );
        assert_eq!(first["stewardReviewRequired"], false);
        let mut at = task_1_progress(&runtime).next_attempt_at_epoch_ms.unwrap();
        let reworded = report_waiting(
            &mut runtime,
            &project_id,
            "check-2",
            "Still no review on the pull request.",
            None,
            at,
        );
        assert_eq!(reworded["stewardReviewRequired"], false);
        assert_eq!(reworded["stewardWakes"][0]["reason"], "unchanged");
        assert_eq!(
            task_1_progress(&runtime).waiting_since_epoch_ms,
            Some(NOW + 1_000)
        );

        // Past the stall window the Steward hears it once, then not again.
        at = at.max(NOW + 4 * HOUR + 1_000);
        let stalled = report_waiting(&mut runtime, &project_id, "check-3", "No review.", None, at);
        assert_eq!(stalled["stewardReviewRequired"], true);
        assert_eq!(stalled["stewardWakes"][0]["reason"], "stalled");
        let at = task_1_progress(&runtime).next_attempt_at_epoch_ms.unwrap();
        let later = report_waiting(&mut runtime, &project_id, "check-4", "Reworded.", None, at);
        assert_eq!(later["stewardReviewRequired"], false);
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_due_time_never_collapses_the_backoff_and_a_watched_wait_falls_back_slowly() {
        let (mut runtime, root, project_id) = auto_handled_pipeline();
        report_waiting(&mut runtime, &project_id, "check-1", "Waiting.", None, NOW);
        let base = task_1_progress(&runtime).backoff_delay_ms.unwrap();
        let at = task_1_progress(&runtime).next_attempt_at_epoch_ms.unwrap();
        // A near due time brings this check forward, but not closer than the
        // minimum spacing, and the backoff it records still doubles.
        report_waiting(
            &mut runtime,
            &project_id,
            "check-2",
            "Waiting.",
            Some(10),
            at,
        );
        let progress = task_1_progress(&runtime);
        assert_eq!(
            progress.next_attempt_at_epoch_ms,
            Some(at + 1_000 + DUE_MIN_SPACING_MS)
        );
        let doubled = progress.backoff_delay_ms.unwrap();
        assert!(
            doubled
                >= base
                    .saturating_mul(2)
                    .min(REPEATED_ANSWER_DELAY_MAX_MS.max(base))
        );

        // A wait Core watches is asked again only on the slow fallback.
        let at = progress.next_attempt_at_epoch_ms.unwrap();
        let watched = report_wait_on(
            &mut runtime,
            &project_id,
            "check-3",
            "Waiting for review.",
            None,
            Some(pull_request_wait("12")),
            at,
        );
        assert_eq!(watched["stewardWakes"][0]["reason"], "waitingOnChanged");
        let progress = task_1_progress(&runtime);
        assert!(
            progress.next_attempt_at_epoch_ms.unwrap()
                >= at + 1_000 + WATCHED_WAIT_FALLBACK_DELAY_MS
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_reached_due_time_wakes_the_steward_once_and_a_plain_wait_wakes_nobody() {
        const HOUR: u64 = 60 * 60 * 1_000;
        let (mut runtime, root, project_id) = auto_handled_pipeline();
        let evidence = "Deployed to prd. /investigate is due one hour after the deploy.";
        let first = report_waiting(
            &mut runtime,
            &project_id,
            "check-1",
            evidence,
            Some(3_600),
            NOW,
        );
        // A plain wait with its due time ahead is only recorded.
        assert_eq!(first["stewardReviewRequired"], false);
        assert_eq!(first["stewardWakes"][0]["reason"], "unchanged");
        let due_at = task_1_progress(&runtime).due_at_epoch_ms.unwrap();
        assert_eq!(due_at, NOW + 1_000 + HOUR);
        assert!(task_1_progress(&runtime).next_attempt_at_epoch_ms.unwrap() <= due_at);

        // Before the due time the same wait stays quiet, and an evaluator
        // re-declaring a slightly later due time keeps the first.
        let retry_at = task_1_progress(&runtime).next_attempt_at_epoch_ms.unwrap();
        assert!(retry_at < due_at);
        let early = report_waiting(
            &mut runtime,
            &project_id,
            "check-2",
            evidence,
            Some(3_000),
            retry_at,
        );
        assert_eq!(early["stewardReviewRequired"], false);
        assert_eq!(early["stewardWakes"][0]["reason"], "unchanged");
        assert_eq!(task_1_progress(&runtime).due_at_epoch_ms, Some(due_at));
        assert!(
            runtime.read_routine_findings(&project_id).unwrap()["routines"][0]["findings"]
                .as_array()
                .is_none_or(Vec::is_empty)
        );

        // Once due, the unchanged evidence is a new finding the Steward sees,
        // even when the check at the due moment declares no due time itself.
        let due = report_waiting(&mut runtime, &project_id, "check-3", evidence, None, due_at);
        assert_eq!(due["stewardReviewRequired"], true);
        assert_eq!(due["stewardWakes"][0]["reason"], "dueReached");
        assert_eq!(task_1_progress(&runtime).due_at_epoch_ms, Some(due_at));
        let findings = runtime.read_routine_findings(&project_id).unwrap();
        let findings = findings["routines"][0]["findings"].as_array().unwrap();
        assert_eq!(findings.len(), 1);
        let due_finding_id = findings[0]["id"].as_str().unwrap().to_owned();
        runtime
            .resolve_routine_finding(&project_id, &due_finding_id, "dismissed", due_at + 2_000)
            .unwrap();

        // After the due time, re-declaring "due now" on each check names the
        // same reached moment, so the handled wait stays quiet.
        let after_at = task_1_progress(&runtime).next_attempt_at_epoch_ms.unwrap();
        let after = report_waiting(
            &mut runtime,
            &project_id,
            "check-4",
            evidence,
            Some(0),
            after_at,
        );
        assert_eq!(after["stewardReviewRequired"], false);
        assert_eq!(after["stewardWakes"][0]["reason"], "unchanged");
        assert_eq!(task_1_progress(&runtime).due_at_epoch_ms, Some(due_at));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_due_time_reached_by_a_check_declaring_the_next_one_still_wakes_the_steward() {
        const HOUR: u64 = 60 * 60 * 1_000;
        let (mut runtime, root, project_id) = auto_handled_pipeline();
        let evidence = "Deployed to prd. /investigate is due one hour after the deploy.";
        report_waiting(
            &mut runtime,
            &project_id,
            "check-1",
            evidence,
            Some(3_600),
            NOW,
        );
        let due_at = task_1_progress(&runtime).due_at_epoch_ms.unwrap();

        // The check at the due moment already declares the next due time an
        // hour ahead; the one it reached is still the Steward's to handle.
        let due = report_waiting(
            &mut runtime,
            &project_id,
            "check-2",
            evidence,
            Some(3_600),
            due_at,
        );
        assert_eq!(due["stewardReviewRequired"], true);
        assert_eq!(due["stewardWakes"][0]["reason"], "dueReached");
        assert_eq!(
            task_1_progress(&runtime).due_at_epoch_ms,
            Some(due_at + 1_000 + HOUR)
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn an_every_check_step_hands_even_a_handled_finding_to_the_steward() {
        // Inside the wait's stall window, so only the every-check delivery speaks.
        const LATER: u64 = 3 * 60 * 60 * 1_000;
        let (mut runtime, root, project_id) = auto_handled_pipeline();
        let mut playbook = runtime
            .store
            .playbook_for_project(&project_id)
            .unwrap()
            .clone();
        for milestone in &mut playbook.milestones {
            milestone.steward_delivery = termloop_domain::PlaybookStewardDelivery::EveryCheck;
        }
        playbook.revision += 1;
        let revision = runtime.state_revision();
        runtime
            .store
            .set_playbook_configuration(&runtime.write_authority, playbook, revision)
            .unwrap();
        let first = report_waiting(&mut runtime, &project_id, "check-1", "Open.", None, NOW);
        assert_eq!(first["stewardWakes"][0]["reason"], "everyCheck");
        let finding_id =
            runtime.read_routine_findings(&project_id).unwrap()["routines"][0]["findings"][0]["id"]
                .as_str()
                .unwrap()
                .to_owned();
        runtime
            .resolve_routine_finding(&project_id, &finding_id, "dismissed", NOW + 2_000)
            .unwrap();

        let again = report_waiting(
            &mut runtime,
            &project_id,
            "check-2",
            "Open.",
            None,
            NOW + LATER,
        );
        assert_eq!(again["stewardReviewRequired"], true);
        assert_eq!(again["stewardWakes"][0]["reason"], "everyCheck");
        let report = runtime.read_routine_findings(&project_id).unwrap();
        assert_eq!(
            report["routines"][0]["findings"].as_array().unwrap().len(),
            1
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_wait_that_returns_to_an_earlier_target_still_wakes_the_steward() {
        let (mut runtime, root, project_id) = auto_handled_pipeline();
        let run = |id: &str| termloop_domain::PlaybookWaitingOn {
            kind: termloop_domain::PlaybookWaitingOnKind::GithubRun,
            reference: Some(id.into()),
            watch_id: None,
        };
        let mut reasons = Vec::new();
        for (index, target) in ["101", "202", "101"].into_iter().enumerate() {
            let check = format!("check-{index}");
            // Past the slow fallback a watched wait checks again after.
            let at = NOW + index as u64 * (2 * 60 * 60 * 1_000 + 60_000);
            let report = report_wait_on(
                &mut runtime,
                &project_id,
                &check,
                "CI is running.",
                None,
                Some(run(target)),
                at,
            );
            reasons.push(
                report["stewardWakes"][0]["reason"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
            );
        }
        assert_eq!(
            reasons,
            ["waitingOnChanged", "waitingOnChanged", "waitingOnChanged"]
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_wait_that_returns_to_an_earlier_state_is_recorded_when_nobody_reviews_findings() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        // task-2 is done, so every claim is task-1's own.
        let revision = runtime.state_revision();
        runtime
            .set_task_playbook_position(&project_id, "task-2", 2, 1, revision, NOW)
            .unwrap();
        let something = termloop_domain::PlaybookWaitingOn {
            kind: termloop_domain::PlaybookWaitingOnKind::Other,
            reference: None,
            watch_id: None,
        };
        // Soon enough after each other that the wait never counts as stalled.
        for (index, waiting_on) in [None, Some(something), None].into_iter().enumerate() {
            report_wait_on(
                &mut runtime,
                &project_id,
                &format!("check-{index}"),
                "Not there yet.",
                None,
                waiting_on.clone(),
                NOW + index as u64 * 1_300_000,
            );
            assert_eq!(task_1_progress(&runtime).waiting_on, waiting_on);
        }
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_steward_request_lands_on_the_current_step_and_survives_its_rechecks() {
        const DAY: u64 = 24 * 60 * 60 * 1_000;
        let (mut runtime, root, project_id) = auto_handled_pipeline();
        // No answer at the current step yet: the step's first answer takes
        // the request over.
        assert!(
            runtime
                .record_playbook_steward_request(
                    &project_id,
                    "task-1",
                    termloop_domain::PlaybookStewardRequestKind::AgentStart,
                    "agent-1",
                    "Run /investigate",
                    NOW - 1_000,
                )
                .unwrap()
        );
        waiting_finding(&mut runtime, &project_id, "check-1", "Open.", NOW);
        let first = task_1_progress(&runtime);
        assert_eq!(first.steward_request_count, 1);
        assert_eq!(
            first.steward_request.unwrap().kind,
            termloop_domain::PlaybookStewardRequestKind::AgentStart
        );
        assert!(
            runtime
                .pending_playbook_steward_requests
                .get("task-1", &first.milestone_id)
                .is_none()
        );
        for at in [NOW + 2_000, NOW + 3_000] {
            assert!(
                runtime
                    .record_playbook_steward_request(
                        &project_id,
                        "task-1",
                        termloop_domain::PlaybookStewardRequestKind::Message,
                        "agent-1",
                        "Run\n /investigate for the prd deploy",
                        at,
                    )
                    .unwrap()
            );
        }
        report_waiting(
            &mut runtime,
            &project_id,
            "check-2",
            "Still open.",
            None,
            NOW + DAY,
        );
        let progress = task_1_progress(&runtime);
        assert_eq!(progress.steward_request_count, 3);
        let request = progress.steward_request.unwrap();
        assert_eq!(request.summary, "Run /investigate for the prd deploy");
        assert_eq!(request.sent_at_epoch_ms, NOW + 3_000);
        assert!(matches!(
            runtime.record_playbook_steward_request(
                &project_id,
                "missing",
                termloop_domain::PlaybookStewardRequestKind::Message,
                "agent-1",
                "x",
                NOW,
            ),
            Err(CoreError::NotFound)
        ));
        std::fs::remove_dir_all(root).ok();
    }
}
