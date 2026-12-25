//! Playbook step claims. TermLoop evaluates each step in its own evaluator,
//! so a step claim never waits on, belongs to, or is invalidated by the
//! Steward session. An enabled Steward marks the Project's automation on for
//! every Task. Without one, an enabled GitHub pull-request Task Source turns
//! it on only for the Tasks that source imported: nobody opens those Tasks or
//! starts their work, so nothing else would walk them through the Playbook.

use super::*;

impl CoreRuntime {
    fn playbook_steward(&self, project_id: &str) -> Option<termloop_domain::StewardConfiguration> {
        self.store
            .steward_configurations()
            .iter()
            .find(|steward| steward.project_id == project_id && steward.enabled)
            .cloned()
    }

    /// Whether this Project's Playbook automation is on for any Task. A step
    /// check stays valid across Steward relaunches, model changes, and busy
    /// turns.
    pub(crate) fn playbook_automation_enabled(&self, project_id: &str) -> bool {
        self.playbook_steward(project_id).is_some()
            || self.project_has_enabled_pull_request_source(project_id)
    }

    /// Whether this Project's Playbook automation is on for this Task: every
    /// Task under an enabled Steward, and otherwise only a Task an enabled
    /// pull-request source of the Project imported. A Desktop daemon leaves
    /// the imported ones alone.
    pub(crate) fn playbook_automation_covers_task(&self, project_id: &str, task_id: &str) -> bool {
        if self.task_belongs_to_teams(task_id) {
            return false;
        }
        self.playbook_steward(project_id).is_some()
            || self
                .enabled_pull_request_import_link(task_id)
                .is_some_and(|_| {
                    self.store
                        .tasks()
                        .iter()
                        .any(|task| task.id == task_id && task.project_id == project_id)
                })
    }

    /// Whether this Task is left out of a Project whose automation runs only
    /// for pull-request imports. Under an enabled Steward, or with no
    /// automation at all, no Task is left out, so those Projects schedule
    /// and show their steps exactly as before, but for what a Desktop daemon
    /// leaves to TermLoop Teams.
    pub(crate) fn playbook_task_left_out(&self, project_id: &str, task_id: &str) -> bool {
        self.task_belongs_to_teams(task_id)
            || self.playbook_steward(project_id).is_none()
                && self.project_has_enabled_pull_request_source(project_id)
                && !self.playbook_automation_covers_task(project_id, task_id)
    }

    /// When the active step `routine_id` evaluates is outside its hours at
    /// `at_epoch_ms`, the moment its window next opens. `None` while it is
    /// open, for a step without hours, and for a zone the database no longer
    /// knows, which fails open rather than stopping the pipeline.
    pub(super) fn step_closed_until(
        &self,
        project_id: &str,
        routine_id: &str,
        at_epoch_ms: u64,
    ) -> Option<u64> {
        let playbook = self.store.playbook_for_project(project_id)?;
        let milestone = playbook
            .milestones
            .iter()
            .find(|milestone| milestone.routine_id == routine_id)?;
        closed_until(playbook.active_hours_for(milestone)?, at_epoch_ms)
    }

    /// When the Project's scheduled Routines are shut by the Playbook's own
    /// working hours at `at_epoch_ms`, the moment those hours next open. Step
    /// windows never apply to scheduled Routines.
    pub(super) fn scheduled_routines_closed_until(
        &self,
        project_id: &str,
        at_epoch_ms: u64,
    ) -> Option<u64> {
        let playbook = self.store.playbook_for_project(project_id)?;
        closed_until(playbook.active_hours.as_ref()?, at_epoch_ms)
    }

    fn due_step_routines(&self, project_id: &str, now_epoch_ms: u64) -> Vec<TrackerConfiguration> {
        let mut due = self
            .store
            .tracker_configurations()
            .iter()
            .filter(|routine| {
                routine.enabled
                    && routine.project_id == project_id
                    && !routine.trigger_mode.is_scheduled()
            })
            .filter_map(|routine| {
                let due = self
                    .tracker_runtime
                    .next_due_epoch_ms
                    .get(&routine.id)
                    .copied()?;
                let explicitly_requested =
                    self.tracker_runtime.step_run_now.contains_key(&routine.id);
                (due <= now_epoch_ms).then(|| (!explicitly_requested, due, routine.clone()))
            })
            .collect::<Vec<_>>();
        due.sort_by(|left, right| {
            (left.0, left.1, &left.2.id).cmp(&(right.0, right.1, &right.2.id))
        });
        due.into_iter().map(|(_, _, routine)| routine).collect()
    }

