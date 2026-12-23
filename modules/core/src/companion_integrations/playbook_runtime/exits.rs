//! Walking a Task along the yes and no exits of its steps.
//!
//! A pass is a yes. A no is a `blocked` answer somebody actually gave: an
//! evaluator that never answered, one that could not inspect its source, and a
//! reached send-back limit are blocked too, but none of them answers the
//! question, so the Task stays. An answer about a commit the pull request has
//! left takes no exit either.
//!
//! The step's fixer acts on a no first. The exit is taken once the fixer has
//! no turn left at this commit, either when the no is recorded or when a run
//! ends without a push.

use serde_json::{Value, json};
use termloop_domain::{
    PlaybookConfiguration, PlaybookExitTaken, PlaybookLine, PlaybookPosition, PlaybookRouteMove,
    PlaybookStepAnswer, PlaybookStepProgress, PlaybookStepVerdict, PlaybookTaskRoute,
    PlaybookWaitingOnKind, playbook_has_exits, watch_reasons_text,
};

use super::PipelineStanding;
use crate::{CoreError, CoreRuntime};

impl CoreRuntime {
    /// The path of this Task in `line`, when the line has exits or the Task
    /// already keeps one. A Task that answered nothing since the line got
    /// exits has walked in order.
    pub(crate) fn walking_route(
        &self,
        playbook: &PlaybookConfiguration,
        line: &PlaybookLine,
        task_id: &str,
        position: PlaybookPosition,
    ) -> Option<PlaybookTaskRoute> {
        if let Some(route) = self
            .store
            .playbook_line_route(task_id, line.key(&playbook.milestones))
        {
            return Some(route.clone());
        }
        playbook_has_exits(line.steps(&playbook.milestones)).then(|| {
            let passed = match position {
                PlaybookPosition::At(index) => index - line.start,
                PlaybookPosition::Done | PlaybookPosition::Stopped => line.end - line.start,
            };
            line.route_in_order(task_id, &playbook.milestones, passed)
        })
    }

    /// Which step `answer`, about to be stored for the one its Task stands
    /// at, answers, and how. `None` when it answers nothing, or when a no is
    /// not final yet: `for_fixer` says that one asks the step's fixer first.
    pub(crate) fn given_answer(
        &self,
        project_id: &str,
        answer: &PlaybookStepProgress,
        for_fixer: bool,
        now_epoch_ms: u64,
    ) -> Option<(usize, PlaybookStepAnswer)> {
        let playbook = self.store.playbook_for_project(project_id)?;
        let standing = self.task_line_of_step(&answer.task_id, &answer.milestone_id)?;
        let PlaybookPosition::At(index) = standing.position else {
            return None;
        };
        if playbook.milestones[index].id != answer.milestone_id
            || standing.progress != super::LineProgress::Started
        {
            return None;
        }
        let reviewed = answer.reviewed_head_oid.as_deref();
        // What is on a branch does not change with the pull request.
        if let (Some(reviewed), Some(current)) =
            (reviewed, self.pull_request_task_head_oid(&answer.task_id))
            && reviewed != current
            && !standing.line.starts_on_branch
        {
            return None;
        }
        match answer.verdict {
            PlaybookStepVerdict::Passed => Some((index, PlaybookStepAnswer::Yes)),
            PlaybookStepVerdict::Waiting => None,
            PlaybookStepVerdict::Blocked => {
                let uninspected = answer
                    .waiting_on
                    .as_ref()
                    .is_some_and(|waiting_on| waiting_on.kind == PlaybookWaitingOnKind::Connector);
                let fixer_first = for_fixer
                    && reviewed.is_some_and(|head| {
                        self.fixer_has_a_turn(
                            project_id,
                            &answer.task_id,
                            &answer.milestone_id,
                            head,
                            now_epoch_ms,
                        )
                    });
                (!uninspected && !fixer_first).then_some((index, PlaybookStepAnswer::No))
            }
        }
    }

