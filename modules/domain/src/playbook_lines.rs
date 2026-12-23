//! The lines of a Playbook whose branches are followed independently.
//!
//! A change's pull request opens, the change reaches one branch, it reaches
//! the next: with `independent_lines` each of these events starts a line of
//! steps of its own, and no line waits for another. Lines are never stored.
//! They follow from the order of the steps: a `ChangeReachedBranch` step
//! starts the line it is in, and what comes before the first one is the line
//! of the pull request. A Playbook without the setting has exactly one line,
//! so whoever asks by line asks the same as ever.

use crate::{
    PlaybookConfiguration, PlaybookDeterministicCheckKind, PlaybookExitEnd, PlaybookExitProblem,
    PlaybookExitProblemKind, PlaybookMilestone, PlaybookNoExit, PlaybookPosition,
    PlaybookRouteStep, PlaybookStepAnswer, PlaybookStepProgress, PlaybookStepVerdict,
    PlaybookTaskRoute, PlaybookYesExit, playbook_exit_problem, playbook_task_position,
};

/// That the branches are followed independently, and since when. A change that
/// was on a branch before that, and whose step had not noticed, never walks
/// the line of that branch.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybookIndependentLines {
    pub since_epoch_ms: u64,
    /// Lines that came later than the setting.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub added: Vec<PlaybookLineAdded>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybookLineAdded {
    pub start_milestone_id: String,
    pub since_epoch_ms: u64,
}

/// One line: the steps from `start` up to, not including, `end`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaybookLine {
    pub start: usize,
    pub end: usize,
    /// Its first step is the event that starts it: the change is on a branch.
    pub starts_on_branch: bool,
}

impl PlaybookLine {
    pub fn contains(&self, index: usize) -> bool {
        (self.start..self.end).contains(&index)
    }

    pub fn steps<'a>(&self, milestones: &'a [PlaybookMilestone]) -> &'a [PlaybookMilestone] {
        &milestones[self.start..self.end]
    }

    /// Whether the step is one of another line.
    pub fn leaves_out(&self, milestones: &[PlaybookMilestone], milestone_id: &str) -> bool {
        milestones
            .iter()
            .position(|step| step.id == milestone_id)
            .is_some_and(|index| !self.contains(index))
    }

    /// What names the line: the step that starts it, or nothing for the line
    /// of the pull request and for a Playbook with only one.
    pub fn key<'a>(&self, milestones: &'a [PlaybookMilestone]) -> Option<&'a str> {
        self.starts_on_branch
            .then(|| milestones[self.start].id.as_str())
    }

    /// Where a Task stands in this line, counted from the first step of the
    /// Playbook.
    pub fn position(
        &self,
        milestones: &[PlaybookMilestone],
        answers: &[&PlaybookStepProgress],
        route: Option<&PlaybookTaskRoute>,
    ) -> PlaybookPosition {
        match playbook_task_position(self.steps(milestones), answers, route) {
            PlaybookPosition::At(index) => PlaybookPosition::At(self.start + index),
            end => end,
        }
    }

    /// The path of a Task that passed exactly the first `passed` steps of this
    /// line.
    pub fn route_in_order(
        &self,
        task_id: &str,
        milestones: &[PlaybookMilestone],
        passed: usize,
    ) -> PlaybookTaskRoute {
        PlaybookTaskRoute {
            line_start: self.key(milestones).map(str::to_owned),
            ..PlaybookTaskRoute::in_order(task_id, self.steps(milestones), passed)
        }
    }

    /// The part of `route`, walked before the lines were independent, that
    /// lies in this one. `None` when the Task never came through its first
    /// step: then the answers alone say where it stands.
    pub fn part_of_route(
        &self,
        milestones: &[PlaybookMilestone],
        route: &PlaybookTaskRoute,
    ) -> Option<PlaybookTaskRoute> {
        let steps = self.steps(milestones);
        let here = |id: &str| steps.iter().any(|step| step.id == id);
        let path = route
            .path
            .iter()
            .filter(|step| here(&step.milestone_id))
            .cloned()
            .collect::<Vec<_>>();
        if path.first()?.milestone_id != steps.first()?.id {
            return None;
        }
        let last_exit = route.last_exit.clone().filter(|exit| {
            here(&exit.milestone_id) && exit.to_milestone_id.as_deref().is_none_or(here)
        });
        let stopped = last_exit
            .as_ref()
            .is_some_and(|exit| exit.to == PlaybookExitEnd::Stopped);
        Some(PlaybookTaskRoute {
            task_id: route.task_id.clone(),
            line_start: self.key(milestones).map(str::to_owned),
            finished: !stopped && path.last().is_some_and(|step| step.left_on.is_some()),
            path,
            entries: route
                .entries
                .iter()
                .filter(|entry| here(&entry.milestone_id))
                .cloned()
                .collect(),
            stopped_on: route.stopped_on.clone().filter(|_| stopped),
            last_exit,
        })
    }
}