    /// What a step check of this Routine is held by. Without a Steward its
    /// fields stay empty and zero: a step claim never belongs to its Session.
    pub(super) fn step_capability(
        &self,
        routine: &TrackerConfiguration,
        check_id: String,
        now_epoch_ms: u64,
    ) -> TrackerCheckCapability {
        let steward = self.playbook_steward(&routine.project_id);
        TrackerCheckCapability {
            project_id: routine.project_id.clone(),
            tracker_id: routine.id.clone(),
            check_id,
            generation: routine.generation,
            claimed_at_epoch_ms: now_epoch_ms,
            deadline_epoch_ms: now_epoch_ms.saturating_add(CHECK_DEADLINE_MAX_MS),
            steward_generation: steward.as_ref().map_or(0, |steward| steward.generation),
            steward_session_id: steward
                .and_then(|steward| steward.executor_session_id)
                .unwrap_or_default(),
        }
    }

    /// Claims the next due step check of one Project for one Task, or `None`
    /// when no step is due or the Project's evaluation slots are full.
    pub fn claim_next_playbook_step(
        &mut self,
        project_id: &str,
        check_id: String,
        now_epoch_ms: u64,
    ) -> Result<Option<StewardRoutineClaim>, CoreError> {
        if check_id.trim().is_empty() || check_id.len() > 128 {
            return Err(CoreError::InvalidParams("checkId".into()));
        }
        if !self.playbook_automation_enabled(project_id) {
            return Ok(None);
        }
        self.initialize_routine_schedules();
        if self.project_step_check_count(project_id) >= PROJECT_STEP_CHECKS_MAX {
            return Ok(None);
        }
        for routine in self.due_step_routines(project_id, now_epoch_ms) {
            let Some(step) = self.playbook_step_assignment(&routine.id) else {
                continue;
            };
            let Some(task_id) = step.waiting.first().map(|task| task.task_id.clone()) else {
                continue;
            };
            if !self.playbook_automation_covers_task(project_id, &task_id) {
                continue;
            }
            // "Run now" overrides exactly one Task's wait: the Task named in
            // Task details, or the first Task claimed for an unnamed request.
            // Every other Task at the step still waits for its own due time.
            let overrides_wait = match self.tracker_runtime.step_run_now.get_mut(&routine.id) {
                Some(run_now) if run_now.task_id.is_none() => {
                    run_now.task_id = Some(task_id);
                    true
                }
                Some(run_now) => run_now.task_id.as_deref() == Some(task_id.as_str()),
                None => false,
            };
            // Outside its hours a step waits for its window; only the user's
            // own "Run now" checks it anyway.
            if !overrides_wait
                && (step.due_at_epoch_ms > now_epoch_ms
                    || self
                        .step_closed_until(project_id, &routine.id, now_epoch_ms)
                        .is_some())
            {
                continue;
            }
            let capability = self.step_capability(&routine, check_id, now_epoch_ms);
            self.hold_routine_check(&routine.id, &capability, Some(&step));
            return Ok(Some(StewardRoutineClaim {
                result: steward_claims::assigned_routine_result(
                    &routine,
                    &capability,
                    now_epoch_ms,
                    Some(&step),
                ),
                capability: Some(capability),
            }));
        }
        Ok(None)
    }

    /// Claims every due step check across Projects, bounded by each Project's
    /// evaluation slots. Each claim is for one Task and is routed to its own
    /// evaluator; none of them waits for the Steward.
    pub fn admit_due_playbook_steps(&mut self, now_epoch_ms: u64) -> Vec<StewardRoutineClaim> {
        // Steward Projects in their usual order, then Projects whose
        // automation runs for pull-request imports alone.
        let mut project_ids = self
            .store
            .steward_configurations()
            .iter()
            .filter(|steward| steward.enabled)
            .map(|steward| steward.project_id.clone())
            .collect::<Vec<_>>();
        for source in self.store.task_source_configurations() {
            if source.enabled
                && source.provider == termloop_domain::TaskSourceProvider::GithubPullRequests
                && !project_ids.contains(&source.project_id)
            {
                project_ids.push(source.project_id.clone());
            }
        }
        let mut claims = Vec::new();
        for project_id in project_ids {
            while let Ok(Some(claim)) = self.claim_next_playbook_step(
                &project_id,
                termloop_platform::generate_opaque_id(),
                now_epoch_ms,
            ) {
                claims.push(claim);
            }
        }
        claims
    }