    /// The exit `answer`, about to be stored for the step its Task stands at,
    /// takes. `for_fixer` says that a no asks the step's fixer first.
    pub(crate) fn planned_exit(
        &self,
        project_id: &str,
        answer: &PlaybookStepProgress,
        for_fixer: bool,
        now_epoch_ms: u64,
    ) -> Option<PlaybookRouteMove> {
        let (index, reply) = self.given_answer(project_id, answer, for_fixer, now_epoch_ms)?;
        let playbook = self.store.playbook_for_project(project_id)?;
        let line = playbook.line_of(&answer.milestone_id)?;
        let route = self.walking_route(
            playbook,
            &line,
            &answer.task_id,
            PlaybookPosition::At(index),
        )?;
        route.leave(
            line.steps(&playbook.milestones),
            index - line.start,
            reply,
            &answer.evidence,
            playbook.step_entries_max(),
            now_epoch_ms,
        )
    }

    /// The step a Task arrived at when it left `left_milestone_id` is asked at
    /// once. Requests held for the line's steps go.
    pub(crate) fn ask_step_after_exit(
        &mut self,
        task_id: &str,
        left_milestone_id: &str,
        now_epoch_ms: u64,
    ) {
        let Some(standing) = self.task_line_of_step(task_id, left_milestone_id) else {
            return;
        };
        let line = standing.line;
        let routine_id = self
            .step_at(&standing)
            .map(|milestone| milestone.routine_id.clone());
        let playbook = self
            .store
            .playbook_for_project(&standing.task.project_id)
            .expect("the standing's Playbook exists");
        self.pending_playbook_steward_requests.release_steps(
            task_id,
            line.steps(&playbook.milestones),
            None,
        );
        if let Some(routine_id) = routine_id {
            self.tracker_runtime
                .schedule_tracker_now(&routine_id, now_epoch_ms);
        }
    }

    /// Lets the no of a step whose fixer just ended without a push count: its
    /// exit is taken and its actions are asked for. The step's stored answer
    /// still stands, so nobody is asked again first.
    pub(crate) fn settle_no_after_fixer(
        &mut self,
        project_id: &str,
        task_id: &str,
        milestone_id: &str,
        now_epoch_ms: u64,
    ) -> Result<(), CoreError> {
        // Only a no somebody gave, and that nothing replaced since.
        if !self
            .playbook_evaluation
            .noes_for_fixer
            .remove(&(task_id.to_owned(), milestone_id.to_owned()))
        {
            return Ok(());
        }
        let Some((_, answers)) = self.task_playbook_position(task_id) else {
            return Ok(());
        };
        let Some(answer) = answers.iter().find(|answer| {
            answer.milestone_id == milestone_id && answer.verdict == PlaybookStepVerdict::Blocked
                // A block that outlived its commit names none any more.
                && answer.reviewed_head_oid.is_some()
        }) else {
            return Ok(());
        };
        let route_move = self.planned_exit(project_id, answer, true, now_epoch_ms);
        let actions = self.planned_actions(project_id, answer, true, now_epoch_ms);
        let takes_exit = route_move.is_some();
        if !takes_exit && actions.is_empty() {
            return Ok(());
        }
        let routine_id = answer.routine_id.clone();
        self.store
            .settle_playbook_answer(
                &self.write_authority,
                project_id,
                task_id,
                answers,
                route_move,
                actions,
                self.store.revision(),
            )
            .map_err(crate::store_error)?;
        if !takes_exit {
            return Ok(());
        }
        self.tracker_runtime
            .cancel_step_task_check(&routine_id, task_id);
        self.ask_step_after_exit(task_id, milestone_id, now_epoch_ms);
        Ok(())
    }