fn starts_line(step: &PlaybookMilestone) -> bool {
    step.deterministic_check
        .as_ref()
        .is_some_and(|check| check.kind == PlaybookDeterministicCheckKind::ChangeReachedBranch)
}

/// The lines these steps have when their branches are followed independently.
/// Never empty: without steps there is one line that asks nothing.
pub fn playbook_independent_lines(milestones: &[PlaybookMilestone]) -> Vec<PlaybookLine> {
    let mut starts = milestones
        .iter()
        .enumerate()
        .filter(|(_, step)| starts_line(step))
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    if starts.first() != Some(&0) {
        starts.insert(0, 0);
    }
    starts
        .iter()
        .enumerate()
        .map(|(place, start)| PlaybookLine {
            start: *start,
            end: starts.get(place + 1).copied().unwrap_or(milestones.len()),
            starts_on_branch: milestones.get(*start).is_some_and(starts_line),
        })
        .collect()
}

/// Why these steps cannot be walked as independent lines: an exit or a
/// send-back rule leads out of its line, or a line by itself cannot be walked.
/// A watched step needs no rule here. It is watched only while the pull
/// request is open, and only from its own line.
pub fn playbook_lines_problem(milestones: &[PlaybookMilestone]) -> Option<PlaybookExitProblem> {
    let lines = playbook_independent_lines(milestones);
    for line in &lines {
        for step in line.steps(milestones) {
            let yes = match &step.on_yes {
                PlaybookYesExit::GoTo { milestone_id } => Some(milestone_id),
                PlaybookYesExit::Next | PlaybookYesExit::Done => None,
            };
            let no = match &step.on_no {
                PlaybookNoExit::GoTo { milestone_id } => Some(milestone_id),
                PlaybookNoExit::Stay | PlaybookNoExit::Stop => None,
            };
            let back = step.rewind.as_ref().map(|rewind| &rewind.to_milestone_id);
            for (target, answer) in [
                (yes, Some(PlaybookStepAnswer::Yes)),
                (no, Some(PlaybookStepAnswer::No)),
                (back, None),
            ] {
                let leaves = target
                    .and_then(|id| milestones.iter().position(|other| other.id == *id))
                    .is_some_and(|index| !line.contains(index));
                if leaves {
                    return Some(PlaybookExitProblem {
                        kind: PlaybookExitProblemKind::LeavesLine,
                        milestone_id: step.id.clone(),
                        title: step.title.clone(),
                        answer,
                    });
                }
            }
        }
    }
    lines
        .iter()
        .find_map(|line| playbook_exit_problem(line.steps(milestones)))
}

impl PlaybookConfiguration {
    /// The lines a Task walks, in order. One when they are not independent.
    pub fn lines(&self) -> Vec<PlaybookLine> {
        if self.independent_lines.is_some() {
            return playbook_independent_lines(&self.milestones);
        }
        vec![PlaybookLine {
            start: 0,
            end: self.milestones.len(),
            starts_on_branch: false,
        }]
    }

    pub fn line_of(&self, milestone_id: &str) -> Option<PlaybookLine> {
        let index = self
            .milestones
            .iter()
            .position(|step| step.id == milestone_id)?;
        self.lines().into_iter().find(|line| line.contains(index))
    }

    /// Whether two steps are not walked in different lines. One that is gone
    /// is in none.
    pub fn same_line(&self, one: &str, other: &str) -> bool {
        self.line_of(one)
            .zip(self.line_of(other))
            .is_none_or(|(one, other)| one == other)
    }

    /// Since when `line` is followed: a change on its branch by then does not
    /// walk it.
    pub fn line_followed_since(&self, line: &PlaybookLine) -> Option<u64> {
        let independent = self.independent_lines.as_ref()?;
        let start = line.key(&self.milestones)?;
        Some(
            independent
                .added
                .iter()
                .find(|added| added.start_milestone_id == start)
                .map_or(independent.since_epoch_ms, |added| added.since_epoch_ms),
        )
    }

    /// The setting for the steps this Playbook goes on with. The moment it was
    /// turned on stays; a line that is new, or now waits for another branch,
    /// is followed from `now_epoch_ms`.
    pub fn independent_lines_with(
        &self,
        next: &[PlaybookMilestone],
        now_epoch_ms: u64,
    ) -> PlaybookIndependentLines {
        let Some(known) = &self.independent_lines else {
            return PlaybookIndependentLines::from(now_epoch_ms);
        };
        let branch = |step: &PlaybookMilestone| {
            step.deterministic_check
                .as_ref()
                .and_then(|check| check.base_branch.clone())
        };
        PlaybookIndependentLines {
            since_epoch_ms: known.since_epoch_ms,
            added: next
                .iter()
                .filter(|step| starts_line(step))
                .filter_map(|step| {
                    let same = self.milestones.iter().any(|old| {
                        starts_line(old)
                            && old.id == step.id
                            && old.routine_id == step.routine_id
                            && branch(old) == branch(step)
                    });
                    if same {
                        return known
                            .added
                            .iter()
                            .find(|added| added.start_milestone_id == step.id)
                            .cloned();
                    }
                    Some(PlaybookLineAdded {
                        start_milestone_id: step.id.clone(),
                        since_epoch_ms: now_epoch_ms,
                    })
                })
                .collect(),
        }
    }