    /// The earliest moment a step check could be claimed. A Project whose
    /// evaluation slots are full contributes nothing: a finishing check
    /// wakes the supervisor itself.
    pub(super) fn next_playbook_step_epoch_ms(&self, now_epoch_ms: u64) -> Option<u64> {
        self.store
            .tracker_configurations()
            .iter()
            .filter(|routine| {
                routine.enabled
                    && !routine.trigger_mode.is_scheduled()
                    && self.playbook_automation_enabled(&routine.project_id)
                    && self.project_step_check_count(&routine.project_id) < PROJECT_STEP_CHECKS_MAX
            })
            .filter_map(|routine| {
                let due = self
                    .tracker_runtime
                    .next_due_epoch_ms
                    .get(&routine.id)
                    .copied()?;
                if self.tracker_runtime.step_run_now.contains_key(&routine.id) {
                    return Some(due);
                }
                // A step due while its window is shut wakes when it opens,
                // not at a due time already passed.
                Some(
                    self.step_closed_until(&routine.project_id, &routine.id, due.max(now_epoch_ms))
                        .unwrap_or(due),
                )
            })
            .min()
    }

    /// Who answers this exact step claim. A claim nobody marked is a Routine
    /// run with no deterministic fallback.
    pub(crate) fn claimed_step_evaluation(
        &self,
        capability: &TrackerCheckCapability,
    ) -> (
        termloop_domain::PlaybookStepEvaluator,
        Option<termloop_domain::PlaybookDeterministicFallback>,
    ) {
        self.claimed_check(capability).map_or(
            (termloop_domain::PlaybookStepEvaluator::Routine, None),
            |check| check.step_evaluation,
        )
    }

    /// Records who answers this exact step claim. Returns `false` when the
    /// claim is no longer the one Core holds.
    pub(crate) fn mark_step_evaluation(
        &mut self,
        capability: &TrackerCheckCapability,
        evaluator: termloop_domain::PlaybookStepEvaluator,
        fallback: Option<termloop_domain::PlaybookDeterministicFallback>,
    ) -> bool {
        let Some(check) = self
            .tracker_runtime
            .health
            .get_mut(&capability.tracker_id)
            .and_then(|health| {
                health
                    .checks
                    .iter_mut()
                    .find(|check| check.check_id == capability.check_id)
            })
            .filter(|check| check.step_task_id.is_some())
        else {
            return false;
        };
        check.step_evaluation = (evaluator, fallback);
        true
    }

    /// Gives up this Task's step checks that were claimed for `head_oid`.
    /// Their evaluators are swept like those of any other lost claim.
    pub(crate) fn cancel_step_checks_at_head(&mut self, task_id: &str, head_oid: &str) {
        let routines = self
            .tracker_runtime
            .health
            .iter()
            .filter(|(_, health)| {
                health.checks.iter().any(|check| {
                    check.step_task_id.as_deref() == Some(task_id)
                        && check.step_head_oid.as_deref() == Some(head_oid)
                })
            })
            .map(|(routine_id, _)| routine_id.clone())
            .collect::<Vec<_>>();
        for routine_id in routines {
            self.tracker_runtime
                .cancel_step_task_check(&routine_id, task_id);
        }
    }

    /// Hands back a step claim whose evaluator could not be routed and holds
    /// that Task back until `retry_at_epoch_ms`, so a failing route cannot
    /// spin. Other Tasks at the step are unaffected.
    pub fn postpone_playbook_step(
        &mut self,
        capability: &TrackerCheckCapability,
        retry_at_epoch_ms: u64,
    ) {
        if self.stop_changed_step_trial(&capability.check_id) {
            return;
        }
        let task_id = self.claimed_step_task_id(capability);
        if self.release_steward_routine_claim(capability)
            && let Some(task_id) = task_id
        {
            self.tracker_runtime
                .step_task_not_before
                .insert((capability.tracker_id.clone(), task_id), retry_at_epoch_ms);
        }
    }

    /// Hands back a step claim nothing runs for yet when its change's
    /// developer was turned off meanwhile. Whether it did.
    pub(crate) fn hand_back_off_change(&mut self, capability: &TrackerCheckCapability) -> bool {
        let off = self
            .claimed_step_task_id(capability)
            .is_some_and(|task_id| !self.change_is_on(&task_id));
        if off {
            self.postpone_playbook_step(capability, 0);
        }
        off
    }
}

