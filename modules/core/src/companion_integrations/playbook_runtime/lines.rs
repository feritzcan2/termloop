//! Where a Task stands in every line of its Playbook.
//!
//! This is the one place that says it, and every caller asks it by line or by
//! step. A Playbook without independent lines has one line, which is always
//! asked; there a Task has the single position it always had.
//!
//! With independent lines, the line of the pull request is asked while the
//! pull request is open: once it merged or closed, its last answer stays as
//! it is. The line of a branch starts when the change is on that branch, as
//! the landings recorded for it say. Until then its steps are not asked,
//! whatever the other lines say, and waiting costs no request and no agent.
//!
//! A change that was on a branch before the line was followed never walks that
//! line, unless it had already passed the step that waits for the branch. Its
//! place is read from the time of the landing, so one that is recorded late
//! still counts as what it is: old.

use termloop_domain::{
    IssueLinkProvider, PlaybookConfiguration, PlaybookDeterministicCheckKind, PlaybookLine,
    PlaybookPosition, PlaybookStepProgress, PlaybookStepVerdict, PlaybookTaskRoute,
    PlaybookWalkedLine, route_without_lines,
};

use super::{PipelineStanding, PlaybookMilestone};
use crate::{CoreError, CoreRuntime};

/// How far one line of a Task is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineProgress {
    /// The change has not reached the branch. The Task stands at the step
    /// that waits for it, and nobody asks it.
    NotStarted,
    Started,
    /// It reached the branch before the line was followed.
    NotFollowed,
}

impl PipelineStanding<'_> {
    /// Whether the Task stands at the step this Routine checks. A Routine
    /// checks one step.
    pub(crate) fn stands_at_routine(
        &self,
        milestones: &[PlaybookMilestone],
        routine_id: &str,
    ) -> bool {
        matches!(self.position, PlaybookPosition::At(index)
            if milestones[index].routine_id == routine_id)
    }

    fn is_reached(&self) -> bool {
        self.progress != LineProgress::NotStarted
    }
}

/// The one position a client without lines is told: the furthest started line
/// that is not over, else the event the Task waits for next, else done.
pub(super) fn single_standing(mut standings: Vec<PipelineStanding<'_>>) -> PipelineStanding<'_> {
    let unfinished = standings.iter().rposition(|standing| {
        standing.progress == LineProgress::Started && standing.position != PlaybookPosition::Done
    });
    if let Some(index) = unfinished {
        return standings.swap_remove(index);
    }
    let next = standings
        .iter()
        .rposition(PipelineStanding::is_reached)
        .map_or(0, |furthest| furthest + 1);
    if next < standings.len() {
        return standings.swap_remove(next);
    }
    let mut last = standings.swap_remove(next - 1);
    last.position = PlaybookPosition::Done;
    last
}

/// Every Task at its one position.
pub(super) fn single_standings<'a>(
    every_line: &[PipelineStanding<'a>],
) -> Vec<PipelineStanding<'a>> {
    every_line
        .chunk_by(|one, other| one.task.id == other.task.id)
        .map(|of_task| single_standing(of_task.to_vec()))
        .collect()
}

/// The line a person's decision is about: the one of the step the change is
/// said to stand at. `passed` counts from the first step of the Playbook and
/// has to stay within that line, and what starts a line of a branch is an
/// event nobody decides.
pub(super) fn moved_line(
    standings: Vec<PipelineStanding<'_>>,
    passed: usize,
) -> Result<PipelineStanding<'_>, CoreError> {
    let refused = |message: &str| Err(CoreError::InvalidParams(message.into()));
    if standings.is_empty() {
        return Err(CoreError::NotFound);
    }
    let standing = single_standing(standings);
    let line = &standing.line;
    if !(line.start..=line.end).contains(&passed) {
        return refused(
            "This workflow's lines are independent: a change can only be moved between the steps of the line it stands in",
        );
    }
    if line.starts_on_branch && passed > line.start {
        if standing.progress == LineProgress::NotFollowed {
            return refused(
                "This change was on that branch before its steps were followed, so it does not walk them",
            );
        }
        if standing.progress == LineProgress::NotStarted
            || standing.position == PlaybookPosition::At(line.start)
        {
            return refused(
                "This line starts when the change reaches its branch, which cannot be decided by hand",
            );
        }
    }
    Ok(standing)
}

