use std::collections::VecDeque;

use termloop_domain::{
    DirectMergeAbsence, DirectMergeStart, IssueLinkProvider,
    PULL_REQUEST_CARRIER_DECISIONS_PER_TASK_MAX, PullRequestCarrierDecision,
    TASK_LANDINGS_PER_TASK_MAX, TaskLanding,
};

use super::super::{CoreWriteAuthority, CurrentState, Store, StoreError};

/// What one pull-request Task Source refresh learned about where its Tasks'
/// changes are. Applied in one transaction; anything already recorded is
/// skipped, so applying the same update twice writes nothing the second time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullRequestLandingUpdate {
    pub landings: Vec<TaskLanding>,
    pub carrier_decisions: Vec<PullRequestCarrierDecision>,
    /// `(task_id, closed_unmerged)` for pull-request links whose marker
    /// changes.
    pub closed_unmerged: Vec<(String, bool)>,
    /// Branches whose direct merges are followed from now on.
    pub direct_merge_starts: Vec<DirectMergeStart>,
    /// Replaces the answer about an earlier head of the same branch.
    pub direct_merge_absences: Vec<DirectMergeAbsence>,
}

impl Store {
    pub fn task_landings(&self) -> &[TaskLanding] {
        &self.state.task_landings
    }

    pub fn pull_request_carrier_decisions(&self) -> &[PullRequestCarrierDecision] {
        &self.state.pull_request_carrier_decisions
    }

    pub fn direct_merge_starts(&self) -> &[DirectMergeStart] {
        &self.state.direct_merge_starts
    }

    pub fn direct_merge_absences(&self) -> &[DirectMergeAbsence] {
        &self.state.direct_merge_absences
    }

    /// Follows direct merges of `source_id` into `branches` only. Into any
    /// other branch they start anew when they are followed again.
    pub fn keep_direct_merge_starts(
        &mut self,
        _authority: &CoreWriteAuthority,
        source_id: &str,
        branches: &[String],
    ) -> Result<u64, StoreError> {
        let kept = |start: &DirectMergeStart| {
            start.source_id != source_id || branches.contains(&start.branch)
        };
        if self.state.direct_merge_starts.iter().all(kept) {
            return Ok(self.state.revision);
        }
        let previous = self.state.clone();
        self.state.direct_merge_starts.retain(kept);
        let of_source = |task_id: &str| {
            previous
                .issue_links
                .iter()
                .any(|link| link.task_id == task_id && link.source_id.as_deref() == Some(source_id))
        };
        // Without a start, an answer no longer says that the change was
        // missing when it began.
        self.state
            .direct_merge_absences
            .retain(|absence| branches.contains(&absence.branch) || !of_source(&absence.task_id));
        self.commit_or_restore(previous)
    }

