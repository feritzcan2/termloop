//! Watching a pull request after a step said yes to it.
//!
//! A step with `keep_watching` is about something that can stop being true
//! while the change waits at a later step: CI turns red, the base branch moves
//! into a conflict, a reviewer comments. TermLoop reads those facts itself,
//! and one that appeared after the yes takes the Task back to that step as an
//! exit, so the entry limit counts it like any other.
//!
//! A fact is known by what it is, not only by when it happened: GitHub's clock
//! is not this machine's, and a review arrives while the evaluator works. The
//! evaluator's yes settles exactly the facts read for it. Only a yes nothing
//! was read for, such as a person's, settles what happened before it.

use crate::{
    PlaybookExitEnd, PlaybookExitTaken, PlaybookMilestone, PlaybookPosition, PlaybookRouteMove,
    PlaybookStepAnswer, PlaybookStepProgress, PlaybookStepVerdict, PlaybookTaskRoute,
};

const DETAIL_MAX_BYTES: usize = 120;
/// One per kind.
const REASONS_MAX: usize = 4;
/// The facts remembered by name. A pull request rarely has a tenth of it.
const SEEN_FACTS_MAX: usize = 200;
const FACT_KEY_MAX_BYTES: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybookWatchReasonKind {
    CiFailed,
    MergeConflict,
    ChangesRequested,
    ReviewComment,
}

/// Why a watched step's yes no longer holds.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybookWatchReason {
    pub kind: PlaybookWatchReasonKind,
    /// The failing check, the reviewer, or the commented file. Untrusted
    /// display text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl PlaybookWatchReason {
    /// Keeps of `detail` what fits on one line.
    pub fn new(kind: PlaybookWatchReasonKind, detail: Option<&str>) -> Self {
        let detail = detail.map(|detail| {
            let mut line = String::new();
            for character in detail
                .chars()
                .filter(|character| !crate::is_unsafe_display_character(*character))
            {
                if line.len() + character.len_utf8() > DETAIL_MAX_BYTES {
                    break;
                }
                line.push(character);
            }
            line.trim().to_owned()
        });
        Self {
            kind,
            detail: detail.filter(|detail| !detail.is_empty()),
        }
    }
}

impl std::fmt::Display for PlaybookWatchReason {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (self.kind, &self.detail) {
            (PlaybookWatchReasonKind::CiFailed, Some(check)) => {
                write!(formatter, "CI check “{check}” failed")
            }
            (PlaybookWatchReasonKind::CiFailed, None) => formatter.write_str("CI failed"),
            (PlaybookWatchReasonKind::MergeConflict, _) => {
                formatter.write_str("the pull request has a merge conflict")
            }
            (PlaybookWatchReasonKind::ChangesRequested, Some(reviewer)) => {
                write!(formatter, "{reviewer} requested changes")
            }
            (PlaybookWatchReasonKind::ChangesRequested, None) => {
                formatter.write_str("a reviewer requested changes")
            }
            (PlaybookWatchReasonKind::ReviewComment, Some(path)) => {
                write!(formatter, "there is a new review comment on {path}")
            }
            (PlaybookWatchReasonKind::ReviewComment, None) => {
                formatter.write_str("there is a new review comment")
            }
        }
    }
}

/// The reasons as one phrase.
pub fn watch_reasons_text(reasons: &[PlaybookWatchReason]) -> String {
    reasons
        .iter()
        .map(PlaybookWatchReason::to_string)
        .collect::<Vec<_>>()
        .join(" and ")
}

pub(crate) fn watch_reasons_are_valid(reasons: &[PlaybookWatchReason]) -> bool {
    reasons.len() <= REASONS_MAX
        && reasons.iter().enumerate().all(|(index, reason)| {
            !reasons[..index]
                .iter()
                .any(|earlier| earlier.kind == reason.kind)
                && reason.detail.as_ref().is_none_or(|detail| {
                    !detail.trim().is_empty()
                        && detail.len() <= DETAIL_MAX_BYTES
                        && !detail.chars().any(crate::is_unsafe_display_character)
                })
        })
}

