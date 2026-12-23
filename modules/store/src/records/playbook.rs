use termloop_domain::{
    PlaybookConfiguration, PlaybookRouteMove, PlaybookStepProgress, PlaybookTaskRoute,
    StewardConfiguration, TrackerConfiguration,
};

use super::super::{CoreWriteAuthority, CurrentState, Store, StoreError};

/// One atomic replacement of the user-owned Playbook and every internal
/// on-demand check needed to execute it. The first executable Playbook may
/// activate its already-configured Steward in the same transaction.
#[derive(Debug, Clone)]
pub struct PlaybookApply {
    pub configuration: PlaybookConfiguration,
    pub steward_configuration: Option<StewardConfiguration>,
    pub upsert_routines: Vec<TrackerConfiguration>,
    pub delete_routine_ids: Vec<String>,
    /// Replacements for answers that stay current across this save, keyed by
    /// Task and milestone. Core decides how an edited step reschedules its
    /// waiting answers; every replaced answer must already exist and still be
    /// asked by the next document.
    pub progress_updates: Vec<PlaybookStepProgress>,
    /// New passed answers for steps this save adds behind a Task's current
    /// position. Each must be a pass for a step the next document asks, and
    /// that Task must not already have an answer for it.
    pub progress_inserts: Vec<PlaybookStepProgress>,
    /// The paths of Tasks that keep one across this save.
    pub route_updates: Vec<PlaybookTaskRoute>,
    /// Answers, by Task and milestone, of steps this save moves a Task to:
    /// the step is judged again.
    pub progress_removals: Vec<(String, String)>,
}

