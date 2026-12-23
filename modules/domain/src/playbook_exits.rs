//! The two exits of a Playbook step and the path a Task takes through them.
//!
//! Every step answers yes or no. By default a yes moves the Task to the next
//! step and a no keeps it where it is; an exit can send either answer to a
//! named step or end the walk. A Playbook without exits is walked by
//! `pipeline_position` alone and stores no route. Once a Playbook has exits,
//! order no longer says where a Task stands, so each Task that answered a step
//! keeps one bounded route as current state: the steps on its path, how often
//! it entered each, and why it stopped. It is never a log of the walk.

use crate::{
    PLAYBOOK_EVIDENCE_MAX_BYTES, PLAYBOOK_MILESTONES_MAX, PlaybookMilestone, PlaybookPosition,
    PlaybookStepProgress, PlaybookStepVerdict, pipeline_position,
};

/// How often exits may bring a Task into the same step, unless the Playbook
/// says otherwise.
pub const PLAYBOOK_STEP_ENTRIES_DEFAULT: u32 = 3;
pub const PLAYBOOK_STEP_ENTRIES_MAX: u32 = 10;

const STEP_ID_MAX_BYTES: usize = 128;
const STEP_TITLE_MAX_BYTES: usize = 4096;

/// Where a Task goes when its step is answered yes.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PlaybookYesExit {
    /// The next step in order; done after the last one.
    #[default]
    Next,
    GoTo {
        milestone_id: String,
    },
    /// The Task has finished the Playbook.
    Done,
}

/// Where a Task goes when its step is answered no.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PlaybookNoExit {
    /// The Task keeps standing at the step, which is asked again.
    #[default]
    Stay,
    GoTo {
        milestone_id: String,
    },
    /// The walk ends and a person decides how to continue.
    Stop,
}

impl PlaybookYesExit {
    pub fn is_default(&self) -> bool {
        *self == Self::Next
    }
}

impl PlaybookNoExit {
    pub fn is_default(&self) -> bool {
        *self == Self::Stay
    }
}

/// A step's answer. Waiting is neither: it only means "not proven yet".
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybookStepAnswer {
    Yes,
    No,
}

/// Why a set of steps cannot be walked. `milestone_id` and `title` name the
/// step at fault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybookExitProblem {
    pub kind: PlaybookExitProblemKind,
    pub milestone_id: String,
    pub title: String,
    /// The exit at fault, when one is.
    pub answer: Option<PlaybookStepAnswer>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybookExitProblemKind {
    /// The exit names a step this pipeline does not have.
    UnknownStep,
    /// The exit leads back to its own step.
    SameStep,
    /// No path from the first step leads here.
    Unreachable,
    /// No path from this step reaches the end "done".
    NeverDone,
    /// The exit, or the send-back rule when no exit is named, leads into
    /// another of the Playbook's independent lines.
    LeavesLine,
}

impl std::fmt::Display for PlaybookExitProblem {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let answer = match self.answer {
            Some(PlaybookStepAnswer::Yes) => "onYes",
            Some(PlaybookStepAnswer::No) => "onNo",
            None => "",
        };
        let title = &self.title;
        match self.kind {
            PlaybookExitProblemKind::UnknownStep => write!(
                formatter,
                "{answer} of step \"{title}\" goes to a step this Playbook does not have"
            ),
            PlaybookExitProblemKind::SameStep => {
                write!(formatter, "{answer} of step \"{title}\" goes to itself")
            }
            PlaybookExitProblemKind::Unreachable => write!(
                formatter,
                "step \"{title}\" is never reached from the first step"
            ),
            PlaybookExitProblemKind::LeavesLine => write!(
                formatter,
                "{} of step \"{title}\" leads into another line; with independent lines every way from a step stays in the steps between two \"change reached branch\" steps",
                if answer.is_empty() { "rewind" } else { answer }
            ),
            PlaybookExitProblemKind::NeverDone => {
                write!(formatter, "no path from step \"{title}\" reaches done")
            }
        }
    }
}