/// One thing seen on a pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybookWatchFact {
    reason: PlaybookWatchReason,
    /// The same for the same fact, whenever it is read.
    key: String,
    /// GitHub's time; TermLoop's own for a conflict.
    at_epoch_ms: u64,
}

impl PlaybookWatchFact {
    pub fn failed_check(name: &str, failed_at_epoch_ms: u64) -> Self {
        Self::new(
            PlaybookWatchReason::new(PlaybookWatchReasonKind::CiFailed, Some(name)),
            &format!("ci {failed_at_epoch_ms} {name}"),
            failed_at_epoch_ms,
        )
    }

    /// `id` is GitHub's own of the review or comment.
    pub fn feedback(reason: PlaybookWatchReason, id: &str, given_at_epoch_ms: u64) -> Self {
        Self::new(reason, &format!("review {id}"), given_at_epoch_ms)
    }

    fn new(reason: PlaybookWatchReason, key: &str, at_epoch_ms: u64) -> Self {
        let mut end = key.len().min(FACT_KEY_MAX_BYTES);
        while !key.is_char_boundary(end) {
            end -= 1;
        }
        Self {
            reason,
            key: key[..end].to_owned(),
            at_epoch_ms,
        }
    }

    fn is_conflict(&self) -> bool {
        self.reason.kind == PlaybookWatchReasonKind::MergeConflict
    }
}

/// The facts of one read, by name.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybookSeenFacts {
    #[serde(default)]
    keys: Vec<String>,
    /// Set when there were more than fit: all of GitHub's facts up to this
    /// time, in GitHub's own clock, count as seen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    all_until_epoch_ms: Option<u64>,
}

impl PlaybookSeenFacts {
    /// Names the newest that fit.
    pub fn of(facts: &[PlaybookWatchFact]) -> Self {
        let mut facts = facts.iter().collect::<Vec<_>>();
        facts.sort_by_key(|fact| (!fact.is_conflict(), std::cmp::Reverse(fact.at_epoch_ms)));
        Self {
            all_until_epoch_ms: facts.get(SEEN_FACTS_MAX).map(|fact| fact.at_epoch_ms),
            keys: facts
                .into_iter()
                .take(SEEN_FACTS_MAX)
                .map(|fact| fact.key.clone())
                .collect(),
        }
    }

    fn contains(&self, fact: &PlaybookWatchFact) -> bool {
        self.keys.contains(&fact.key)
            || (!fact.is_conflict()
                && self
                    .all_until_epoch_ms
                    .is_some_and(|until| fact.at_epoch_ms <= until))
    }

    fn is_empty(&self) -> bool {
        self.keys.is_empty() && self.all_until_epoch_ms.is_none()
    }

    fn is_valid(&self) -> bool {
        self.keys.len() <= SEEN_FACTS_MAX
            && self.keys.iter().all(|key| key.len() <= FACT_KEY_MAX_BYTES)
    }
}

/// What GitHub said right before one evaluator run of a watched step.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybookWatchedRead {
    pub milestone_id: String,
    /// The run it was read for: only that run's yes settles it.
    pub run_id: String,
    /// This machine's time before GitHub was asked.
    pub read_at_epoch_ms: u64,
    /// `None` when GitHub did not answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<PlaybookSeenFacts>,
    /// When that run said yes; `None` until it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yes_at_epoch_ms: Option<u64>,
}

impl PlaybookWatchedRead {
    /// Whether the run knew of `fact`. One that was told that nothing could be
    /// read is taken to know only what happened before it was asked for.
    fn knew(&self, fact: &PlaybookWatchFact) -> bool {
        match &self.seen {
            Some(seen) => seen.contains(fact),
            None => fact.at_epoch_ms != 0 && fact.at_epoch_ms <= self.read_at_epoch_ms,
        }
    }
}

/// Whether the pull request conflicts with its base, as last seen. GitHub
/// gives a conflict no time, so TermLoop keeps when it saw it begin.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PlaybookWatchedConflict {
    #[default]
    NeverSeen,
    Mergeable,
    /// `None` when it was there the first time anybody looked.
    Conflicting {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        since_epoch_ms: Option<u64>,
    },
}