impl CoreRuntime {
    /// Where one open Task stands in every line, in the order of the lines.
    pub(crate) fn task_line_standings(&self, task_id: &str) -> Vec<PipelineStanding<'_>> {
        let playbook = self
            .store
            .tasks()
            .iter()
            .find(|task| task.id == task_id)
            .and_then(|task| self.store.playbook_for_project(&task.project_id));
        playbook.map_or_else(Vec::new, |playbook| {
            self.standings_of(playbook, |task| task.id == task_id)
        })
    }

    pub(crate) fn task_has_independent_lines(&self, task_id: &str) -> bool {
        self.store
            .tasks()
            .iter()
            .find(|task| task.id == task_id)
            .and_then(|task| self.store.playbook_for_project(&task.project_id))
            .is_some_and(|playbook| playbook.independent_lines.is_some())
    }

    /// The line `milestone_id` is in, and where the Task stands there.
    pub(crate) fn task_line_of_step(
        &self,
        task_id: &str,
        milestone_id: &str,
    ) -> Option<PipelineStanding<'_>> {
        let task = self.store.tasks().iter().find(|task| task.id == task_id)?;
        let line = self
            .store
            .playbook_for_project(&task.project_id)?
            .line_of(milestone_id)?;
        self.task_line_standings(task_id)
            .into_iter()
            .find(|standing| standing.line == line)
    }

    /// Whether the Task stands at this step and the step is asked.
    pub(crate) fn step_is_asked(&self, task_id: &str, milestone_id: &str) -> bool {
        self.task_line_of_step(task_id, milestone_id)
            .is_some_and(|standing| {
                standing.asks
                    && self
                        .step_at(&standing)
                        .is_some_and(|step| step.id == milestone_id)
            })
    }

    /// The step a standing is at.
    pub(crate) fn step_at(&self, standing: &PipelineStanding<'_>) -> Option<&PlaybookMilestone> {
        let PlaybookPosition::At(index) = standing.position else {
            return None;
        };
        self.store
            .playbook_for_project(&standing.task.project_id)?
            .milestones
            .get(index)
    }

    /// Whether the pull request `task_id` follows merged or closed.
    pub(crate) fn pull_request_is_over(&self, task_id: &str) -> bool {
        self.store.issue_links().iter().any(|link| {
            link.task_id == task_id
                && link.provider == IssueLinkProvider::PullRequest
                && (link.pull_request_closed_unmerged
                    || self
                        .store
                        .task_landings()
                        .iter()
                        .any(|landing| landing.task_id == task_id))
        })
    }

    /// How far `line` is for a Task, and whether its step is asked while the
    /// change's developer is on, which they are since `on_since`. A branch
    /// reached before that is not made up for.
    pub(super) fn line_progress(
        &self,
        playbook: &PlaybookConfiguration,
        line: &PlaybookLine,
        task_id: &str,
        answers: &[&PlaybookStepProgress],
        route: Option<&PlaybookTaskRoute>,
        on_since: Option<u64>,
    ) -> (LineProgress, bool) {
        if playbook.independent_lines.is_none() {
            return (LineProgress::Started, true);
        }
        let Some(since) = playbook.line_followed_since(line) else {
            return (LineProgress::Started, !self.pull_request_is_over(task_id));
        };
        let start = &playbook.milestones[line.start];
        let Some(branch) = start
            .deterministic_check
            .as_ref()
            .and_then(|check| check.base_branch.as_deref())
        else {
            return (LineProgress::NotStarted, false);
        };
        let landing = self
            .store
            .task_landings()
            .iter()
            .find(|landing| landing.task_id == task_id && landing.branch == branch);
        let landed_at = landing.map(|landing| landing.landed_at_epoch_ms);
        // This line may be older than the choice to follow direct merges.
        let before_followed = landing.is_some_and(|landing| landing.before_followed);
        let passed = answers.iter().find(|answer| {
            answer.milestone_id == start.id
                && answer.routine_id == start.routine_id
                && answer.verdict == PlaybookStepVerdict::Passed
        });
        // A pull request that goes straight to a later branch never reaches
        // this one, also where one chain of steps once passed it for that.
        // Only a person can say otherwise.
        let passed_over = || self.pull_request_past_branch(task_id, branch).is_some();
        if let Some(passed) = passed {
            return if passed.hand_decision.is_some() || landed_at.is_some() || !passed_over() {
                (LineProgress::Started, true)
            } else {
                (LineProgress::NotStarted, false)
            };
        }
        // A later pull request that merged but nobody has compared yet, or
        // that a person has to decide about, is asked about like a landing.
        let reached_at = landed_at.or_else(|| self.merged_undecided_change(task_id, branch));
        match reached_at {
            None => (LineProgress::NotStarted, false),
            Some(at)
                if (before_followed || at <= since.max(on_since.unwrap_or(u64::MAX)))
                    && !walked_since(playbook, line, since, answers, route)
                    // A check that runs already may still answer.
                    && (before_followed
                        || at <= since
                        || !self
                            .tracker_runtime
                            .step_task_is_checked(&start.routine_id, task_id)) =>
            {
                (LineProgress::NotFollowed, false)
            }
            Some(_) => (LineProgress::Started, true),
        }
    }

    /// Whether a Task in the one chain of a Playbook without independent lines
    /// still goes on there, after its developer was turned on at `since`. What
    /// happened to its pull request before that is over: the steps that wait
    /// for it, or were left because of it, are not asked, unless the Task had
    /// walked past such an event already.
    pub(super) fn chain_goes_on(
        &self,
        playbook: &PlaybookConfiguration,
        task_id: &str,
        position: PlaybookPosition,
        answers: &[&PlaybookStepProgress],
        since: u64,
    ) -> bool {
        if since == 0 || playbook.independent_lines.is_some() {
            return true;
        }
        let PlaybookPosition::At(index) = position else {
            return true;
        };
        if self
            .store
            .issue_links()
            .iter()
            .any(|link| link.task_id == task_id && link.pull_request_closed_unmerged)
        {
            return false;
        }
        let landed = |branch: Option<&str>| {
            self.store
                .task_landings()
                .iter()
                .filter(|landing| landing.task_id == task_id)
                .filter(|landing| branch.is_none_or(|branch| landing.branch == branch))
                .map(|landing| landing.landed_at_epoch_ms)
                .min()
        };
        // When the event such a step waits for happened; `None` for any other
        // step.
        let event = |step: &PlaybookMilestone| {
            let check = step.deterministic_check.as_ref()?;
            match check.kind {
                PlaybookDeterministicCheckKind::PullRequestMerged => Some(landed(None)),
                PlaybookDeterministicCheckKind::ChangeReachedBranch => {
                    let branch = check.base_branch.as_deref()?;
                    Some(
                        landed(Some(branch))
                            .or_else(|| self.merged_undecided_change(task_id, branch))
                            .or_else(|| {
                                self.pull_request_past_branch(task_id, branch)
                                    .and_then(|_| landed(None))
                            }),
                    )
                }
                _ => None,
            }
        };
        if let Some(happened) = event(&playbook.milestones[index]) {
            return happened.is_none_or(|at| at > since);
        }
        let walked_past = playbook.milestones.iter().any(|step| {
            event(step).is_some()
                && answers.iter().any(|answer| {
                    answer.milestone_id == step.id && answer.verdict == PlaybookStepVerdict::Passed
                })
        });
        walked_past || landed(None).is_none_or(|at| at > since)
    }

    /// Adds `offTaskIds` to the runtime view of a Project that works for
    /// chosen people only.
    pub(super) fn project_off_changes(&self, project_id: &str, view: &mut serde_json::Value) {
        if let Some(off) = self.off_task_ids(project_id) {
            view["offTaskIds"] = off.into();
        }
    }

    /// The one path of each Task once the lines are no longer independent, for
    /// those whose answers alone would put them elsewhere.
    pub(crate) fn routes_without_lines(
        &self,
        playbook: &PlaybookConfiguration,
    ) -> Vec<PlaybookTaskRoute> {
        if playbook.independent_lines.is_none() {
            return Vec::new();
        }
        // A closed Task can be opened again.
        let standings = self.standings_of_any(playbook, |_| true);
        standings
            .chunk_by(|one, other| one.task.id == other.task.id)
            .filter_map(|of_task| {
                let walked = of_task
                    .iter()
                    .map(|standing| PlaybookWalkedLine {
                        line: standing.line,
                        reached: standing.is_reached(),
                        not_followed: standing.progress == LineProgress::NotFollowed,
                        position: standing.position,
                        route: standing.route,
                    })
                    .collect::<Vec<_>>();
                route_without_lines(
                    &of_task[0].task.id,
                    &playbook.milestones,
                    &of_task[0].answers,
                    &walked,
                )
            })
            .collect()
    }

    /// The paths of Tasks that walked one chain, cut into the lines `next` now
    /// has.
    pub(crate) fn routes_with_lines(
        &self,
        next: &PlaybookConfiguration,
        routes: Vec<PlaybookTaskRoute>,
    ) -> Vec<PlaybookTaskRoute> {
        let lines = next.lines();
        routes
            .iter()
            .flat_map(|route| {
                lines.iter().filter_map(|line| {
                    line.part_of_route(&next.milestones, route).or_else(|| {
                        // The old path is stored as the pull request's: say
                        // where the Task stands there without it.
                        (!line.starts_on_branch).then(|| {
                            let answers = self
                                .store
                                .playbook_step_progress()
                                .iter()
                                .filter(|answer| answer.task_id == route.task_id)
                                .collect::<Vec<_>>();
                            let passed = match line.position(&next.milestones, &answers, None) {
                                PlaybookPosition::At(index) => index - line.start,
                                PlaybookPosition::Done | PlaybookPosition::Stopped => {
                                    line.end - line.start
                                }
                            };
                            line.route_in_order(&route.task_id, &next.milestones, passed)
                        })
                    })
                })
            })
            .collect()
    }

    /// Adds `taskLines` to the runtime view of a Playbook with independent
    /// lines.
    pub(super) fn project_lines(
        &self,
        playbook: &PlaybookConfiguration,
        standings: &[PipelineStanding<'_>],
        view: &mut serde_json::Value,
    ) {
        if playbook.independent_lines.is_none() {
            return;
        }
        view["taskLines"] = standings
            .chunk_by(|one, other| one.task.id == other.task.id)
            .map(|of_task| {
                serde_json::json!({
                    "taskId": of_task[0].task.id,
                    "lines": of_task
                        .iter()
                        .map(|standing| self.project_line(playbook, standing))
                        .collect::<Vec<_>>(),
                })
            })
            .collect();
    }

    fn project_line(
        &self,
        playbook: &PlaybookConfiguration,
        standing: &PipelineStanding<'_>,
    ) -> serde_json::Value {
        let line = &standing.line;
        let start = line.key(&playbook.milestones);
        let mut row = serde_json::json!({ "startMilestoneId": start });
        let (state, step) = match (standing.progress, standing.position) {
            (LineProgress::NotFollowed, _) => ("notFollowed", None),
            (LineProgress::NotStarted, _) => ("notStarted", None),
            // Its event is there but not decided yet.
            (_, PlaybookPosition::At(index)) if line.starts_on_branch && index == line.start => {
                ("notStarted", None)
            }
            (_, PlaybookPosition::At(index)) => {
                ("at", Some(playbook.milestones[index].id.as_str()))
            }
            (_, PlaybookPosition::Done) => ("done", None),
            (_, PlaybookPosition::Stopped) => (
                "stopped",
                standing
                    .route
                    .and_then(|route| route.last_exit.as_ref())
                    .map(|exit| exit.milestone_id.as_str()),
            ),
        };
        row["state"] = state.into();
        if let Some(step) = step {
            row["milestoneId"] = step.into();
        }
        if let Some(start) = start.filter(|_| matches!(state, "at" | "done" | "stopped")) {
            let branch = playbook.milestones[line.start]
                .deterministic_check
                .as_ref()
                .and_then(|check| check.base_branch.as_deref());
            let started_at = self
                .store
                .task_landings()
                .iter()
                .find(|landing| {
                    landing.task_id == standing.task.id && Some(landing.branch.as_str()) == branch
                })
                .map(|landing| landing.landed_at_epoch_ms)
                .or_else(|| {
                    standing
                        .answer_for(start)
                        .map(|answer| answer.decided_at_epoch_ms)
                });
            if let Some(at) = started_at {
                row["startedAtEpochMs"] = at.into();
            }
        }
        row
    }
}

/// Whether the Task has walked this line since it is followed. Then it stands
/// at the start only because a step sent it back there.
fn walked_since(
    playbook: &PlaybookConfiguration,
    line: &PlaybookLine,
    since: u64,
    answers: &[&PlaybookStepProgress],
    route: Option<&PlaybookTaskRoute>,
) -> bool {
    route
        .and_then(|route| route.last_exit.as_ref())
        .is_some_and(|exit| exit.taken_at_epoch_ms > since)
        || line.steps(&playbook.milestones).iter().skip(1).any(|step| {
            answers
                .iter()
                .any(|answer| answer.milestone_id == step.id && answer.decided_at_epoch_ms > since)
        })
}

#[cfg(test)]
pub(crate) mod tests;