    /// Whether a stored path still belongs to a line of this Playbook.
    pub fn has_line_of(&self, route: &PlaybookTaskRoute) -> bool {
        self.lines()
            .iter()
            .any(|line| line.key(&self.milestones) == route.line_start.as_deref())
    }
}

impl PlaybookIndependentLines {
    pub fn from(since_epoch_ms: u64) -> Self {
        Self {
            since_epoch_ms,
            added: Vec::new(),
        }
    }
}

/// One line of a Task while its lines are independent, for
/// `route_without_lines`.
pub struct PlaybookWalkedLine<'a> {
    pub line: PlaybookLine,
    /// The change reached it, whether or not its steps are asked.
    pub reached: bool,
    /// Its steps are never asked.
    pub not_followed: bool,
    pub position: PlaybookPosition,
    pub route: Option<&'a PlaybookTaskRoute>,
}

/// The one path of a Task whose lines stop being independent. It goes on from
/// the furthest line it reached: at the step it stands at there, or, when that
/// line is over or was not followed, at the event that starts the next one.
/// Steps left open in an earlier line stay behind it, and nothing it walked
/// is entered again, so no step acts twice. `None` when the Task stands there
/// by its answers alone.
pub fn route_without_lines(
    task_id: &str,
    milestones: &[PlaybookMilestone],
    answers: &[&PlaybookStepProgress],
    lines: &[PlaybookWalkedLine<'_>],
) -> Option<PlaybookTaskRoute> {
    let furthest = lines.iter().rposition(|line| line.reached)?;
    let passed = |id: &str| {
        milestones.iter().any(|step| {
            step.id == id
                && answers.iter().any(|answer| {
                    answer.milestone_id == step.id
                        && answer.routine_id == step.routine_id
                        && answer.verdict == PlaybookStepVerdict::Passed
                })
        })
    };
    let mut path = Vec::<PlaybookRouteStep>::new();
    let mut entries = Vec::new();
    for walked in &lines[..=furthest] {
        if !walked.reached || walked.not_followed {
            continue;
        }
        match walked.route {
            Some(route) => {
                path.extend(
                    route
                        .path
                        .iter()
                        .filter(|step| step.left_on.is_some())
                        .cloned(),
                );
                entries.extend(route.entries.iter().cloned());
            }
            None => path.extend(
                walked
                    .line
                    .steps(milestones)
                    .iter()
                    .take_while(|step| passed(&step.id))
                    .map(|step| PlaybookRouteStep {
                        milestone_id: step.id.clone(),
                        left_on: Some(PlaybookStepAnswer::Yes),
                    }),
            ),
        }
    }
    let last = &lines[furthest];
    let stands_there = !last.not_followed && last.position != PlaybookPosition::Done;
    // An answer taken back leaves its step on the path, not behind the Task.
    path.retain(|step| match step.left_on {
        Some(PlaybookStepAnswer::Yes) => passed(&step.milestone_id),
        _ => true,
    });
    let next = match last.position {
        PlaybookPosition::At(index) if stands_there => Some(index),
        PlaybookPosition::Stopped if stands_there => None,
        _ => lines.get(furthest + 1).map(|next| next.line.start),
    };
    if let Some(index) = next {
        path.retain(|step| step.milestone_id != milestones[index].id);
        path.push(PlaybookRouteStep {
            milestone_id: milestones[index].id.clone(),
            left_on: None,
        });
    }
    let last_exit = last
        .route
        .filter(|_| stands_there)
        .and_then(|route| route.last_exit.clone());
    let stopped_on = last
        .route
        .filter(|_| stands_there)
        .and_then(|route| route.stopped_on.clone());
    let route = PlaybookTaskRoute {
        task_id: task_id.to_owned(),
        line_start: None,
        finished: next.is_none() && stopped_on.is_none(),
        path,
        entries,
        last_exit,
        stopped_on,
    };
    let by_answers = playbook_task_position(milestones, answers, None);
    let needed = lines.iter().any(|line| line.route.is_some())
        || playbook_task_position(milestones, answers, Some(&route)) != by_answers;
    needed.then_some(route)
}

#[cfg(test)]
mod tests;