impl PlaybookWatchedConflict {
    /// The conflict as a fact. One of unknown beginning has the time 0, so a
    /// yes nothing was read for always settles it.
    pub fn fact(self) -> Option<PlaybookWatchFact> {
        let Self::Conflicting { since_epoch_ms } = self else {
            return None;
        };
        let since = since_epoch_ms.unwrap_or(0);
        Some(PlaybookWatchFact::new(
            PlaybookWatchReason::new(PlaybookWatchReasonKind::MergeConflict, None),
            &format!("conflict {since}"),
            since,
        ))
    }

    pub fn seen(self, conflicting: bool, now_epoch_ms: u64) -> Self {
        match (self, conflicting) {
            (_, false) => Self::Mergeable,
            (Self::NeverSeen, true) => Self::Conflicting {
                since_epoch_ms: None,
            },
            (Self::Mergeable, true) => Self::Conflicting {
                since_epoch_ms: Some(now_epoch_ms),
            },
            (Self::Conflicting { .. }, true) => self,
        }
    }
}

/// What the watch of one Task's pull request must remember across a restart.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybookPullRequestWatch {
    pub task_id: String,
    #[serde(default)]
    pub conflict: PlaybookWatchedConflict,
    /// What was there when the Task was last taken back: it never is again
    /// for any of it, whoever says the next yes.
    #[serde(default, skip_serializing_if = "PlaybookSeenFacts::is_empty")]
    pub handled: PlaybookSeenFacts,
    /// The latest run of each watched step.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reads: Vec<PlaybookWatchedRead>,
}

impl PlaybookPullRequestWatch {
    pub fn is_valid(&self) -> bool {
        self.handled.is_valid()
            && self.reads.len() <= crate::PLAYBOOK_MILESTONES_MAX
            && self.reads.iter().enumerate().all(|(index, read)| {
                read.seen.as_ref().is_none_or(PlaybookSeenFacts::is_valid)
                    && !self.reads[..index]
                        .iter()
                        .any(|earlier| earlier.milestone_id == read.milestone_id)
            })
    }

    /// Keeps what was read for a new run, in place of its step's earlier one.
    /// Steps that left the Playbook may still have one; the oldest makes room.
    pub fn note_read(&mut self, read: PlaybookWatchedRead) {
        self.reads
            .retain(|known| known.milestone_id != read.milestone_id);
        if self.reads.len() >= crate::PLAYBOOK_MILESTONES_MAX {
            self.reads.remove(0);
        }
        self.reads.push(read);
    }

    /// Ties what was read for `run_id` to the yes that run gave.
    pub fn note_yes(&mut self, milestone_id: &str, run_id: &str, yes_at_epoch_ms: u64) {
        if let Some(read) = self
            .reads
            .iter_mut()
            .find(|read| read.milestone_id == milestone_id && read.run_id == run_id)
        {
            read.yes_at_epoch_ms = Some(yes_at_epoch_ms);
        }
    }

    /// Whether `yes` was given knowing of `fact`. A yes no run of this step
    /// gave settles everything up to the moment it was given.
    fn is_settled(&self, yes: &PlaybookStepProgress, fact: &PlaybookWatchFact) -> bool {
        self.handled.contains(fact)
            || self
                .reads
                .iter()
                .find(|read| {
                    read.milestone_id == yes.milestone_id
                        && read.yes_at_epoch_ms == Some(yes.decided_at_epoch_ms)
                })
                .map_or(fact.at_epoch_ms <= yes.decided_at_epoch_ms, |read| {
                    read.knew(fact)
                })
    }
}

/// Where new facts take a Task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybookWatchReturn {
    /// Its index in the pipeline.
    pub target: usize,
    pub reasons: Vec<PlaybookWatchReason>,
}