/// Whether any of these steps leaves by something other than the defaults, or
/// is watched after its yes, which can take a Task back to it.
pub fn playbook_has_exits(milestones: &[PlaybookMilestone]) -> bool {
    milestones
        .iter()
        .any(|step| !step.on_yes.is_default() || !step.on_no.is_default() || step.keep_watching)
}

/// The first reason these steps cannot be walked, if there is one: every exit
/// names another step that exists, every step can be reached from the first,
/// and every step can still reach done. Steps without exits always can.
pub fn playbook_exit_problem(milestones: &[PlaybookMilestone]) -> Option<PlaybookExitProblem> {
    if !playbook_has_exits(milestones) {
        return None;
    }
    let index_of = |id: &str| milestones.iter().position(|step| step.id == id);
    let problem = |index: usize, kind, answer| PlaybookExitProblem {
        kind,
        milestone_id: milestones[index].id.clone(),
        title: milestones[index].title.clone(),
        answer,
    };
    // The steps each step can lead to; the index past the last one is done.
    let done = milestones.len();
    let mut leads_to = Vec::with_capacity(milestones.len());
    for (index, step) in milestones.iter().enumerate() {
        let mut targets = Vec::new();
        match &step.on_yes {
            PlaybookYesExit::Next => targets.push(index + 1),
            PlaybookYesExit::Done => targets.push(done),
            PlaybookYesExit::GoTo { milestone_id } => match index_of(milestone_id) {
                None => {
                    return Some(problem(
                        index,
                        PlaybookExitProblemKind::UnknownStep,
                        Some(PlaybookStepAnswer::Yes),
                    ));
                }
                Some(target) if target == index => {
                    return Some(problem(
                        index,
                        PlaybookExitProblemKind::SameStep,
                        Some(PlaybookStepAnswer::Yes),
                    ));
                }
                Some(target) => targets.push(target),
            },
        }
        if let PlaybookNoExit::GoTo { milestone_id } = &step.on_no {
            match index_of(milestone_id) {
                None => {
                    return Some(problem(
                        index,
                        PlaybookExitProblemKind::UnknownStep,
                        Some(PlaybookStepAnswer::No),
                    ));
                }
                Some(target) if target == index => {
                    return Some(problem(
                        index,
                        PlaybookExitProblemKind::SameStep,
                        Some(PlaybookStepAnswer::No),
                    ));
                }
                Some(target) => targets.push(target),
            }
        }
        // A send-back rule is one more way to an earlier step.
        targets.extend(
            step.rewind
                .as_ref()
                .and_then(|rewind| index_of(&rewind.to_milestone_id)),
        );
        leads_to.push(targets);
    }
    let mut reached = vec![false; done + 1];
    let mut open = vec![0];
    while let Some(index) = open.pop() {
        if !std::mem::replace(&mut reached[index], true) && index < done {
            open.extend(&leads_to[index]);
        }
    }
    if let Some(index) = reached[..done].iter().position(|reached| !reached) {
        return Some(problem(index, PlaybookExitProblemKind::Unreachable, None));
    }
    let mut finishes = vec![false; done + 1];
    finishes[done] = true;
    loop {
        let more = (0..done)
            .filter(|index| !finishes[*index])
            .filter(|index| leads_to[*index].iter().any(|target| finishes[*target]))
            .collect::<Vec<_>>();
        if more.is_empty() {
            break;
        }
        for index in more {
            finishes[index] = true;
        }
    }
    finishes
        .iter()
        .position(|finishes| !finishes)
        .map(|index| problem(index, PlaybookExitProblemKind::NeverDone, None))
}

/// Why a Task stopped before done.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybookStopReason {
    /// The step was answered no and its exit ends there.
    StepAnsweredNo,
    /// An exit led to a step the Task had already entered as often as the
    /// Playbook allows.
    StepEntryLimitReached,
}

/// Where an exit led.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybookExitEnd {
    Step,
    Done,
    Stopped,
}

/// One exit a Task took: which step was answered how, and where that led.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybookExitTaken {
    pub milestone_id: String,
    pub milestone_title: String,
    pub answer: PlaybookStepAnswer,
    pub to: PlaybookExitEnd,
    /// The step it led to, or on an entry limit the step it could not enter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_milestone_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_milestone_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<PlaybookStopReason>,
    /// What TermLoop saw on the pull request that ended the yes of
    /// `to_milestone_id`. Empty when an answer caused the exit; else nobody
    /// answered `milestone_id`, which is only where the Task stood.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub watch_reasons: Vec<crate::PlaybookWatchReason>,
    pub taken_at_epoch_ms: u64,
}

