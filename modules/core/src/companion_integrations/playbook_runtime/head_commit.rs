//! Verdicts bound to the pull request head commit they were given.
//!
//! This follows the pull request keying of `restart_on_new_pull_request`: an
//! answer records what it was about (there the pull request number, here the
//! head commit an evaluator checked), and once the pull request moves past
//! it, the answer stops counting and the step is asked again. Position stays
//! derived from the answers, so turning a stale pass back into a wait is all
//! it takes for the Task to stand at that step again.
//!
//! Only an answer that recorded a head is ever released, and the released
//! answer records none, so each head change asks a step again at most once.
//! An unknown current head, from old state or a provider that omitted it,
//! releases nothing.

use termloop_domain::{
    PlaybookConfiguration, PlaybookDeterministicCheckKind, PlaybookLine, PlaybookPosition,
    PlaybookStepProgress, PlaybookStepVerdict,
};

use crate::runtime::pull_request_task::short_commit_oid;
use crate::{CoreError, CoreRuntime};

impl CoreRuntime {
    /// Releases every answer of these Tasks that an evaluator gave for a
    /// pull request head other than the one their pull request has now. A
    /// released pass becomes a wait due at once; a released wait or block
    /// comes due at once. A Task that moved back to a released step has any
    /// check of the step it stood at cancelled.
    pub(crate) fn release_superseded_head_verdicts(
        &mut self,
        task_ids: &[String],
        now_epoch_ms: u64,
    ) -> Result<(), CoreError> {
        for task_id in task_ids {
            self.release_task_superseded_head_verdicts(task_id, now_epoch_ms)?;
        }
        Ok(())
    }

    fn release_task_superseded_head_verdicts(
        &mut self,
        task_id: &str,
        now_epoch_ms: u64,
    ) -> Result<(), CoreError> {
        let Some(current) = self.pull_request_task_head_oid(task_id).map(str::to_owned) else {
            return Ok(());
        };
        let Some(task) = self.store.tasks().iter().find(|task| task.id == task_id) else {
            return Ok(());
        };
        let project_id = task.project_id.clone();
        let Some(playbook) = self.store.playbook_for_project(&project_id).cloned() else {
            return Ok(());
        };
        // A commit concerns the line of the pull request, while it is open.
        let Some(standing) = self
            .task_line_standings(task_id)
            .into_iter()
            .find(|standing| !standing.line.starts_on_branch && standing.open)
        else {
            return Ok(());
        };
        let (line, previous_position) = (standing.line, standing.position);
        // A person decides about a stopped Task, whatever is pushed meanwhile.
        if previous_position == PlaybookPosition::Stopped {
            return Ok(());
        }
        let answers = standing.answers.into_iter().cloned().collect::<Vec<_>>();
        // An answer the Task left a step with, yes or no, held for its commit
        // only. One of a step its path no longer goes through is dropped.
        let route = self.store.playbook_task_route(task_id).cloned();
        let left = |milestone_id: &str| {
            route.as_ref().is_some_and(|route| {
                route
                    .path
                    .iter()
                    .any(|step| step.milestone_id == milestone_id && step.left_on.is_some())
            })
        };
        let superseded = |answer: &PlaybookStepProgress| {
            answer
                .reviewed_head_oid
                .as_deref()
                .is_some_and(|reviewed| reviewed != current)
                && !line.leaves_out(&playbook.milestones, &answer.milestone_id)
        };
        let off_path = |answer: &PlaybookStepProgress| {
            route.as_ref().is_some_and(|route| {
                !route
                    .path
                    .iter()
                    .any(|step| step.milestone_id == answer.milestone_id)
            })
        };
        if answers
            .iter()
            .any(|answer| superseded(answer) && off_path(answer))
        {
            let kept = answers
                .iter()
                .filter(|answer| !(superseded(answer) && off_path(answer)))
                .map(|answer| {
                    if superseded(answer) {
                        let left = left(&answer.milestone_id);
                        released_answer(answer.clone(), &current, left, now_epoch_ms)
                    } else {
                        answer.clone()
                    }
                })
                .collect::<Vec<_>>();
            let revision = self.store.revision();
            self.store
                .replace_task_playbook_progress(
                    &self.write_authority,
                    &project_id,
                    task_id,
                    kept,
                    revision,
                )
                .map_err(crate::store_error)?;
            self.follow_released_position(
                &playbook,
                &line,
                task_id,
                previous_position,
                now_epoch_ms,
            );
            return Ok(());
        }
        let released = answers
            .into_iter()
            .filter(|answer| {
                superseded(answer)
                    && playbook.milestones.iter().any(|milestone| {
                        milestone.id == answer.milestone_id
                            && milestone.routine_id == answer.routine_id
                    })
            })
            .map(|answer| {
                let left = left(&answer.milestone_id);
                released_answer(answer, &current, left, now_epoch_ms)
            })
            .collect::<Vec<_>>();
        if released.is_empty() {
            return Ok(());
        }
        let revision = self.store.revision();
        self.store
            .record_playbook_step_progress(&self.write_authority, &project_id, released, revision)
            .map_err(crate::store_error)?;
        self.follow_released_position(&playbook, &line, task_id, previous_position, now_epoch_ms);
        Ok(())
    }

