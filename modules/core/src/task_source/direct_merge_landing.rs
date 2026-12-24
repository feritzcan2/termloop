//! Changes that people take to the next tracked branch by merging the one
//! before it, without a pull request.
//!
//! Followed only while the Project's path is `directMerge`. A change that is
//! on one tracked branch is on the next as soon as that branch's head contains
//! it, whether it was merged or fast-forwarded; the host says so, and nothing
//! is fetched. The commits asked for are the ones a pull request landed, since
//! a direct merge moves those very commits on.
//!
//! - The first head read of a branch is kept. What that head contains was
//!   there before anybody followed it, and its line is not walked for it.
//! - An answer counts for the head it was asked for. The same head is never
//!   asked about twice; the next one is.
//! - The landing is recorded at the head the change was found in, not at the
//!   first commit that contains it: the host would have to list the history
//!   for that. Its time is that head's commit time, moved to after the last
//!   look that did not find the change, because a fast-forward keeps the times
//!   of old commits.
//! - A pull request that carries a change is looked for first and wins.

use std::collections::VecDeque;

use termloop_domain::{
    DirectMergeAbsence, DirectMergeStart, PlaybookChangePath, TaskLanding, TaskSourceConfiguration,
};
use termloop_providers::{BranchHead, GitHubRepository};

use super::pull_request_landing::{FollowedTaskChange, LandingPass, PullRequestLandingHost};
use crate::{CoreError, CoreRuntime, store_error};

/// What is already known about one source's direct merges, read under the core
/// lock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DirectMergePlan {
    source_id: String,
    starts: Vec<DirectMergeStart>,
    absences: Vec<DirectMergeAbsence>,
}

impl DirectMergePlan {
    fn absence(&self, task_id: &str, branch: &str) -> Option<&DirectMergeAbsence> {
        self.absences
            .iter()
            .find(|absence| absence.task_id == task_id && absence.branch == branch)
    }
}

/// A change that may have gone on to `tracked_branches[to]`.
#[derive(Clone, Copy)]
struct Hop<'a> {
    task: &'a FollowedTaskChange,
    to: usize,
    /// When it reached the branch before.
    since: u64,
    /// When it was last looked for; zero if never.
    asked_at: u64,
}

/// One question for the host, and the landing a yes stands for.
struct Question {
    commit: String,
    landing: TaskLanding,
}

/// Blocking: asks the host. Never call under the core lock.
pub(super) fn observe_direct_merges(
    host: &dyn PullRequestLandingHost,
    repository: &GitHubRepository,
    tracked_branches: &[String],
    followed: &[&FollowedTaskChange],
    plan: &DirectMergePlan,
    (rotation, now): (usize, u64),
    pass: &mut LandingPass,
) {
    let Some((_, later)) = tracked_branches
        .split_first()
        .filter(|(_, l)| !l.is_empty())
    else {
        return;
    };
    let mut waiting = followed
        .iter()
        .flat_map(|task| (1..tracked_branches.len()).map(move |to| (*task, to)))
        .filter_map(|(task, to)| hop(tracked_branches, plan, pass, task, to))
        .collect::<Vec<_>>();
    let mut starts = plan.starts.clone();
    let unread = |branch: &String| !starts.iter().any(|start| start.branch == *branch);
    if waiting.is_empty() && !later.iter().any(unread) {
        return;
    }
    let heads = match host.branch_heads(repository, later) {
        Ok(heads) => heads,
        Err(failure) => {
            pass.fail(failure);
            return;
        }
    };
    for head in &heads {
        if !starts.iter().any(|start| start.branch == head.branch) {
            let start = DirectMergeStart {
                source_id: plan.source_id.clone(),
                branch: head.branch.clone(),
                head_oid: head.oid.clone(),
                committed_at_epoch_ms: head.committed_at_epoch_ms,
                since_epoch_ms: now,
            };
            starts.push(start.clone());
            pass.observation.direct_merge_starts.push(start);
        }
    }
    let ask = |pass: &LandingPass, hop: &Hop<'_>| {
        question(tracked_branches, plan, pass, &starts, &heads, hop, now)
    };
    waiting.retain(|hop| ask(pass, hop).is_some());
    let mut queue = VecDeque::from(in_turn(waiting, pass.budget, rotation));
    while let Some(hop) = queue.pop_front() {
        if pass.budget == 0 {
            return;
        }
        let Some(Question { commit, landing }) = ask(pass, &hop) else {
            continue;
        };
        pass.budget -= 1;
        match host.compare(repository, &commit, &landing.commit_oid) {
            Ok(comparison) if comparison.contains_base() => {
                pass.land(landing);
                queue.extend(self::hop(
                    tracked_branches,
                    plan,
                    pass,
                    hop.task,
                    hop.to + 1,
                ));
            }
            Ok(_) => pass
                .observation
                .direct_merge_absences
                .push(DirectMergeAbsence {
                    task_id: landing.task_id,
                    branch: landing.branch,
                    head_oid: landing.commit_oid,
                    asked_at_epoch_ms: now,
                }),
            Err(failure) => pass.fail(failure),
        }
    }
}