impl PlaybookExitTaken {
    pub fn is_valid(&self) -> bool {
        let step = |id: &str, title: &str| {
            !id.trim().is_empty()
                && id.len() <= STEP_ID_MAX_BYTES
                && !title.trim().is_empty()
                && title.len() <= STEP_TITLE_MAX_BYTES
        };
        step(&self.milestone_id, &self.milestone_title)
            && match (&self.to_milestone_id, &self.to_milestone_title) {
                (Some(id), Some(title)) => {
                    step(id, title)
                        && (self.to == PlaybookExitEnd::Step
                            || self.stop_reason == Some(PlaybookStopReason::StepEntryLimitReached))
                }
                (None, None) => {
                    self.to != PlaybookExitEnd::Step
                        && self.stop_reason != Some(PlaybookStopReason::StepEntryLimitReached)
                }
                _ => false,
            }
            && (self.to == PlaybookExitEnd::Stopped) == self.stop_reason.is_some()
            && (self.watch_reasons.is_empty()
                || (self.answer == PlaybookStepAnswer::No
                    && self.to_milestone_id.is_some()
                    && crate::playbook_watching::watch_reasons_are_valid(&self.watch_reasons)))
    }
}

/// One step on a Task's path. `left_on` is the answer it left the step with;
/// `None` while it stands there.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybookRouteStep {
    pub milestone_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_on: Option<PlaybookStepAnswer>,
}

/// How often exits brought the Task into one step.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybookStepEntries {
    pub milestone_id: String,
    pub count: u32,
}

/// One Task's current path through a Playbook with exits.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybookTaskRoute {
    pub task_id: String,
    /// The step that starts the independent line this path is in. `None` for
    /// the line of the pull request, and always while a Playbook has one line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_start: Option<String>,
    /// The steps that led to where the Task stands, each at most once: going
    /// back to one drops what came after it.
    pub path: Vec<PlaybookRouteStep>,
    #[serde(default)]
    pub entries: Vec<PlaybookStepEntries>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_exit: Option<PlaybookExitTaken>,
    /// The Task reached done. Its path says the same until a Playbook change
    /// takes every step off it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub finished: bool,
    /// What the step that stopped the Task found. Set exactly while the last
    /// exit stopped it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_on: Option<String>,
}

/// A route after one exit, and the steps whose stored answers no longer count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybookRouteMove {
    pub route: PlaybookTaskRoute,
    pub taken: PlaybookExitTaken,
    pub retired: Vec<String>,
}

/// Where a Task stands. Without a route this is `pipeline_position`.
pub fn playbook_task_position(
    milestones: &[PlaybookMilestone],
    answers: &[&PlaybookStepProgress],
    route: Option<&PlaybookTaskRoute>,
) -> PlaybookPosition {
    match route {
        Some(route) => route.position(milestones, answers),
        None => pipeline_position(milestones, answers),
    }
}

impl PlaybookStepProgress {
    /// What is left of an answer whose step an exit enters again. Nothing,
    /// unless the step has sent this Task back before: that limit counts
    /// across the step's answers.
    pub fn reopened(&self, now_epoch_ms: u64) -> Option<Self> {
        (self.rewind_count > 0).then(|| Self {
            verdict: PlaybookStepVerdict::Waiting,
            evidence: "The Task came back to this step; it is checked again.".into(),
            decided_at_epoch_ms: now_epoch_ms,
            next_attempt_at_epoch_ms: Some(now_epoch_ms),
            pull_request_number: None,
            due_at_epoch_ms: None,
            steward_request: None,
            steward_request_count: 0,
            waiting_on: None,
            waiting_since_epoch_ms: None,
            on_enter_sent_at_epoch_ms: None,
            backoff_delay_ms: None,
            reviewed_head_oid: None,
            hand_decision: None,
            reading_only: false,
            ..self.clone()
        })
    }
}