    /// Asks every step again that passed because the change was on `branch`.
    /// A person's own decision stands.
    pub(crate) fn reopen_reached_branch(
        &mut self,
        task_id: &str,
        branch: &str,
        evidence: String,
        now_epoch_ms: u64,
    ) -> Result<(), CoreError> {
        let Some(project_id) = self
            .store
            .tasks()
            .iter()
            .find(|task| task.id == task_id)
            .map(|task| task.project_id.clone())
        else {
            return Ok(());
        };
        let Some(playbook) = self.store.playbook_for_project(&project_id).cloned() else {
            return Ok(());
        };
        for line in playbook.lines() {
            self.reopen_reached_branch_in(
                &playbook,
                &line,
                task_id,
                branch,
                &evidence,
                now_epoch_ms,
            )?;
        }
        Ok(())
    }

    fn reopen_reached_branch_in(
        &mut self,
        playbook: &PlaybookConfiguration,
        line: &PlaybookLine,
        task_id: &str,
        branch: &str,
        evidence: &str,
        now_epoch_ms: u64,
    ) -> Result<(), CoreError> {
        let Some(standing) = self
            .task_line_standings(task_id)
            .into_iter()
            .find(|standing| standing.line == *line)
        else {
            return Ok(());
        };
        let previous_position = standing.position;
        if previous_position == PlaybookPosition::Stopped {
            return Ok(());
        }
        let reopened = standing
            .answers
            .into_iter()
            .filter(|answer| {
                !line.leaves_out(&playbook.milestones, &answer.milestone_id)
                    && answer.verdict == PlaybookStepVerdict::Passed
                    && answer.hand_decision.is_none()
                    && playbook.milestones.iter().any(|milestone| {
                        milestone.id == answer.milestone_id
                            && milestone.routine_id == answer.routine_id
                            && milestone.deterministic_check.as_ref().is_some_and(|check| {
                                check.kind == PlaybookDeterministicCheckKind::ChangeReachedBranch
                                    && check.base_branch.as_deref() == Some(branch)
                            })
                    })
            })
            .map(|answer| waiting_again(answer.clone(), evidence.to_owned(), now_epoch_ms))
            .collect::<Vec<_>>();
        if reopened.is_empty() {
            return Ok(());
        }
        let revision = self.store.revision();
        self.store
            .record_playbook_step_progress(
                &self.write_authority,
                &playbook.project_id,
                reopened,
                revision,
            )
            .map_err(crate::store_error)?;
        self.follow_released_position(playbook, line, task_id, previous_position, now_epoch_ms);
        Ok(())
    }

    /// Asks the step the released answers left the Task at, and gives up a
    /// check of the one it stood at before.
    fn follow_released_position(
        &mut self,
        playbook: &PlaybookConfiguration,
        line: &PlaybookLine,
        task_id: &str,
        previous_position: PlaybookPosition,
        now_epoch_ms: u64,
    ) {
        let standings = self.task_line_standings(task_id);
        let Some(standing) = standings.iter().find(|standing| standing.line == *line) else {
            return;
        };
        let (position, asks, open) = (standing.position, standing.asks, standing.open);
        if let PlaybookPosition::At(index) = previous_position
            && (position != previous_position || !open)
        {
            self.tracker_runtime
                .cancel_step_task_check(&playbook.milestones[index].routine_id, task_id);
        }
        if let PlaybookPosition::At(index) = position
            && asks
        {
            self.tracker_runtime
                .schedule_tracker_now(&playbook.milestones[index].routine_id, now_epoch_ms);
        }
    }
}