    /// The paths this save changes, and the answers of steps it moves a Task
    /// to, which are judged again. A path is followed in the lines both
    /// Playbooks have; when the save makes the branches independent, or stops
    /// that, it is cut into the new lines first or joined into the one chain.
    pub(crate) fn routes_after_update(
        &self,
        current: &PlaybookConfiguration,
        next: &PlaybookConfiguration,
    ) -> (Vec<PlaybookTaskRoute>, Vec<(String, String)>) {
        let joins = current.independent_lines.is_some() && next.independent_lines.is_none();
        let splits = current.independent_lines.is_none() && next.independent_lines.is_some();
        let one_chain = PlaybookConfiguration {
            independent_lines: None,
            ..current.clone()
        };
        let joined = if joins {
            self.routes_without_lines(current)
        } else {
            Vec::new()
        };
        let current = if joins { &one_chain } else { current };
        let stored = if joins {
            &joined
        } else {
            self.store.playbook_task_routes()
        };
        // While a chain is cut, it is followed through the save as one first.
        let next_one_chain = PlaybookConfiguration {
            independent_lines: None,
            ..next.clone()
        };
        let next_walked = if splits { &next_one_chain } else { next };
        let mut routes = Vec::new();
        let mut reopened = Vec::new();
        for task in self
            .store
            .tasks()
            .iter()
            .filter(|task| task.project_id == current.project_id)
        {
            let answers = self
                .store
                .playbook_step_progress()
                .iter()
                .filter(|answer| answer.task_id == task.id)
                .collect::<Vec<_>>();
            for line in current.lines() {
                let key = line.key(&current.milestones);
                let Some(route) = stored
                    .iter()
                    .find(|route| route.task_id == task.id && route.line_start.as_deref() == key)
                else {
                    continue;
                };
                let Some(next_line) = next_walked
                    .lines()
                    .into_iter()
                    .find(|next| next.key(&next_walked.milestones) == key)
                else {
                    continue;
                };
                let before = line.steps(&current.milestones);
                let after = next_line.steps(&next_walked.milestones);
                let position =
                    termloop_domain::playbook_task_position(before, &answers, Some(route));
                let moved = route.after_update(before, after, position);
                if moved == *route && !joins && !splits {
                    continue;
                }
                if let (PlaybookPosition::At(from), PlaybookPosition::At(to)) = (
                    position,
                    termloop_domain::playbook_task_position(after, &answers, Some(&moved)),
                ) && before[from].id != after[to].id
                {
                    reopened.push((task.id.clone(), after[to].id.clone()));
                }
                routes.push(moved);
            }
        }
        if splits {
            routes = self.routes_with_lines(next, routes);
        }
        (routes, reopened)
    }

    /// Adds `stoppedTasks` and `taskRoutes` to the runtime view, each only
    /// when it has a row, so a Playbook without exits reads as before.
    pub(super) fn project_routes(&self, standings: &[PipelineStanding<'_>], view: &mut Value) {
        let mut stopped = Vec::new();
        let mut routes = Vec::new();
        for standing in standings {
            let task = standing.task;
            let Some(route) = standing.route else {
                continue;
            };
            if let (Some(exit), Some(evidence)) = (&route.last_exit, &route.stopped_on) {
                let mut row = json!({
                    "taskId": task.id,
                    "milestoneId": exit.milestone_id,
                    "milestoneTitle": exit.milestone_title,
                    "reason": exit.stop_reason,
                    "evidence": evidence,
                    "stoppedAtEpochMs": exit.taken_at_epoch_ms,
                });
                if let (Some(id), Some(title)) = (&exit.to_milestone_id, &exit.to_milestone_title) {
                    row["limitedMilestoneId"] = json!(id);
                    row["limitedMilestoneTitle"] = json!(title);
                }
                stopped.push(row);
            }
            let mut row = json!({
                "taskId": task.id,
                "path": route.path.iter().map(|step| &step.milestone_id).collect::<Vec<_>>(),
                "stepEntries": route.entries,
            });
            if let Some(exit) = &route.last_exit {
                row["lastExit"] = json!(exit);
            }
            routes.push(row);
        }
        if !stopped.is_empty() {
            view["stoppedTasks"] = json!(stopped);
        }
        if !routes.is_empty() {
            view["taskRoutes"] = json!(routes);
        }
    }
}

/// One line for the Routine's report.
pub(crate) fn exit_line(exit: &PlaybookExitTaken) -> String {
    let answer = match exit.answer {
        PlaybookStepAnswer::Yes => "yes",
        PlaybookStepAnswer::No => "no",
    };
    let because = if exit.watch_reasons.is_empty() {
        format!("because “{}” answered {answer}", exit.milestone_title)
    } else {
        format!("because {}", watch_reasons_text(&exit.watch_reasons))
    };
    match (&exit.to_milestone_title, exit.stop_reason.is_some()) {
        (Some(title), true) => {
            format!("Stopped {because} and “{title}” was entered too often: needs a person.")
        }
        (None, true) => format!("Stopped {because}: needs a person."),
        (Some(title), false) => format!("Moved to “{title}” {because}."),
        (None, false) => format!("Done {because}."),
    }
}

#[cfg(test)]
pub(crate) mod tests;