impl PlaybookTaskRoute {
    /// The path of a Task that passed exactly the first `passed` steps.
    pub fn in_order(task_id: &str, milestones: &[PlaybookMilestone], passed: usize) -> Self {
        Self {
            task_id: task_id.to_owned(),
            line_start: None,
            path: milestones
                .iter()
                .take(passed.saturating_add(1))
                .enumerate()
                .map(|(index, step)| PlaybookRouteStep {
                    milestone_id: step.id.clone(),
                    left_on: (index < passed).then_some(PlaybookStepAnswer::Yes),
                })
                .collect(),
            entries: Vec::new(),
            last_exit: None,
            finished: passed >= milestones.len(),
            stopped_on: None,
        }
    }

    pub fn is_stopped(&self) -> bool {
        self.last_exit
            .as_ref()
            .is_some_and(|exit| exit.to == PlaybookExitEnd::Stopped)
    }

    /// The first step on the path whose stored answer is no longer the one
    /// the Task left it with. An answer taken back, such as one about a
    /// replaced commit, thereby returns the Task to that step.
    fn position(
        &self,
        milestones: &[PlaybookMilestone],
        answers: &[&PlaybookStepProgress],
    ) -> PlaybookPosition {
        if self.is_stopped() {
            return PlaybookPosition::Stopped;
        }
        if self.path.is_empty() && !self.finished && !milestones.is_empty() {
            return PlaybookPosition::At(0);
        }
        self.path
            .iter()
            .filter_map(|step| {
                let index = milestones
                    .iter()
                    .position(|milestone| milestone.id == step.milestone_id)?;
                let verdict = answers
                    .iter()
                    .find(|answer| {
                        answer.milestone_id == step.milestone_id
                            && answer.routine_id == milestones[index].routine_id
                    })
                    .map(|answer| answer.verdict);
                let holds = match step.left_on {
                    Some(PlaybookStepAnswer::Yes) => verdict == Some(PlaybookStepVerdict::Passed),
                    Some(PlaybookStepAnswer::No) => verdict == Some(PlaybookStepVerdict::Blocked),
                    None => false,
                };
                (!holds).then_some(index)
            })
            .next()
            .map_or(PlaybookPosition::Done, PlaybookPosition::At)
    }

    pub(crate) fn place_of(&self, milestone_id: &str) -> Option<usize> {
        self.path
            .iter()
            .position(|step| step.milestone_id == milestone_id)
    }

    /// The steps on the path before this one, in the order walked.
    pub fn steps_before(&self, milestone_id: &str) -> impl DoubleEndedIterator<Item = &str> {
        let before = self.place_of(milestone_id).unwrap_or(0);
        self.path[..before]
            .iter()
            .map(|step| step.milestone_id.as_str())
    }

    /// Whether the Task left this step of its path with a yes.
    pub fn passed(&self, milestone_id: &str) -> bool {
        self.path.iter().any(|step| {
            step.milestone_id == milestone_id && step.left_on == Some(PlaybookStepAnswer::Yes)
        })
    }

    pub fn entries_of(&self, milestone_id: &str) -> u32 {
        self.entries
            .iter()
            .find(|entry| entry.milestone_id == milestone_id)
            .map_or(0, |entry| entry.count)
    }