impl PlaybookTaskRoute {
    /// The watched steps this Task passed on its way to `standing`, earliest
    /// first.
    fn watched_before<'a>(
        &'a self,
        milestones: &'a [PlaybookMilestone],
        standing: usize,
    ) -> impl Iterator<Item = usize> + 'a {
        // A Task that finished stands at no step: the one it left last is
        // behind it like the others.
        let standing = self.steps_before(&milestones[standing].id).chain(
            self.path
                .last()
                .filter(|last| self.finished && last.milestone_id == milestones[standing].id)
                .map(|last| last.milestone_id.as_str()),
        );
        self.watched_among(milestones, standing)
    }

    fn watched_among<'a>(
        &'a self,
        milestones: &'a [PlaybookMilestone],
        steps: impl Iterator<Item = &'a str> + 'a,
    ) -> impl Iterator<Item = usize> + 'a {
        steps.filter(|id| self.passed(id)).filter_map(|id| {
            milestones
                .iter()
                .position(|step| step.id == id && step.keep_watching)
        })
    }

    /// Whether the pull request of a Task at `standing` is read: a watched
    /// step is behind it, or it stands at one, whose yes needs to know what
    /// was already so.
    pub fn is_watched(&self, milestones: &[PlaybookMilestone], position: PlaybookPosition) -> bool {
        let PlaybookPosition::At(standing) = position else {
            return false;
        };
        milestones[standing].keep_watching
            || self.watched_before(milestones, standing).next().is_some()
    }

    /// Where a Task counts as standing that walked all of these steps while
    /// its pull request is still open: at the last one it took. `None` when it
    /// passed no watched step.
    pub fn watched_from_the_end(&self, milestones: &[PlaybookMilestone]) -> Option<usize> {
        let last = &self.path.last()?.milestone_id;
        self.watched_among(
            milestones,
            self.path.iter().map(|step| step.milestone_id.as_str()),
        )
        .next()?;
        milestones.iter().position(|step| step.id == *last)
    }

    /// The earliest watched step whose yes was given without one of `facts`.
    pub fn watch_return(
        &self,
        milestones: &[PlaybookMilestone],
        answers: &[PlaybookStepProgress],
        standing: usize,
        facts: &[PlaybookWatchFact],
        watch: &PlaybookPullRequestWatch,
    ) -> Option<PlaybookWatchReturn> {
        self.watched_before(milestones, standing)
            .find_map(|target| {
                let step = &milestones[target];
                let yes = answers.iter().find(|answer| {
                    answer.milestone_id == step.id
                        && answer.routine_id == step.routine_id
                        && answer.verdict == PlaybookStepVerdict::Passed
                })?;
                let mut reasons = Vec::<PlaybookWatchReason>::new();
                for fact in facts.iter().filter(|fact| !watch.is_settled(yes, fact)) {
                    if !reasons.iter().any(|known| known.kind == fact.reason.kind) {
                        reasons.push(fact.reason.clone());
                    }
                }
                (!reasons.is_empty()).then_some(PlaybookWatchReturn { target, reasons })
            })
    }

    /// Takes a Task standing at `standing` back to a watched step, which is
    /// judged again with every step after it. Entered too often, the Task
    /// stops instead.
    pub fn return_to_watched(
        &self,
        milestones: &[PlaybookMilestone],
        standing: usize,
        back: &PlaybookWatchReturn,
        entries_max: u32,
        now_epoch_ms: u64,
    ) -> PlaybookRouteMove {
        let step = &milestones[standing];
        let mut route = self.clone();
        let place = route
            .place_of(&step.id)
            .unwrap_or(route.path.len().saturating_sub(1));
        let mut taken = PlaybookExitTaken {
            milestone_id: step.id.clone(),
            milestone_title: step.title.clone(),
            answer: PlaybookStepAnswer::No,
            to: PlaybookExitEnd::Step,
            to_milestone_id: None,
            to_milestone_title: None,
            stop_reason: None,
            watch_reasons: back.reasons.clone(),
            taken_at_epoch_ms: now_epoch_ms,
        };
        let retired = route.enter(place, &milestones[back.target], entries_max, &mut taken);
        route.finished = false;
        route.stopped_on = taken.stop_reason.map(|_| {
            let mut evidence = watch_reasons_text(&back.reasons);
            if let Some(first) = evidence.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            evidence.push('.');
            evidence
        });
        route.last_exit = Some(taken.clone());
        PlaybookRouteMove {
            route,
            taken,
            retired,
        }
    }
}

#[cfg(test)]
mod tests;