/// `None` unless the change is on the branch before `to` and not on `to`, as
/// far as anybody knows. One a carrier may still turn out to have brought
/// there is left to that carrier.
fn hop<'a>(
    tracked_branches: &[String],
    plan: &DirectMergePlan,
    pass: &LandingPass,
    task: &'a FollowedTaskChange,
    to: usize,
) -> Option<Hop<'a>> {
    let branch = tracked_branches.get(to)?;
    let known = pass.landings_of(&task.task_id);
    let before = known
        .iter()
        .find(|landing| landing.branch == tracked_branches[to - 1])?;
    (!known.iter().any(|landing| landing.branch == *branch) && !pass.is_held(&task.task_id, branch))
        .then(|| Hop {
            task,
            to,
            since: before.landed_at_epoch_ms,
            asked_at: plan
                .absence(&task.task_id, branch)
                .map_or(0, |absence| absence.asked_at_epoch_ms),
        })
}

/// What to ask about a hop now. `None` when the answer is known or the branch
/// does not exist.
fn question(
    tracked_branches: &[String],
    plan: &DirectMergePlan,
    pass: &LandingPass,
    starts: &[DirectMergeStart],
    heads: &[BranchHead],
    hop: &Hop<'_>,
    now: u64,
) -> Option<Question> {
    let task_id = &hop.task.task_id;
    let branch = &tracked_branches[hop.to];
    let start = starts.iter().find(|start| start.branch == *branch)?;
    let head = heads.iter().find(|head| head.branch == *branch)?;
    let absence = plan.absence(task_id, branch);
    // One that could have been there from the start is looked for there first.
    let from_start =
        absence.is_none() && (hop.since <= start.since_epoch_ms || head.oid == start.head_oid);
    let head_oid = if from_start {
        &start.head_oid
    } else {
        &head.oid
    };
    if absence.is_some_and(|absence| absence.head_oid == *head_oid) {
        return None;
    }
    let at = if from_start {
        start.committed_at_epoch_ms.min(start.since_epoch_ms)
    } else {
        head.committed_at_epoch_ms
            .min(now)
            .max(absence.map_or(0, |absence| absence.asked_at_epoch_ms + 1))
    };
    let commits = TaskLanding::with_commits_of(
        pass.landings_of(task_id).iter(),
        &tracked_branches[hop.to - 1],
    )?;
    Some(Question {
        commit: commits.commit_oid.clone(),
        landing: TaskLanding {
            task_id: task_id.clone(),
            branch: branch.clone(),
            commit_oid: head_oid.clone(),
            pull_request_number: None,
            landed_at_epoch_ms: at.max(hop.since),
            before_followed: from_start,
        },
    })
}

/// The newest changes first. When there are more than can be asked, every
/// second place goes to the one that waits longest, so that a branch that
/// moves all the time never leaves the older ones behind.
fn in_turn(mut hops: Vec<Hop<'_>>, places: usize, rotation: usize) -> Vec<Hop<'_>> {
    hops.sort_by_key(|hop| std::cmp::Reverse(hop.since));
    if hops.len() <= places {
        return hops;
    }
    let mut longest = hops.clone();
    let start = rotation % longest.len();
    longest.rotate_left(start);
    longest.sort_by_key(|hop| hop.asked_at);
    let mut turns = Vec::<Hop<'_>>::with_capacity(places);
    for hop in hops.into_iter().zip(longest).flat_map(<[_; 2]>::from) {
        if turns.len() == places {
            break;
        }
        if !turns
            .iter()
            .any(|known| known.task.task_id == hop.task.task_id && known.to == hop.to)
        {
            turns.push(hop);
        }
    }
    turns
}

impl CoreRuntime {
    /// `None` unless people merge this Project's branches directly.
    pub(super) fn direct_merge_plan(
        &self,
        source: &TaskSourceConfiguration,
    ) -> Option<DirectMergePlan> {
        self.follows_direct_merges(source).then(|| DirectMergePlan {
            source_id: source.id.clone(),
            starts: self
                .store
                .direct_merge_starts()
                .iter()
                .filter(|start| start.source_id == source.id)
                .cloned()
                .collect(),
            absences: self.store.direct_merge_absences().to_vec(),
        })
    }

    pub(super) fn follows_direct_merges(&self, source: &TaskSourceConfiguration) -> bool {
        source.tracked_branches.len() > 1
            && self.change_path_of(&source.project_id) == Some(PlaybookChangePath::DirectMerge)
    }

    /// Forgets where a branch stood once its direct merges are not followed
    /// any more: choosing the path again begins anew.
    pub(super) fn settle_direct_merge_starts(
        &mut self,
        source: &TaskSourceConfiguration,
    ) -> Result<(), CoreError> {
        let later = if self.follows_direct_merges(source) {
            &source.tracked_branches[1..]
        } else {
            &[]
        };
        self.store
            .keep_direct_merge_starts(&self.write_authority, &source.id, later)
            .map_err(store_error)?;
        Ok(())
    }

    /// The commit a pull request landed the change with, when it is on
    /// `branch` at `commit` by a direct merge. That commit may hold others
    /// that came later.
    pub(crate) fn change_in_direct_merge(
        &self,
        task_id: &str,
        branch: &str,
        commit: &str,
    ) -> Option<String> {
        let landings = self
            .store
            .task_landings()
            .iter()
            .filter(|landing| landing.task_id == task_id);
        landings.clone().find(|landing| {
            landing.branch == branch
                && landing.pull_request_number.is_none()
                && landing.commit_oid == commit
        })?;
        TaskLanding::with_commits_of(landings, branch).map(|landing| landing.commit_oid.clone())
    }
}

#[cfg(test)]
mod tests;