    fn forget_entry(&mut self, milestone_id: &str) {
        if let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.milestone_id == milestone_id)
        {
            entry.count -= 1;
        }
        self.entries.retain(|entry| entry.count > 0);
    }

    fn drop_after(&mut self, place: usize, dropped: &mut Vec<String>) {
        dropped.extend(self.path.drain(place + 1..).map(|step| step.milestone_id));
    }

    /// Leaves the step at `place` for `entered`, or stops there when `entered`
    /// was entered too often. Writes where that led into `taken` and returns
    /// the steps to judge again.
    pub(crate) fn enter(
        &mut self,
        place: usize,
        entered: &PlaybookMilestone,
        entries_max: u32,
        taken: &mut PlaybookExitTaken,
    ) -> Vec<String> {
        let mut retired = Vec::new();
        taken.to_milestone_id = Some(entered.id.clone());
        taken.to_milestone_title = Some(entered.title.clone());
        self.drop_after(place, &mut retired);
        if self.entries_of(&entered.id) >= entries_max {
            taken.to = PlaybookExitEnd::Stopped;
            taken.stop_reason = Some(PlaybookStopReason::StepEntryLimitReached);
            return retired;
        }
        retired.push(entered.id.clone());
        match self.place_of(&entered.id) {
            Some(back) => {
                self.drop_after(back, &mut retired);
                self.path[back].left_on = None;
            }
            None => self.path.push(PlaybookRouteStep {
                milestone_id: entered.id.clone(),
                left_on: None,
            }),
        }
        match self
            .entries
            .iter_mut()
            .find(|entry| entry.milestone_id == entered.id)
        {
            Some(entry) => entry.count += 1,
            None => self.entries.push(PlaybookStepEntries {
                milestone_id: entered.id.clone(),
                count: 1,
            }),
        }
        retired
    }

    /// Takes the exit of `milestones[from]` for `answer`. `None` when the
    /// answer keeps the Task at the step.
    ///
    /// Answering a step again the way it was already left, after a new commit
    /// took the first answer back, keeps the rest of the path and enters
    /// nothing. Any other exit enters its step, which is judged again.
    pub fn leave(
        &self,
        milestones: &[PlaybookMilestone],
        from: usize,
        answer: PlaybookStepAnswer,
        evidence: &str,
        entries_max: u32,
        now_epoch_ms: u64,
    ) -> Option<PlaybookRouteMove> {
        let step = milestones.get(from)?;
        let index_of = |id: &str| milestones.iter().position(|other| other.id == id);
        // `Ok` is a step, `Err` an end.
        let target = match answer {
            PlaybookStepAnswer::Yes => {
                let next = (from + 1 < milestones.len())
                    .then_some(from + 1)
                    .ok_or(PlaybookExitEnd::Done);
                match &step.on_yes {
                    PlaybookYesExit::Next => next,
                    PlaybookYesExit::Done => Err(PlaybookExitEnd::Done),
                    PlaybookYesExit::GoTo { milestone_id } => {
                        index_of(milestone_id).map_or(next, Ok)
                    }
                }
            }
            PlaybookStepAnswer::No => match &step.on_no {
                PlaybookNoExit::Stay => return None,
                PlaybookNoExit::Stop => Err(PlaybookExitEnd::Stopped),
                PlaybookNoExit::GoTo { milestone_id } => Ok(index_of(milestone_id)?),
            },
        };
        let mut route = self.clone();
        let place = match route.place_of(&step.id) {
            Some(place) => place,
            None => {
                route.path.push(PlaybookRouteStep {
                    milestone_id: step.id.clone(),
                    left_on: None,
                });
                route.path.len() - 1
            }
        };
        route.path[place].left_on = Some(answer);
        let mut taken = PlaybookExitTaken {
            milestone_id: step.id.clone(),
            milestone_title: step.title.clone(),
            answer,
            to: PlaybookExitEnd::Step,
            to_milestone_id: None,
            to_milestone_title: None,
            stop_reason: None,
            watch_reasons: Vec::new(),
            taken_at_epoch_ms: now_epoch_ms,
        };
        let mut retired = Vec::new();
        match target {
            Ok(target) => {
                let entered = &milestones[target];
                let walked_before = route
                    .path
                    .get(place + 1)
                    .is_some_and(|next| next.milestone_id == entered.id);
                if walked_before {
                    // Nothing after this step changed.
                    taken.to_milestone_id = Some(entered.id.clone());
                    taken.to_milestone_title = Some(entered.title.clone());
                } else {
                    retired = route.enter(place, entered, entries_max, &mut taken);
                }
            }
            Err(end) => {
                route.drop_after(place, &mut retired);
                taken.to = end;
                if end == PlaybookExitEnd::Stopped {
                    taken.stop_reason = Some(PlaybookStopReason::StepAnsweredNo);
                }
            }
        }
        route.finished = taken.to == PlaybookExitEnd::Done;
        route.stopped_on = taken.stop_reason.map(|_| evidence.to_owned());
        route.last_exit = Some(taken.clone());
        // The answer that sent the Task on stays with its step.
        retired.retain(|id| *id != step.id);
        Some(PlaybookRouteMove {
            route,
            taken,
            retired,
        })
    }

    /// The path after a send-back rule or a new pull request returned the Task
    /// from `from` to `to`. Neither is an exit, so the steps walked again are
    /// not entries: theirs are taken back.
    pub fn sent_back(&self, from: &str, to: &str) -> Self {
        let mut route = self.clone();
        let keep = match route.place_of(to) {
            Some(place) => place + 1,
            None => route.place_of(from).unwrap_or(route.path.len()),
        };
        let dropped = route.path.drain(keep..).collect::<Vec<_>>();
        for step in dropped {
            route.forget_entry(&step.milestone_id);
        }
        match route.place_of(to) {
            Some(place) => route.path[place].left_on = None,
            None => route.path.push(PlaybookRouteStep {
                milestone_id: to.to_owned(),
                left_on: None,
            }),
        }
        route.last_exit = None;
        route.finished = false;
        route.stopped_on = None;
        route
    }

    /// The path after the Playbook changed from `old` to `next`. Steps that
    /// are gone leave the path with their entries. A Task that stood at one
    /// goes to the next step in the old order that is still there, else to
    /// the last step left on its path: losing a step never finishes a Task.
    pub fn after_update(
        &self,
        old: &[PlaybookMilestone],
        next: &[PlaybookMilestone],
        position: PlaybookPosition,
    ) -> Self {
        let kept = |id: &str| {
            old.iter().find(|step| step.id == id).is_some_and(|before| {
                next.iter()
                    .any(|step| step.id == id && step.routine_id == before.routine_id)
            })
        };
        let mut route = self.clone();
        route.path.retain(|step| kept(&step.milestone_id));
        route.entries.retain(|entry| kept(&entry.milestone_id));
        route.finished = position == PlaybookPosition::Done;
        let PlaybookPosition::At(index) = position else {
            return route;
        };
        if kept(&old[index].id) {
            return route;
        }
        let successor = old[index..]
            .iter()
            .find(|step| kept(&step.id))
            .map(|step| step.id.clone());
        match successor {
            Some(id) => {
                if let Some(place) = route.place_of(&id) {
                    route.path.truncate(place + 1);
                    route.path[place].left_on = None;
                } else {
                    route.path.push(PlaybookRouteStep {
                        milestone_id: id,
                        left_on: None,
                    });
                }
            }
            None => {
                if let Some(last) = route.path.last_mut() {
                    last.left_on = None;
                }
            }
        }
        route
    }

    pub fn is_valid(&self) -> bool {
        let unique = |ids: &[&str]| {
            ids.iter().enumerate().all(|(index, id)| {
                !id.is_empty() && id.len() <= STEP_ID_MAX_BYTES && !ids[index + 1..].contains(id)
            })
        };
        !self.task_id.trim().is_empty()
            && self
                .line_start
                .as_ref()
                .is_none_or(|id| !id.trim().is_empty() && id.len() <= STEP_ID_MAX_BYTES)
            && self.path.len() <= PLAYBOOK_MILESTONES_MAX
            && self.entries.len() <= PLAYBOOK_MILESTONES_MAX
            && unique(
                &self
                    .path
                    .iter()
                    .map(|step| step.milestone_id.as_str())
                    .collect::<Vec<_>>(),
            )
            && unique(
                &self
                    .entries
                    .iter()
                    .map(|entry| entry.milestone_id.as_str())
                    .collect::<Vec<_>>(),
            )
            && self
                .entries
                .iter()
                .all(|entry| (1..=PLAYBOOK_STEP_ENTRIES_MAX).contains(&entry.count))
            && self
                .last_exit
                .as_ref()
                .is_none_or(PlaybookExitTaken::is_valid)
            && self.is_stopped() == self.stopped_on.is_some()
            && self.stopped_on.as_ref().is_none_or(|evidence| {
                !evidence.trim().is_empty() && evidence.len() <= PLAYBOOK_EVIDENCE_MAX_BYTES
            })
    }
}

#[cfg(test)]
pub(crate) mod tests;