#[cfg(test)]
impl CoreRuntime {
    /// A step claim shaped like a Steward claim: idle when nothing is due.
    pub(crate) fn claim_next_playbook_step_or_idle(
        &mut self,
        project_id: &str,
        check_id: String,
        now_epoch_ms: u64,
    ) -> Result<StewardRoutineClaim, CoreError> {
        Ok(self
            .claim_next_playbook_step(project_id, check_id, now_epoch_ms)?
            .unwrap_or_else(|| StewardRoutineClaim {
                capability: None,
                result: json!({"status": "idle", "nextWakeAtEpochMs": null}),
            }))
    }
}

/// When `hours` are shut at `at_epoch_ms`, the moment they next open; `None`
/// while open, or for a zone the database no longer knows, which fails open
/// rather than stopping work.
fn closed_until(hours: &termloop_domain::PlaybookActiveHours, at_epoch_ms: u64) -> Option<u64> {
    let clock = termloop_platform::zoned_clock(at_epoch_ms, &hours.time_zone)?;
    let weekday =
        termloop_domain::PlaybookWeekday::from_monday_offset(u32::from(clock.days_from_monday));
    let wait_minutes = hours.minutes_until_open(weekday, clock.minute_of_day);
    (wait_minutes > 0).then(|| {
        at_epoch_ms
            .saturating_sub(clock.ms_into_minute)
            .saturating_add(u64::from(wait_minutes) * 60_000)
    })
}

#[cfg(test)]
mod tests {
    use crate::companion_integrations::playbook_runtime::tests::pipeline_runtime;
    use termloop_domain::{PlaybookActiveHours, PlaybookWeekday};

    /// 1970-01-01T00:16:40Z.
    const NOW: u64 = 1_000_000;
    const NINE_UTC: u64 = 9 * 60 * 60_000;

    fn set_hours(
        runtime: &mut crate::CoreRuntime,
        project_id: &str,
        playbook_hours: Option<(u16, u16)>,
        step_hours: Option<(u16, u16)>,
    ) {
        let window = |(start, end): (u16, u16)| PlaybookActiveHours {
            start_minute: start,
            end_minute: end,
            time_zone: "UTC".into(),
            weekdays: None,
        };
        let mut playbook = runtime
            .store
            .playbook_for_project(project_id)
            .unwrap()
            .clone();
        playbook.active_hours = playbook_hours.map(window);
        for milestone in &mut playbook.milestones {
            milestone.active_hours = step_hours.map(window);
        }
        let revision = runtime.state_revision();
        runtime
            .store
            .set_playbook_configuration(&runtime.write_authority, playbook, revision)
            .unwrap();
    }

    fn claims(runtime: &mut crate::CoreRuntime, project_id: &str, id: &str) -> bool {
        runtime
            .claim_next_playbook_step_or_idle(project_id, id.into(), NOW)
            .unwrap()
            .capability
            .is_some()
    }

