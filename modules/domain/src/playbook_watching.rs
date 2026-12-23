//! Watching a pull request after a step said yes to it.
//!
//! A step with `keep_watching` is about something that can stop being true
//! while the change waits at a later step: CI turns red, the base branch moves
//! into a conflict, a reviewer comments. TermLoop reads those facts itself,
//! and one that appeared after the yes takes the Task back to that step as an
//! exit, so the entry limit counts it like any other.
//!
//! Every fact has a time. It counts only when it is later than the yes and
//! than the last fact the Task was already moved for.

use crate::{
    PlaybookExitEnd, PlaybookExitTaken, PlaybookMilestone, PlaybookPosition, PlaybookRouteMove,
    PlaybookStepAnswer, PlaybookStepProgress, PlaybookStepVerdict, PlaybookTaskRoute,
};

const DETAIL_MAX_BYTES: usize = 120;
/// One per kind.
const REASONS_MAX: usize = 4;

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

/// One thing seen on a pull request, and when it became so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybookWatchFact {
    pub reason: PlaybookWatchReason,
    pub at_epoch_ms: u64,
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
    /// The latest fact the Task was moved for. GitHub's clock may run ahead of
    /// this one, so a later yes alone does not settle it.
    #[serde(default)]
    pub handled_until_epoch_ms: u64,
}

/// Where new facts take a Task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybookWatchReturn {
    /// Its index in the pipeline.
    pub target: usize,
    pub reasons: Vec<PlaybookWatchReason>,
    /// The latest of the facts behind `reasons`.
    pub latest_fact_at_epoch_ms: u64,
}

impl PlaybookTaskRoute {
    /// The watched steps this Task passed on its way to `standing`, earliest
    /// first.
    fn watched_before<'a>(
        &'a self,
        milestones: &'a [PlaybookMilestone],
        standing: usize,
    ) -> impl Iterator<Item = usize> + 'a {
        self.steps_before(&milestones[standing].id)
            .filter(|id| self.passed(id))
            .filter_map(|id| {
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

    /// The earliest watched step whose yes one of `facts` came after.
    pub fn watch_return(
        &self,
        milestones: &[PlaybookMilestone],
        answers: &[PlaybookStepProgress],
        standing: usize,
        facts: &[PlaybookWatchFact],
        handled_until_epoch_ms: u64,
    ) -> Option<PlaybookWatchReturn> {
        self.watched_before(milestones, standing)
            .find_map(|target| {
                let step = &milestones[target];
                let yes = answers.iter().find(|answer| {
                    answer.milestone_id == step.id
                        && answer.routine_id == step.routine_id
                        && answer.verdict == PlaybookStepVerdict::Passed
                })?;
                let settled = yes.decided_at_epoch_ms.max(handled_until_epoch_ms);
                let mut reasons = Vec::<PlaybookWatchReason>::new();
                let mut latest = None;
                for fact in facts.iter().filter(|fact| fact.at_epoch_ms > settled) {
                    latest = latest.max(Some(fact.at_epoch_ms));
                    if !reasons.iter().any(|known| known.kind == fact.reason.kind) {
                        reasons.push(fact.reason.clone());
                    }
                }
                Some(PlaybookWatchReturn {
                    target,
                    reasons,
                    latest_fact_at_epoch_ms: latest?,
                })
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