    /// Records new landings, carrier answers, and closed markers. A landing
    /// is kept only for a Task with a pull-request link and only once per
    /// branch; a branch the change reached needs no more carrier answers. A
    /// Task with a landing never carries the closed marker.
    pub fn apply_pull_request_landing_update(
        &mut self,
        _authority: &CoreWriteAuthority,
        update: PullRequestLandingUpdate,
    ) -> Result<u64, StoreError> {
        let previous = self.state.clone();
        let mut changed = false;
        for landing in update.landings {
            if !landing.is_valid() || !has_pull_request_link(&self.state, &landing.task_id) {
                self.state = previous;
                return Err(StoreError::ConstraintViolation);
            }
            if self
                .state
                .task_landings
                .iter()
                .any(|known| known.task_id == landing.task_id && known.branch == landing.branch)
            {
                continue;
            }
            if self
                .state
                .task_landings
                .iter()
                .filter(|known| known.task_id == landing.task_id)
                .count()
                >= TASK_LANDINGS_PER_TASK_MAX
            {
                continue;
            }
            self.state
                .pull_request_carrier_decisions
                .retain(|decision| {
                    decision.task_id != landing.task_id || decision.base_branch != landing.branch
                });
            self.state.direct_merge_absences.retain(|absence| {
                absence.task_id != landing.task_id || absence.branch != landing.branch
            });
            // A change that landed was merged after all: it keeps no
            // closed marker.
            for link in self.state.issue_links.iter_mut().filter(|link| {
                link.task_id == landing.task_id && link.provider == IssueLinkProvider::PullRequest
            }) {
                link.pull_request_closed_unmerged = false;
            }
            self.state.task_landings.push(landing);
            changed = true;
        }
        for decision in update.carrier_decisions {
            if !decision.is_valid() || !has_pull_request_link(&self.state, &decision.task_id) {
                self.state = previous;
                return Err(StoreError::ConstraintViolation);
            }
            let reached = self.state.task_landings.iter().any(|landing| {
                landing.task_id == decision.task_id && landing.branch == decision.base_branch
            });
            if reached
                || self
                    .state
                    .pull_request_carrier_decisions
                    .contains(&decision)
            {
                continue;
            }
            let mut for_task = self
                .state
                .pull_request_carrier_decisions
                .iter()
                .enumerate()
                .filter(|(_, known)| known.task_id == decision.task_id)
                .map(|(index, _)| index)
                .collect::<VecDeque<_>>();
            while for_task.len() >= PULL_REQUEST_CARRIER_DECISIONS_PER_TASK_MAX {
                let Some(oldest) = for_task.pop_front() else {
                    break;
                };
                self.state.pull_request_carrier_decisions.remove(oldest);
                for index in &mut for_task {
                    *index -= 1;
                }
            }
            self.state.pull_request_carrier_decisions.push(decision);
            changed = true;
        }
        for start in update.direct_merge_starts {
            let known =
                self.state.direct_merge_starts.iter().any(|known| {
                    known.source_id == start.source_id && known.branch == start.branch
                });
            if !known {
                self.state.direct_merge_starts.push(start);
                changed = true;
            }
        }
        for absence in update.direct_merge_absences {
            let reached = self.state.task_landings.iter().any(|landing| {
                landing.task_id == absence.task_id && landing.branch == absence.branch
            });
            if reached || self.state.direct_merge_absences.contains(&absence) {
                continue;
            }
            self.state
                .direct_merge_absences
                .retain(|known| known.task_id != absence.task_id || known.branch != absence.branch);
            self.state.direct_merge_absences.push(absence);
            changed = true;
        }
        for (task_id, closed_unmerged) in update.closed_unmerged {
            let Some(link) = self.state.issue_links.iter_mut().find(|link| {
                link.task_id == task_id && link.provider == IssueLinkProvider::PullRequest
            }) else {
                self.state = previous;
                return Err(StoreError::NotFound);
            };
            let landed = closed_unmerged
                && self
                    .state
                    .task_landings
                    .iter()
                    .any(|landing| landing.task_id == task_id);
            if !landed && link.pull_request_closed_unmerged != closed_unmerged {
                link.pull_request_closed_unmerged = closed_unmerged;
                changed = true;
            }
        }
        if !changed {
            self.state = previous;
            return Ok(self.state.revision);
        }
        if direct_merge_records_are_invalid(&self.state) {
            self.state = previous;
            return Err(StoreError::ConstraintViolation);
        }
        self.commit_or_restore(previous)
    }
}

/// One start per followed branch of a source, and one answer per branch of a
/// Task with a pull-request link.
pub(crate) fn direct_merge_records_are_invalid(state: &CurrentState) -> bool {
    let starts = &state.direct_merge_starts;
    let absences = &state.direct_merge_absences;
    starts.iter().enumerate().any(|(index, start)| {
        !start.is_valid()
            || !state
                .task_source_configurations
                .iter()
                .any(|source| source.id == start.source_id)
            || starts[index + 1..]
                .iter()
                .any(|other| other.source_id == start.source_id && other.branch == start.branch)
    }) || absences.iter().enumerate().any(|(index, absence)| {
        !absence.is_valid()
            || !has_pull_request_link(state, &absence.task_id)
            || absences[index + 1..]
                .iter()
                .any(|other| other.task_id == absence.task_id && other.branch == absence.branch)
    })
}

pub(super) fn has_pull_request_link(state: &CurrentState, task_id: &str) -> bool {
    state
        .issue_links
        .iter()
        .any(|link| link.task_id == task_id && link.provider == IssueLinkProvider::PullRequest)
}

/// Every landing and carrier answer belongs to a Task with a pull-request
/// link, once per branch (or carrier), within the per-Task bounds.
pub(crate) fn landing_records_are_invalid(state: &CurrentState) -> bool {
    let landings = &state.task_landings;
    let decisions = &state.pull_request_carrier_decisions;
    landings.iter().enumerate().any(|(index, landing)| {
        !landing.is_valid()
            || !has_pull_request_link(state, &landing.task_id)
            || landings[index + 1..]
                .iter()
                .any(|other| other.task_id == landing.task_id && other.branch == landing.branch)
            || landings
                .iter()
                .filter(|other| other.task_id == landing.task_id)
                .count()
                > TASK_LANDINGS_PER_TASK_MAX
    }) || decisions.iter().enumerate().any(|(index, decision)| {
        !decision.is_valid()
            || !has_pull_request_link(state, &decision.task_id)
            || decisions[index + 1..].contains(decision)
            || decisions
                .iter()
                .filter(|other| other.task_id == decision.task_id)
                .count()
                > PULL_REQUEST_CARRIER_DECISIONS_PER_TASK_MAX
    }) || state.issue_links.iter().any(|link| {
        link.pull_request_closed_unmerged
            && (link.provider != IssueLinkProvider::PullRequest
                || landings
                    .iter()
                    .any(|landing| landing.task_id == link.task_id))
    })
}