/// Replaces every current answer of one Task in `next`, and drops every
/// on-demand finding about it. With independent lines a finding stays when the
/// answer it is about does: another line moved. The caller validates and
/// commits.
pub(crate) fn replace_task_answers(
    next: &mut CurrentState,
    project_id: &str,
    task_id: &str,
    answers: &[PlaybookStepProgress],
) -> Result<(), StoreError> {
    if !next
        .tasks
        .iter()
        .any(|task| task.id == task_id && task.project_id == project_id)
        || !next
            .playbook_configurations
            .iter()
            .any(|configuration| configuration.project_id == project_id)
        || answers.iter().any(|answer| answer.task_id != task_id)
    {
        return Err(StoreError::ConstraintViolation);
    }
    let untouched = if super::playbook_route::has_independent_lines(next, task_id) {
        next.playbook_step_progress
            .iter()
            .filter(|known| known.task_id == task_id && answers.contains(known))
            .map(|known| known.routine_id.clone())
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    next.playbook_step_progress
        .retain(|progress| progress.task_id != task_id);
    next.playbook_step_progress.extend(answers.iter().cloned());
    for routine in &mut next.tracker_configurations {
        if !routine.trigger_mode.is_scheduled() && !untouched.contains(&routine.id) {
            routine
                .pending_routine_findings
                .retain(|finding| !finding.related_task_ids.iter().any(|id| id == task_id));
        }
    }
    Ok(())
}

/// Whether one answer contradicts the state it is stored in.
///
/// The same rule decides a write and a load: an answer belongs to exactly one
/// existing Task, answers a question that Task's Project is asking on the
/// pipeline it is walking right now, and is the only answer that Task gives to
/// that question. Writing rows the loader would reject would produce a state
/// file that no longer reopens, so both paths ask this one question.
pub(crate) fn step_progress_conflicts(
    state: &CurrentState,
    progress: &PlaybookStepProgress,
    others: &[PlaybookStepProgress],
) -> bool {
    let Some(task) = state.tasks.iter().find(|task| task.id == progress.task_id) else {
        return true;
    };
    !progress.is_valid()
        || !state.playbook_configurations.iter().any(|configuration| {
            configuration.project_id == task.project_id
                && configuration.progress_matches_current_step(progress)
        })
        || others.iter().any(|candidate| {
            candidate.task_id == progress.task_id && candidate.milestone_id == progress.milestone_id
        })
}

impl Store {
    pub fn playbook_configurations(&self) -> &[PlaybookConfiguration] {
        &self.state.playbook_configurations
    }

    /// The one Playbook document this Project keeps, if it has one.
    pub fn playbook_for_project(&self, project_id: &str) -> Option<&PlaybookConfiguration> {
        self.state
            .playbook_configurations
            .iter()
            .find(|configuration| configuration.project_id == project_id)
    }

    /// Every Task's current answer to the questions its Project is asking.
    pub fn playbook_step_progress(&self) -> &[PlaybookStepProgress] {
        &self.state.playbook_step_progress
    }

    /// Applies a complete Playbook execution plan in one durable commit.
    /// There is no observable revision in which the document exists without
    /// its checks, or its checks exist without the document that owns them.
    pub fn apply_playbook(
        &mut self,
        _authority: &CoreWriteAuthority,
        apply: PlaybookApply,
        expected_revision: u64,
    ) -> Result<PlaybookConfiguration, StoreError> {
        if expected_revision != self.state.revision {
            return Err(StoreError::RevisionConflict);
        }
        let previous = self.state.clone();
        let mut next = previous.clone();

        if let Some(steward) = apply.steward_configuration {
            if steward.project_id != apply.configuration.project_id || !steward.enabled {
                return Err(StoreError::ConstraintViolation);
            }
            let Some(current) = next
                .steward_configurations
                .iter_mut()
                .find(|current| current.project_id == steward.project_id)
            else {
                return Err(StoreError::ConstraintViolation);
            };
            *current = steward.clone();
            super::configuration_version::record_steward_version(
                &mut next,
                &steward,
                None,
                "Playbook activated Steward",
            );
        }

        let upsert_ids = apply
            .upsert_routines
            .iter()
            .map(|routine| routine.id.as_str())
            .collect::<std::collections::HashSet<_>>();
        if apply
            .delete_routine_ids
            .iter()
            .any(|id| upsert_ids.contains(id.as_str()))
        {
            return Err(StoreError::ConstraintViolation);
        }
        let deleted_routines = next
            .tracker_configurations
            .iter()
            .filter(|routine| apply.delete_routine_ids.iter().any(|id| id == &routine.id))
            .map(|routine| (routine.project_id.clone(), routine.id.clone()))
            .collect::<Vec<_>>();
        next.tracker_configurations
            .retain(|routine| !apply.delete_routine_ids.iter().any(|id| id == &routine.id));
        for routine in apply.upsert_routines {
            match next
                .tracker_configurations
                .iter()
                .position(|current| current.id == routine.id)
            {
                Some(index) => next.tracker_configurations[index] = routine.clone(),
                None => next.tracker_configurations.push(routine.clone()),
            }
            super::configuration_version::record_routine_version(
                &mut next,
                &routine,
                None,
                "Playbook saved Routine",
            );
        }
        for (project_id, routine_id) in deleted_routines {
            let target = termloop_domain::ImproverSessionTarget {
                target_kind: termloop_domain::ImproverSessionTargetKind::RoutineInstructions,
                target_id: Some(routine_id),
            };
            super::configuration_version::remove_configuration_target_state(
                &mut next,
                &project_id,
                &target,
            );
        }

        match next
            .playbook_configurations
            .iter()
            .position(|current| current.project_id == apply.configuration.project_id)
        {
            Some(index) => next.playbook_configurations[index] = apply.configuration.clone(),
            None => next
                .playbook_configurations
                .push(apply.configuration.clone()),
        }
        // Step answers are current state for the active pipeline. Replacing the
        // document retires every answer that the next active pipeline no longer
        // asks, in the same transaction as the checks and document.
        let project_task_ids = next
            .tasks
            .iter()
            .filter(|task| task.project_id == apply.configuration.project_id)
            .map(|task| task.id.as_str())
            .collect::<std::collections::HashSet<_>>();
        next.playbook_step_progress.retain(|progress| {
            !project_task_ids.contains(progress.task_id.as_str())
                || apply.configuration.progress_matches_current_step(progress)
        });
        if apply
            .route_updates
            .iter()
            .map(|route| &route.task_id)
            .chain(apply.progress_removals.iter().map(|(task_id, _)| task_id))
            .any(|task_id| !project_task_ids.contains(task_id.as_str()))
        {
            return Err(StoreError::ConstraintViolation);
        }
        next.playbook_step_progress.retain(|progress| {
            !apply
                .progress_removals
                .iter()
                .any(|(task_id, milestone_id)| {
                    *task_id == progress.task_id && *milestone_id == progress.milestone_id
                })
        });
        for insert in apply.progress_inserts {
            if !project_task_ids.contains(insert.task_id.as_str())
                || insert.verdict != termloop_domain::PlaybookStepVerdict::Passed
                || !apply.configuration.progress_matches_current_step(&insert)
                || next.playbook_step_progress.iter().any(|current| {
                    current.task_id == insert.task_id && current.milestone_id == insert.milestone_id
                })
            {
                return Err(StoreError::ConstraintViolation);
            }
            next.playbook_step_progress.push(insert);
        }
        for update in apply.progress_updates {
            if !project_task_ids.contains(update.task_id.as_str()) {
                return Err(StoreError::ConstraintViolation);
            }
            let Some(current) = next.playbook_step_progress.iter_mut().find(|current| {
                current.task_id == update.task_id
                    && current.milestone_id == update.milestone_id
                    && current.routine_id == update.routine_id
            }) else {
                return Err(StoreError::ConstraintViolation);
            };
            *current = update;
        }
        for route in apply.route_updates {
            let task_id = route.task_id.clone();
            super::playbook_route::set_route(&mut next, &task_id, Some(route));
        }
        // Paths belong to lines: one whose line the document no longer has
        // goes with it.
        let project_task_ids = self.project_task_ids(&apply.configuration.project_id);
        next.playbook_task_routes.retain(|route| {
            !project_task_ids.contains(&route.task_id) || apply.configuration.has_line_of(route)
        });

        // The snapshot helpers expect the Playbook-to-Routine relation to have
        // already passed validation. Validate the candidate before recording
        // its immutable snapshot so malformed input is rejected, never allowed
        // to reach that internal invariant.
        crate::validation::validate_current_state(&next)
            .map_err(|_| StoreError::ConstraintViolation)?;
        super::configuration_version::record_playbook_version(
            &mut next,
            &apply.configuration,
            None,
            "Playbook saved",
        );
        crate::validation::validate_current_state(&next)
            .map_err(|_| StoreError::ConstraintViolation)?;
        self.state = next;
        self.commit_or_restore(previous)?;
        Ok(apply.configuration)
    }

    /// Replaces the one current Playbook document for its Project, creating it
    /// when absent. Document-revision monotonicity is checked by core; the
    /// store enforces validity, project existence, and the global revision CAS.
    ///
    /// Stored verdicts are scoped to the pipeline a Project is actually
    /// walking, so this drops in the same transaction every answer the next
    /// document no longer asks for. Splitting that into a second command would
    /// leave a revision in which a Task's position is read from answers to
    /// questions that are gone.
    pub fn set_playbook_configuration(
        &mut self,
        _authority: &CoreWriteAuthority,
        configuration: PlaybookConfiguration,
        expected_revision: u64,
    ) -> Result<PlaybookConfiguration, StoreError> {
        if expected_revision != self.state.revision {
            return Err(StoreError::RevisionConflict);
        }
        if !configuration.is_valid()
            || !self
                .state
                .projects
                .iter()
                .any(|project| project.id == configuration.project_id)
            // Every step names the Routine that checks it; that Routine must
            // already exist in this Project, or the step could never be decided.
            // Kept pipelines are checked too: one naming a deleted Routine
            // would only break later, the moment the user switched back to it.
            || configuration.all_milestones().any(|milestone| {
                !self.state.tracker_configurations.iter().any(|routine| {
                    routine.id == milestone.routine_id
                        && routine.project_id == configuration.project_id
                })
            })
        {
            return Err(StoreError::ConstraintViolation);
        }
        let project_task_ids = self.project_task_ids(&configuration.project_id);
        let retained = |progress: &PlaybookStepProgress| {
            !project_task_ids.contains(&progress.task_id)
                || configuration.progress_matches_current_step(progress)
        };
        let current_index = self
            .state
            .playbook_configurations
            .iter()
            .position(|current| current.project_id == configuration.project_id);
        if current_index.map(|index| &self.state.playbook_configurations[index])
            == Some(&configuration)
            && self.state.playbook_step_progress.iter().all(retained)
        {
            return Ok(configuration);
        }
        let previous = self.state.clone();
        if let Some(index) = current_index {
            self.state.playbook_configurations[index] = configuration.clone();
        } else {
            self.state
                .playbook_configurations
                .push(configuration.clone());
        }
        super::configuration_version::record_playbook_version(
            &mut self.state,
            &configuration,
            None,
            "Playbook saved",
        );
        self.state.playbook_step_progress.retain(retained);
        self.commit_or_restore(previous)?;
        Ok(configuration)
    }

    /// Records the focused Task's answer to one pipeline step. The command
    /// retains its vector shape so validation and persistence remain atomic.
    pub fn record_playbook_step_progress(
        &mut self,
        _authority: &CoreWriteAuthority,
        project_id: &str,
        answers: Vec<PlaybookStepProgress>,
        expected_revision: u64,
    ) -> Result<Vec<PlaybookStepProgress>, StoreError> {
        if expected_revision != self.state.revision {
            return Err(StoreError::RevisionConflict);
        }
        if self.playbook_for_project(project_id).is_none() {
            return Err(StoreError::NotFound);
        }
        if step_progress_batch_is_invalid(&self.state, project_id, &answers) {
            return Err(StoreError::ConstraintViolation);
        }
        let previous = self.state.clone();
        apply_step_progress(&mut self.state, &answers);
        if self.state.playbook_step_progress == previous.playbook_step_progress {
            return Ok(answers);
        }
        self.commit_or_restore(previous)?;
        Ok(answers)
    }

    /// Records one pipeline verdict batch and the exact on-demand Routine
    /// state derived from that same batch in one durable commit. Waiting
    /// findings must never exist without their verdict, and a moved Task must
    /// never retain a finding that the same run made stale. An answer that took
    /// an exit moves its Task along `route_move` in the same commit, and
    /// `actions` are what its step does about it.
    #[allow(clippy::too_many_arguments)]
    pub fn record_playbook_step_progress_with_routine(
        &mut self,
        _authority: &CoreWriteAuthority,
        project_id: &str,
        answers: Vec<PlaybookStepProgress>,
        routine: TrackerConfiguration,
        evaluation: Option<termloop_domain::PlaybookEvaluationRecord>,
        route_move: Option<PlaybookRouteMove>,
        actions: Vec<termloop_domain::PlaybookActionRun>,
        expected_revision: u64,
    ) -> Result<Vec<PlaybookStepProgress>, StoreError> {
        if expected_revision != self.state.revision {
            return Err(StoreError::RevisionConflict);
        }
        if self.playbook_for_project(project_id).is_none()
            || routine.project_id != project_id
            || routine.trigger_mode.is_scheduled()
            || step_progress_batch_is_invalid(&self.state, project_id, &answers)
        {
            return Err(StoreError::ConstraintViolation);
        }
        let Some(routine_index) = self
            .state
            .tracker_configurations
            .iter()
            .position(|current| current.id == routine.id && current.project_id == project_id)
        else {
            return Err(StoreError::NotFound);
        };
        if answers.iter().any(|answer| answer.routine_id != routine.id) {
            return Err(StoreError::ConstraintViolation);
        }

        let previous = self.state.clone();
        let mut next = previous.clone();
        apply_step_progress(&mut next, &answers);
        next.tracker_configurations[routine_index] = routine;
        if let Some(record) = evaluation {
            if record.project_id != project_id
                || !answers.iter().any(|answer| {
                    answer.task_id == record.task_id
                        && answer.milestone_id == record.milestone_id
                        && answer.evidence == record.evidence
                        && record.finished_at_epoch_ms == Some(answer.decided_at_epoch_ms)
                        && matches!(
                            (answer.verdict, record.outcome),
                            (
                                termloop_domain::PlaybookStepVerdict::Passed,
                                termloop_domain::PlaybookEvaluationOutcome::Passed
                            ) | (
                                termloop_domain::PlaybookStepVerdict::Waiting,
                                termloop_domain::PlaybookEvaluationOutcome::Waiting
                            ) | (
                                termloop_domain::PlaybookStepVerdict::Blocked,
                                termloop_domain::PlaybookEvaluationOutcome::Blocked
                            )
                        )
                })
            {
                return Err(StoreError::ConstraintViolation);
            }
            super::playbook_watching::note_yes(&mut next, &record);
            super::playbook_evaluation::apply_finished(&mut next, record)?;
        }
        if let Some(route_move) = route_move {
            let task_id = route_move.route.task_id.clone();
            if !answers.iter().any(|answer| answer.task_id == task_id) {
                return Err(StoreError::ConstraintViolation);
            }
            super::playbook_route::apply_route_move(&mut next, &task_id, route_move)?;
        }
        super::playbook_action::add_runs(&mut next, actions);
        // Named, so a refused verdict can say which records refused it.
        if let Some(rule) = crate::validation::invalid_state_rule(&next) {
            return Err(StoreError::InvalidState { rule });
        }
        self.state = next;
        self.commit_or_restore(previous)?;
        Ok(answers)
    }

    /// Records the Steward's latest request to a Task's Agent on that Task's
    /// current answer for one step. The answer keeps only this latest request
    /// and a count; it is never a log of requests.
    pub fn record_playbook_steward_request(
        &mut self,
        _authority: &CoreWriteAuthority,
        task_id: &str,
        milestone_id: &str,
        request: termloop_domain::PlaybookStewardRequest,
        expected_revision: u64,
    ) -> Result<PlaybookStepProgress, StoreError> {
        if expected_revision != self.state.revision {
            return Err(StoreError::RevisionConflict);
        }
        if !request.is_valid() {
            return Err(StoreError::ConstraintViolation);
        }
        let Some(index) = self
            .state
            .playbook_step_progress
            .iter()
            .position(|progress| {
                progress.task_id == task_id && progress.milestone_id == milestone_id
            })
        else {
            return Err(StoreError::NotFound);
        };
        let previous = self.state.clone();
        let progress = &mut self.state.playbook_step_progress[index];
        progress.steward_request = Some(request);
        progress.steward_request_count = progress.steward_request_count.saturating_add(1);
        let recorded = progress.clone();
        self.commit_or_restore(previous)?;
        Ok(recorded)
    }

    /// Replaces every current pipeline answer for exactly one Task in one
    /// commit. Core owns which answers represent the requested position; the
    /// Store only proves that the complete replacement belongs to this Task
    /// and to questions its Project is currently asking.
    pub fn replace_task_playbook_progress(
        &mut self,
        _authority: &CoreWriteAuthority,
        project_id: &str,
        task_id: &str,
        answers: Vec<PlaybookStepProgress>,
        expected_revision: u64,
    ) -> Result<Vec<PlaybookStepProgress>, StoreError> {
        if expected_revision != self.state.revision {
            return Err(StoreError::RevisionConflict);
        }
        let mut next = self.state.clone();
        replace_task_answers(&mut next, project_id, task_id, &answers)?;
        if crate::validation::validate_current_state(&next).is_err() {
            return Err(StoreError::ConstraintViolation);
        }
        if next.playbook_step_progress == self.state.playbook_step_progress
            && next.tracker_configurations == self.state.tracker_configurations
        {
            return Ok(answers);
        }
        let previous = std::mem::replace(&mut self.state, next);
        self.commit_or_restore(previous)?;
        Ok(answers)
    }

    /// Sends one Task back to an earlier step in one commit: its complete next
    /// answer set, the answering step's Routine state, and the evaluator's
    /// finished receipt land together, and every on-demand finding about the
    /// Task is dropped because the question it described is no longer asked.
    /// Core owns which answers the send-back keeps; the Store proves they are
    /// this Task's answers to questions its Project is asking right now.
    /// `route` replaces the path of a Task that has one.
    #[allow(clippy::too_many_arguments)]
    pub fn rewind_task_playbook_progress(
        &mut self,
        _authority: &CoreWriteAuthority,
        project_id: &str,
        task_id: &str,
        answers: Vec<PlaybookStepProgress>,
        routine: TrackerConfiguration,
        evaluation: Option<termloop_domain::PlaybookEvaluationRecord>,
        route: Option<PlaybookTaskRoute>,
        expected_revision: u64,
    ) -> Result<Vec<PlaybookStepProgress>, StoreError> {
        if expected_revision != self.state.revision {
            return Err(StoreError::RevisionConflict);
        }
        if !self
            .state
            .tasks
            .iter()
            .any(|task| task.id == task_id && task.project_id == project_id)
            || self.playbook_for_project(project_id).is_none()
            || routine.project_id != project_id
            || routine.trigger_mode.is_scheduled()
            || answers.iter().any(|answer| answer.task_id != task_id)
            || route.as_ref().is_some_and(|route| route.task_id != task_id)
        {
            return Err(StoreError::ConstraintViolation);
        }
        let Some(routine_index) = self
            .state
            .tracker_configurations
            .iter()
            .position(|current| current.id == routine.id && current.project_id == project_id)
        else {
            return Err(StoreError::NotFound);
        };

        let previous = self.state.clone();
        let mut next = previous.clone();
        next.playbook_step_progress
            .retain(|progress| progress.task_id != task_id);
        next.playbook_step_progress.extend(answers.iter().cloned());
        if route.is_some() {
            super::playbook_route::set_route(&mut next, task_id, route);
        }
        next.tracker_configurations[routine_index] = routine;
        for routine in &mut next.tracker_configurations {
            if !routine.trigger_mode.is_scheduled() {
                routine
                    .pending_routine_findings
                    .retain(|finding| !finding.related_task_ids.iter().any(|id| id == task_id));
            }
        }
        if let Some(record) = evaluation {
            if record.project_id != project_id
                || record.task_id != task_id
                || record.outcome != termloop_domain::PlaybookEvaluationOutcome::Rewound
                || !answers.iter().any(|answer| {
                    answer.milestone_id == record.milestone_id
                        && answer.evidence == record.evidence
                        && answer.verdict == termloop_domain::PlaybookStepVerdict::Waiting
                        && record.finished_at_epoch_ms == Some(answer.decided_at_epoch_ms)
                })
            {
                return Err(StoreError::ConstraintViolation);
            }
            super::playbook_evaluation::apply_finished(&mut next, record)?;
        }
        // Named, so a refused verdict can say which records refused it.
        if let Some(rule) = crate::validation::invalid_state_rule(&next) {
            return Err(StoreError::InvalidState { rule });
        }
        self.state = next;
        self.commit_or_restore(previous)?;
        Ok(answers)
    }

    fn project_task_ids(&self, project_id: &str) -> Vec<String> {
        self.state
            .tasks
            .iter()
            .filter(|task| task.project_id == project_id)
            .map(|task| task.id.clone())
            .collect()
    }
}

fn step_progress_batch_is_invalid(
    state: &CurrentState,
    project_id: &str,
    answers: &[PlaybookStepProgress],
) -> bool {
    answers.iter().enumerate().any(|(index, answer)| {
        // The batch is addressed to one Project, so an answer for a Task
        // outside it is refused before the shared rule resolves that Task's
        // own Project and finds a question there.
        !state
            .tasks
            .iter()
            .any(|task| task.id == answer.task_id && task.project_id == project_id)
            || step_progress_conflicts(state, answer, &answers[index + 1..])
    })
}

fn apply_step_progress(state: &mut CurrentState, answers: &[PlaybookStepProgress]) {
    for answer in answers {
        let existing = state.playbook_step_progress.iter().position(|current| {
            current.task_id == answer.task_id && current.milestone_id == answer.milestone_id
        });
        match existing {
            Some(index) => state.playbook_step_progress[index] = answer.clone(),
            None => state.playbook_step_progress.push(answer.clone()),
        }
    }
}