    fn claimed_task(claim: &super::super::StewardRoutineClaim) -> String {
        claim.result["step"]["tasks"][0]["taskId"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    #[test]
    fn a_pull_request_source_runs_the_playbook_for_its_imports_without_a_steward() {
        use crate::companion_integrations::playbook_runtime::tests::{
            HEAD_A, import_pull_request_task, pipeline_runtime_with_steward,
        };
        let (mut runtime, root, project_id) = pipeline_runtime_with_steward(false);
        // No Steward and no pull-request source: nothing is automated.
        assert!(!runtime.playbook_automation_enabled(&project_id));
        assert!(runtime.admit_due_playbook_steps(NOW).is_empty());

        import_pull_request_task(&mut runtime, &root, &project_id, Some(HEAD_A));
        assert!(runtime.playbook_automation_enabled(&project_id));
        assert!(runtime.playbook_automation_covers_task(&project_id, "pr-task"));
        assert!(!runtime.playbook_automation_covers_task(&project_id, "task-1"));
        // Only the imported Task is claimed; the desktop Tasks at the same
        // step are left alone and never keep the scheduler due.
        let claims = runtime.admit_due_playbook_steps(NOW);
        assert_eq!(claims.len(), 1);
        assert_eq!(claimed_task(&claims[0]), "pr-task");
        let capability = claims[0].capability.clone().unwrap();
        assert_eq!(capability.steward_generation, 0);
        assert!(capability.steward_session_id.is_empty());
        assert!(runtime.admit_due_playbook_steps(NOW).is_empty());
        assert_eq!(runtime.next_playbook_step_epoch_ms(NOW), None);
        assert!(runtime.validate_current_check(&capability, NOW + 1).is_ok());
        // The claim is answered without any Steward session.
        let result = runtime
            .report_steward_step_verdicts(
                &capability,
                vec![
                    crate::companion_integrations::playbook_runtime::StewardStepVerdict {
                        task_id: "pr-task".into(),
                        verdict: termloop_domain::PlaybookStepVerdict::Passed,
                        evidence: "Reviewed and approved.".into(),
                        due_in_seconds: None,
                        waiting_on: None,
                    },
                ],
                "pass".into(),
                NOW + 2,
            )
            .unwrap();
        assert_eq!(result["passedCount"], 1);
        assert!(runtime.current_enabled_steward_wake(&project_id).is_none());

        // Disabling the source turns the automation off again.
        let revision = runtime.state_revision();
        runtime
            .update_pull_request_task_source(
                "pr-source",
                "Team pull requests".into(),
                false,
                vec!["main".into()],
                "review",
                5,
                300,
                1,
                revision,
                NOW + 3,
                None,
                None,
            )
            .unwrap();
        assert!(!runtime.playbook_automation_enabled(&project_id));
        assert!(!runtime.playbook_automation_covers_task(&project_id, "pr-task"));
        assert!(runtime.admit_due_playbook_steps(NOW + 4).is_empty());
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_desktop_task_run_now_is_refused_where_only_imports_are_automated() {
        use crate::companion_integrations::playbook_runtime::tests::{
            import_pull_request_task, pipeline_runtime_with_steward,
        };
        let (mut runtime, root, project_id) = pipeline_runtime_with_steward(false);
        import_pull_request_task(&mut runtime, &root, &project_id, None);
        let routine_id = runtime
            .store
            .playbook_for_project(&project_id)
            .unwrap()
            .milestones[0]
            .routine_id
            .clone();
        assert!(matches!(
            runtime.run_task_routine_now(&routine_id, "task-1", NOW),
            Err(crate::CoreError::PlaybookStepIdle)
        ));
        // An unknown head commit changes nothing about who is checked.
        let claims = runtime.admit_due_playbook_steps(NOW);
        assert_eq!(claims.len(), 1);
        assert_eq!(claimed_task(&claims[0]), "pr-task");
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn an_enabled_steward_still_checks_every_task_beside_a_pull_request_source() {
        use crate::companion_integrations::playbook_runtime::tests::{
            HEAD_A, import_pull_request_task, pipeline_runtime,
        };
        let (mut runtime, root, project_id) = pipeline_runtime();
        import_pull_request_task(&mut runtime, &root, &project_id, Some(HEAD_A));
        assert!(runtime.playbook_automation_covers_task(&project_id, "task-1"));
        assert!(!runtime.playbook_task_left_out(&project_id, "task-1"));
        let mut tasks = runtime
            .admit_due_playbook_steps(NOW)
            .iter()
            .map(claimed_task)
            .collect::<Vec<_>>();
        tasks.sort();
        assert_eq!(tasks, vec!["pr-task", "task-1", "task-2"]);
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_step_waits_for_the_next_day_its_window_opens_on() {
        let (mut runtime, _root, project_id) = pipeline_runtime();
        let mut playbook = runtime
            .store
            .playbook_for_project(&project_id)
            .unwrap()
            .clone();
        let routine_id = playbook.milestones[0].routine_id.clone();
        // NOW is Thursday 00:16 UTC; a Monday-only 09:00-17:00 window opens
        // four days and nine hours later.
        playbook.active_hours = Some(PlaybookActiveHours {
            start_minute: 9 * 60,
            end_minute: 17 * 60,
            time_zone: "UTC".into(),
            weekdays: Some(vec![PlaybookWeekday::Monday]),
        });
        let revision = runtime.state_revision();
        runtime
            .store
            .set_playbook_configuration(&runtime.write_authority, playbook, revision)
            .unwrap();
        assert_eq!(
            runtime.step_closed_until(&project_id, &routine_id, NOW),
            Some(4 * 24 * 60 * 60_000 + NINE_UTC)
        );
        assert!(!claims(&mut runtime, &project_id, "weekend"));
    }

    #[test]
    fn scheduled_routines_follow_the_playbook_hours_unless_run_now() {
        let (mut runtime, _root, project_id) = pipeline_runtime();
        let mut playbook = runtime
            .store
            .playbook_for_project(&project_id)
            .unwrap()
            .clone();
        let step_id = playbook.milestones[0].routine_id.clone();
        let mut scheduled = runtime
            .store
            .tracker_configurations()
            .iter()
            .find(|routine| routine.id == step_id)
            .unwrap()
            .clone();
        scheduled.id = "slack-watch".into();
        scheduled.trigger_mode = termloop_domain::RoutineTriggerMode::Schedule;
        scheduled.schedule_interval_seconds = 900;
        scheduled.updated_at_epoch_ms = 0;
        let revision = runtime.state_revision();
        runtime
            .store
            .set_tracker_configuration(&runtime.write_authority, scheduled, revision)
            .unwrap();
        // NOW is Thursday 00:16 UTC. Weekday office hours are shut until
        // 09:00; a step's own window would never apply to the Routine.
        playbook.active_hours = Some(PlaybookActiveHours {
            start_minute: 9 * 60,
            end_minute: 17 * 60,
            time_zone: "UTC".into(),
            weekdays: Some(PlaybookWeekday::ALL[..5].to_vec()),
        });
        let revision = runtime.state_revision();
        runtime
            .store
            .set_playbook_configuration(&runtime.write_authority, playbook, revision)
            .unwrap();

        let idle = runtime
            .claim_next_steward_routine(&project_id, "steward-session", "shut".into(), NOW)
            .unwrap();
        assert!(idle.capability.is_none());
        assert_eq!(idle.result["nextWakeAtEpochMs"], NINE_UTC);
        assert!(runtime.admit_due_steward_wakes(NOW).is_empty());
        assert!(
            runtime
                .next_tracker_schedule_epoch_ms_at(NOW)
                .is_some_and(|next| next > NOW)
        );

        // The user's "Run now" starts it anyway, once.
        runtime.run_routine_now("slack-watch", NOW).unwrap();
        let claimed = runtime
            .claim_next_steward_routine(&project_id, "steward-session", "now".into(), NOW)
            .unwrap();
        assert_eq!(claimed.capability.unwrap().tracker_id, "slack-watch");
        assert!(
            !runtime
                .tracker_runtime
                .scheduled_run_now
                .contains("slack-watch")
        );

        // Inside the hours it is claimed at its due time as before.
        let open_at = NINE_UTC + 60_000;
        assert!(
            runtime
                .scheduled_routines_closed_until(&project_id, open_at)
                .is_none()
        );
    }

    #[test]
    fn a_step_outside_its_hours_waits_for_its_window_to_open() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        let routine_id = runtime
            .store
            .playbook_for_project(&project_id)
            .unwrap()
            .milestones[0]
            .routine_id
            .clone();
        // Office hours 09:00-17:00 UTC: closed at 00:16, opening at 09:00.
        set_hours(&mut runtime, &project_id, Some((9 * 60, 17 * 60)), None);
        assert_eq!(
            runtime.step_closed_until(&project_id, &routine_id, NOW),
            Some(NINE_UTC)
        );
        assert!(!claims(&mut runtime, &project_id, "closed"));

        // The step's own window replaces the Playbook's: open across midnight.
        set_hours(
            &mut runtime,
            &project_id,
            Some((9 * 60, 17 * 60)),
            Some((22 * 60, 6 * 60)),
        );
        assert_eq!(
            runtime.step_closed_until(&project_id, &routine_id, NOW),
            None
        );
        assert!(claims(&mut runtime, &project_id, "open"));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn run_now_checks_a_step_outside_its_hours() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        let routine_id = runtime
            .store
            .playbook_for_project(&project_id)
            .unwrap()
            .milestones[0]
            .routine_id
            .clone();
        set_hours(&mut runtime, &project_id, None, Some((9 * 60, 17 * 60)));
        assert!(!claims(&mut runtime, &project_id, "closed"));
        // Already due, so the request reports no newly scheduled run.
        runtime.run_routine_now(&routine_id, NOW).unwrap();
        assert!(claims(&mut runtime, &project_id, "run-now"));
        std::fs::remove_dir_all(root).ok();
    }
}