/// `left` marks an answer the Task left its step with: like a pass, a no then
/// has to be given again for the new commit.
fn released_answer(
    mut answer: PlaybookStepProgress,
    current: &str,
    left: bool,
    now_epoch_ms: u64,
) -> PlaybookStepProgress {
    let reviewed = answer.reviewed_head_oid.take().unwrap_or_default();
    answer.backoff_delay_ms = None;
    if left || answer.verdict == PlaybookStepVerdict::Passed {
        let said = if answer.verdict == PlaybookStepVerdict::Passed {
            "Passed"
        } else {
            "Answered no"
        };
        let evidence = format!(
            "{said} at {}; the pull request head is now {}, so this step is checked again.",
            short_commit_oid(&reviewed),
            short_commit_oid(current),
        );
        answer = waiting_again(answer, evidence, now_epoch_ms);
    } else {
        answer.next_attempt_at_epoch_ms = Some(
            answer
                .next_attempt_at_epoch_ms
                .map_or(now_epoch_ms, |next| next.min(now_epoch_ms)),
        );
    }
    answer
}

fn waiting_again(
    mut answer: PlaybookStepProgress,
    evidence: String,
    now_epoch_ms: u64,
) -> PlaybookStepProgress {
    answer.verdict = PlaybookStepVerdict::Waiting;
    answer.evidence = evidence;
    answer.decided_at_epoch_ms = now_epoch_ms;
    answer.next_attempt_at_epoch_ms = Some(now_epoch_ms);
    answer.backoff_delay_ms = None;
    answer.due_at_epoch_ms = None;
    answer.waiting_on = None;
    answer.waiting_since_epoch_ms = Some(now_epoch_ms);
    answer.on_enter_sent_at_epoch_ms = None;
    // Whoever passed it vouched for what was there then.
    answer.hand_decision = None;
    answer.reading_only = false;
    answer
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use termloop_domain::{PlaybookPosition, PlaybookStepProgress, PlaybookStepVerdict};

    use super::super::StewardStepVerdict;
    use super::super::tests::{
        HEAD_A, HEAD_B, import_pull_request_task, pipeline_runtime_with_steward,
        refresh_pull_request_seven,
    };
    use crate::CoreRuntime;

    const NOW: u64 = 1_000_000;

    fn link_head(runtime: &CoreRuntime) -> Option<String> {
        runtime
            .store
            .issue_links()
            .iter()
            .find(|link| link.task_id == "pr-task")
            .unwrap()
            .head_oid
            .clone()
    }

    fn first_step(runtime: &CoreRuntime) -> PlaybookStepProgress {
        runtime
            .store
            .playbook_step_progress()
            .iter()
            .find(|answer| answer.task_id == "pr-task" && answer.milestone_id == "pr-open")
            .unwrap()
            .clone()
    }

    fn position(runtime: &CoreRuntime) -> PlaybookPosition {
        runtime.task_playbook_position("pr-task").unwrap().0
    }

    /// Claims the PR Task's current step and records `verdict` for it.
    fn answer(runtime: &mut CoreRuntime, project_id: &str, verdict: PlaybookStepVerdict, at: u64) {
        let claim = runtime
            .claim_next_playbook_step_or_idle(project_id, format!("check-{at}"), at)
            .unwrap();
        let capability = claim.capability.expect("the pull-request Task is due");
        runtime
            .report_steward_step_verdicts(
                &capability,
                vec![StewardStepVerdict {
                    task_id: "pr-task".into(),
                    verdict,
                    evidence: "Checked the pull request.".into(),
                    due_in_seconds: None,
                    waiting_on: None,
                }],
                format!("report-{at}"),
                at + 1,
            )
            .unwrap();
    }

    #[test]
    fn the_head_commit_is_stored_on_import_and_follows_every_refresh() {
        let (mut runtime, root, project_id) = pipeline_runtime_with_steward(false);
        import_pull_request_task(&mut runtime, &root, &project_id, Some(HEAD_A));
        assert_eq!(link_head(&runtime).as_deref(), Some(HEAD_A));
        // A new commit with no other change is still observed.
        refresh_pull_request_seven(&mut runtime, &root, Some(HEAD_B), 1_007, 40);
        assert_eq!(link_head(&runtime).as_deref(), Some(HEAD_B));
        // A provider that omits the head leaves it unknown, not stale.
        refresh_pull_request_seven(&mut runtime, &root, None, 1_008, 50);
        assert_eq!(link_head(&runtime), None);
        // It survives a restart.
        refresh_pull_request_seven(&mut runtime, &root, Some(HEAD_A), 1_009, 60);
        drop(runtime);
        let reopened = CoreRuntime::open(
            root.join("state.json"),
            termloop_terminal::TerminalService::default(),
            1,
        )
        .unwrap();
        assert_eq!(link_head(&reopened).as_deref(), Some(HEAD_A));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_pass_stops_counting_once_the_pull_request_head_moves() {
        let (mut runtime, root, project_id) = pipeline_runtime_with_steward(false);
        import_pull_request_task(&mut runtime, &root, &project_id, Some(HEAD_A));
        answer(&mut runtime, &project_id, PlaybookStepVerdict::Passed, NOW);
        let passed = first_step(&runtime);
        assert_eq!(passed.verdict, PlaybookStepVerdict::Passed);
        assert_eq!(passed.reviewed_head_oid.as_deref(), Some(HEAD_A));
        assert_eq!(position(&runtime), PlaybookPosition::At(1));
        let view = runtime
            .playbook_runtime(json!({"projectId": project_id}))
            .unwrap();
        let row = view["steps"][0]["progress"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["taskId"] == "pr-task")
            .unwrap()
            .clone();
        assert_eq!(row["reviewedHeadOid"], HEAD_A);

        // The same head, or an unknown one, keeps the pass.
        refresh_pull_request_seven(&mut runtime, &root, Some(HEAD_A), 2_000, NOW + 10);
        refresh_pull_request_seven(&mut runtime, &root, None, 2_001, NOW + 20);
        assert_eq!(first_step(&runtime), passed);
        refresh_pull_request_seven(&mut runtime, &root, Some(HEAD_A), 2_002, NOW + 30);
        assert_eq!(first_step(&runtime), passed);
        assert_eq!(position(&runtime), PlaybookPosition::At(1));

        // A new head commit: the step is checked again, at once.
        let at = NOW + 40;
        refresh_pull_request_seven(&mut runtime, &root, Some(HEAD_B), 2_003, at);
        let released = first_step(&runtime);
        assert_eq!(released.verdict, PlaybookStepVerdict::Waiting);
        assert_eq!(released.next_attempt_at_epoch_ms, Some(at));
        assert_eq!(released.reviewed_head_oid, None);
        assert!(released.evidence.contains("aaaaaaa"));
        assert!(released.evidence.contains("bbbbbbb"));
        assert_eq!(position(&runtime), PlaybookPosition::At(0));
        let view = runtime
            .playbook_runtime(json!({"projectId": project_id}))
            .unwrap();
        assert!(
            view["steps"][0]["waitingTaskIds"]
                .as_array()
                .unwrap()
                .contains(&json!("pr-task"))
        );
        let row = &view["steps"][0]["progress"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["taskId"] == "pr-task")
            .unwrap()
            .clone();
        assert!(row.get("reviewedHeadOid").is_none());

        // Refreshing the same new head again changes nothing more.
        let revision = runtime.state_revision();
        refresh_pull_request_seven(&mut runtime, &root, Some(HEAD_B), 2_003, at + 10);
        assert_eq!(runtime.state_revision(), revision);
        assert_eq!(first_step(&runtime), released);

        // Checked again, the step records the new head.
        answer(
            &mut runtime,
            &project_id,
            PlaybookStepVerdict::Passed,
            at + 20,
        );
        assert_eq!(
            first_step(&runtime).reviewed_head_oid.as_deref(),
            Some(HEAD_B)
        );
        assert_eq!(position(&runtime), PlaybookPosition::At(1));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_verdict_given_for_a_head_already_replaced_is_asked_again() {
        let (mut runtime, root, project_id) = pipeline_runtime_with_steward(false);
        import_pull_request_task(&mut runtime, &root, &project_id, Some(HEAD_A));
        let claim = runtime
            .claim_next_playbook_step_or_idle(&project_id, "in-flight".into(), NOW)
            .unwrap();
        let capability = claim.capability.unwrap();
        assert_eq!(
            runtime.claimed_step_head_oid(&capability).as_deref(),
            Some(HEAD_A)
        );
        // The pull request moves on while the evaluator is still checking.
        refresh_pull_request_seven(&mut runtime, &root, Some(HEAD_B), 2_000, NOW + 1);
        runtime
            .report_steward_step_verdicts(
                &capability,
                vec![StewardStepVerdict {
                    task_id: "pr-task".into(),
                    verdict: PlaybookStepVerdict::Passed,
                    evidence: "Approved.".into(),
                    due_in_seconds: None,
                    waiting_on: None,
                }],
                "late".into(),
                NOW + 2,
            )
            .unwrap();
        assert_eq!(first_step(&runtime).verdict, PlaybookStepVerdict::Waiting);
        assert_eq!(position(&runtime), PlaybookPosition::At(0));
        // The next claim checks the new head.
        let claim = runtime
            .claim_next_playbook_step_or_idle(&project_id, "again".into(), NOW + 3)
            .unwrap();
        assert_eq!(
            runtime
                .claimed_step_head_oid(&claim.capability.unwrap())
                .as_deref(),
            Some(HEAD_B)
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn an_unpassed_answer_for_an_old_head_comes_due_at_once_but_only_once() {
        let (mut runtime, root, project_id) = pipeline_runtime_with_steward(false);
        import_pull_request_task(&mut runtime, &root, &project_id, Some(HEAD_A));
        answer(&mut runtime, &project_id, PlaybookStepVerdict::Waiting, NOW);
        let waiting = first_step(&runtime);
        assert!(waiting.next_attempt_at_epoch_ms.unwrap() > NOW + 60_000);
        assert_eq!(waiting.reviewed_head_oid.as_deref(), Some(HEAD_A));
        let at = NOW + 100;
        refresh_pull_request_seven(&mut runtime, &root, Some(HEAD_B), 2_000, at);
        let released = first_step(&runtime);
        assert_eq!(released.verdict, PlaybookStepVerdict::Waiting);
        assert_eq!(released.evidence, waiting.evidence);
        assert_eq!(released.next_attempt_at_epoch_ms, Some(at));
        assert_eq!(released.reviewed_head_oid, None);
        // A later refresh of the same head does not keep pulling it forward.
        refresh_pull_request_seven(&mut runtime, &root, Some(HEAD_B), 2_000, at + 50);
        assert_eq!(first_step(&runtime), released);
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_deterministic_or_desktop_answer_records_no_head() {
        let (mut runtime, root, project_id) = super::super::tests::pipeline_runtime();
        import_pull_request_task(&mut runtime, &root, &project_id, Some(HEAD_A));
        // A desktop Task answered by the same Steward-era path has no head.
        let revision = runtime.state_revision();
        runtime
            .set_task_playbook_position(&project_id, "pr-task", 2, 1, revision, NOW)
            .unwrap();
        let claim = runtime
            .claim_next_playbook_step_or_idle(&project_id, "desktop".into(), NOW)
            .unwrap();
        let capability = claim.capability.unwrap();
        let task_id = claim.result["step"]["tasks"][0]["taskId"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_ne!(task_id, "pr-task");
        assert_eq!(runtime.claimed_step_head_oid(&capability), None);
        runtime
            .report_steward_step_verdicts(
                &capability,
                vec![StewardStepVerdict {
                    task_id: task_id.clone(),
                    verdict: PlaybookStepVerdict::Passed,
                    evidence: "Done.".into(),
                    due_in_seconds: None,
                    waiting_on: None,
                }],
                "desktop".into(),
                NOW + 1,
            )
            .unwrap();
        // Only the person's hand pass of the pull-request Task is bound to
        // its head; the desktop Task's answers record none.
        assert!(
            runtime
                .store
                .playbook_step_progress()
                .iter()
                .filter(|answer| answer.task_id != "pr-task")
                .all(|answer| answer.reviewed_head_oid.is_none())
        );
        std::fs::remove_dir_all(root).ok();
    }
}
