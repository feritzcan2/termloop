//! Following a pull-request Task's change across tracked branches.
//!
//! A Task is one change. When its own pull request merges, the change lands
//! on that pull request's base branch at the host's merge result. A carrier
//! (a merged pull request whose head branch is itself a tracked branch, such
//! as `development` → `master`) then lands every change it carried on its base
//! branch at its own merge result. A change was carried when its landing
//! commit on the carrier's head branch is contained in the carrier's head
//! commit at merge time; the host decides that, so it holds for merge, squash,
//! and rebase merges alike, and needs nothing fetched locally.
//!
//! A Task's own merge also settles which commit its change is: the pull
//! request's head at merge time. When that differs from the head the Task
//! records (a commit pushed and merged between two refreshes), the merged
//! head becomes the Task's head exactly as a new commit on an open pull
//! request would, so a verdict given for the older head stops counting and
//! its step is checked again for the commit that actually landed.
//!
//! A branch that is merged into the next without a pull request is the job of
//! `direct_merge_landing`.
//!
//! Everything here runs inside the source's refresh. What was decided is
//! durable (landings and "not carried" answers), so a repeated refresh asks
//! nothing it already knows, and a provider failure records nothing: the
//! next refresh asks again.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use termloop_domain::{
    DirectMergeAbsence, DirectMergeStart, IssueLinkProvider, PlaybookActionPullRequest,
    PlaybookActionPullRequestState, PullRequestCarrierDecision, TaskLanding,
    TaskSourceConfiguration, TaskSourceProvider, github_pull_request_repository, valid_commit_oid,
};
use termloop_providers::{
    BranchHead, CommitComparison, FollowedPullRequestState, GitHubClient, GitHubRepository,
    MAX_FOLLOWED_PULL_REQUESTS, MergedPullRequest, ProviderFailure, PullRequestOpener,
    TrackedBranchMerges,
};
use termloop_store::PullRequestLandingUpdate;

use super::TaskSourceFailure;
use super::change_path_watch::TrackedMerge;
use super::direct_merge_landing::{DirectMergePlan, observe_direct_merges};
use crate::{CoreError, CoreRuntime, store_error};

/// Most containment questions one refresh asks the host.
pub(crate) const MAX_CONTAINMENT_CHECKS_PER_REFRESH: usize = 20;
/// Places in the followed window kept for pull requests marked closed, so a
/// reopened one is noticed even while many unmarked ones wait.
pub(crate) const MARKED_FOLLOWED_SLOTS_MIN: usize = 4;
const PROVIDER_DEADLINE: Duration = Duration::from_secs(8);

/// One Task the source follows, planned under the core lock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowedTaskChange {
    pub task_id: String,
    /// The Task's own pull request.
    pub number: u64,
    /// `owner/name` as the Task's link spells it.
    pub repository: String,
    pub closed_unmerged: bool,
    /// The head commit the Task records, the one its verdicts are bound to.
    pub head_oid: Option<String>,
    pub landings: Vec<TaskLanding>,
    /// `(base branch, carrier number)` pairs already answered "not carried".
    pub not_carried: Vec<(String, u64)>,
    /// Its developer is needed and not known yet.
    pub needs_developer: bool,
}

impl FollowedTaskChange {
    fn own_landed(&self) -> bool {
        self.landings
            .iter()
            .any(|landing| landing.pull_request_number == Some(self.number))
    }
}

/// What one refresh learned about where its Tasks' changes are.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullRequestLandingObservation {
    pub landings: Vec<TaskLanding>,
    pub carrier_decisions: Vec<PullRequestCarrierDecision>,
    /// `(task_id, head)` for Tasks whose own pull request merged at a head
    /// other than the one the Task records.
    pub merged_heads: Vec<(String, String)>,
    /// Tasks whose own pull request is closed without merging.
    pub closed_unmerged: Vec<String>,
    /// Tasks marked closed whose own pull request is open again.
    pub reopened: Vec<String>,
    /// What merged into the tracked branches lately, as it was listed.
    pub merges: Vec<TrackedMerge>,
    pub direct_merge_starts: Vec<DirectMergeStart>,
    pub direct_merge_absences: Vec<DirectMergeAbsence>,
    /// `(task_id, who)` opened a followed pull request that has merged.
    pub opened_by: Vec<(String, PullRequestOpener)>,
    /// The first provider failure. Whatever it left undecided is asked again
    /// on the next refresh; it never counts as "not carried".
    pub failure: Option<TaskSourceFailure>,
}

/// The host questions a refresh asks. `GitHubClient` answers them; tests use
/// a fake.
pub(crate) trait PullRequestLandingHost {
    fn merges(
        &self,
        repository: &GitHubRepository,
        base_branches: &[String],
        numbers: &[u64],
    ) -> Result<TrackedBranchMerges, ProviderFailure>;

    fn compare(
        &self,
        repository: &GitHubRepository,
        base: &str,
        head: &str,
    ) -> Result<CommitComparison, ProviderFailure>;

    /// Asked only where branches are merged directly; other hosts have none.
    fn branch_heads(
        &self,
        _repository: &GitHubRepository,
        _branches: &[String],
    ) -> Result<Vec<BranchHead>, ProviderFailure> {
        Err(ProviderFailure::ProviderFailure)
    }
}

impl PullRequestLandingHost for GitHubClient {
    fn merges(
        &self,
        repository: &GitHubRepository,
        base_branches: &[String],
        numbers: &[u64],
    ) -> Result<TrackedBranchMerges, ProviderFailure> {
        self.list_tracked_branch_merges(repository, base_branches, numbers, PROVIDER_DEADLINE)
    }

    fn compare(
        &self,
        repository: &GitHubRepository,
        base: &str,
        head: &str,
    ) -> Result<CommitComparison, ProviderFailure> {
        self.compare_commits(repository, base, head, PROVIDER_DEADLINE)
    }

    fn branch_heads(
        &self,
        repository: &GitHubRepository,
        branches: &[String],
    ) -> Result<Vec<BranchHead>, ProviderFailure> {
        self.branch_heads(repository, branches, PROVIDER_DEADLINE)
    }
}

/// What one refresh knows and has learned so far.
pub(super) struct LandingPass {
    pub(super) observation: PullRequestLandingObservation,
    /// By Task, what was known before this refresh included.
    landings: HashMap<String, Vec<TaskLanding>>,
    /// Containment questions left.
    pub(super) budget: usize,
    /// A Task and target branch whose earlier carrier went unanswered: nothing
    /// later may land it first.
    held: HashSet<(String, String)>,
}

impl LandingPass {
    pub(super) fn landings_of(&self, task_id: &str) -> &[TaskLanding] {
        self.landings.get(task_id).map_or(&[], Vec::as_slice)
    }

    pub(super) fn is_held(&self, task_id: &str, branch: &str) -> bool {
        self.held
            .iter()
            .any(|(held, target)| held == task_id && target == branch)
    }

    fn hold(&mut self, task_id: &str, branch: &str) {
        self.held.insert((task_id.to_owned(), branch.to_owned()));
    }

    /// One landing per branch: the first one seen stays.
    pub(super) fn land(&mut self, landing: TaskLanding) {
        let known = self.landings.entry(landing.task_id.clone()).or_default();
        if !known.iter().any(|known| known.branch == landing.branch) {
            known.push(landing.clone());
            self.observation.landings.push(landing);
        }
    }

    pub(super) fn fail(&mut self, failure: ProviderFailure) {
        self.observation
            .failure
            .get_or_insert(super::pull_request::provider_failure(failure));
    }
}

/// A pull request between two tracked branches promotes changes; it is never
/// a change of its own.
pub(super) fn is_carrier_branch(head_branch: &str, tracked_branches: &[String]) -> bool {
    tracked_branches.iter().any(|branch| branch == head_branch)
}

/// Blocking: asks the host. Never call under the core lock.
///
/// `open_numbers` are the pull requests this refresh saw open; they have not
/// merged. `rotation` picks which followed pull requests are asked when more
/// than one request's worth are waiting. `direct` is given, with the time now,
/// where branches are merged into the next without a pull request.
pub(crate) fn observe_landings(
    host: &dyn PullRequestLandingHost,
    repository: &GitHubRepository,
    tracked_branches: &[String],
    followed: &[FollowedTaskChange],
    open_numbers: &HashSet<u64>,
    rotation: usize,
    direct: Option<(&DirectMergePlan, u64)>,
) -> PullRequestLandingObservation {
    let repository_name = format!("{}/{}", repository.owner, repository.name);
    let followed = followed
        .iter()
        .filter(|task| task.repository.eq_ignore_ascii_case(&repository_name))
        .collect::<Vec<_>>();
    let mut pass = LandingPass {
        observation: PullRequestLandingObservation::default(),
        landings: followed
            .iter()
            .map(|task| (task.task_id.clone(), task.landings.clone()))
            .collect(),
        budget: MAX_CONTAINMENT_CHECKS_PER_REFRESH,
        held: HashSet::new(),
    };
    let waiting = followed_window(&followed, open_numbers, rotation);
    let asked = !waiting.is_empty() || followed.iter().any(|task| !task.landings.is_empty());
    let listed = !asked
        || observe_carried(
            host,
            repository,
            tracked_branches,
            &followed,
            &waiting,
            &mut pass,
        );
    // Without the listing a pull request may be what brought a change there.
    if let Some((plan, now)) = direct.filter(|_| listed) {
        observe_direct_merges(
            host,
            repository,
            tracked_branches,
            &followed,
            plan,
            (rotation, now),
            &mut pass,
        );
    }
    pass.observation
}

/// Follows the changes through pull requests. `false` when what merged could
/// not be listed.
fn observe_carried(
    host: &dyn PullRequestLandingHost,
    repository: &GitHubRepository,
    tracked_branches: &[String],
    followed: &[&FollowedTaskChange],
    waiting: &[u64],
    pass: &mut LandingPass,
) -> bool {
    let repository_name = format!("{}/{}", repository.owner, repository.name);
    let merges = match host.merges(repository, tracked_branches, waiting) {
        Ok(merges) => merges,
        Err(failure) => {
            pass.fail(failure);
            return false;
        }
    };
    pass.observation.merges = merges
        .merged
        .iter()
        .map(|merged| TrackedMerge {
            base_branch: merged.base_branch.clone(),
            release: carrier(merged, &repository_name, tracked_branches),
            merged_at_epoch_ms: merged.merged_at_epoch_ms,
        })
        .collect();
    let merged = merges.followed.iter().filter_map(|(_, state)| match state {
        FollowedPullRequestState::Merged(merged) => Some(merged),
        _ => None,
    });
    pass.observation.opened_by = merges
        .merged
        .iter()
        .chain(merged)
        .flat_map(|merged| {
            followed
                .iter()
                .filter(|task| task.needs_developer && task.number == merged.number)
                .filter_map(|task| Some((task.task_id.clone(), merged.opened_by.clone()?)))
        })
        .collect();

    // Rule 1: a Task's own merged pull request lands it on its base branch.
    for (number, state) in &merges.followed {
        for task in followed.iter().filter(|task| task.number == *number) {
            match state {
                FollowedPullRequestState::Merged(merged) => {
                    if valid_commit_oid(&merged.head_oid)
                        && task.head_oid.as_deref() != Some(merged.head_oid.as_str())
                    {
                        pass.observation
                            .merged_heads
                            .push((task.task_id.clone(), merged.head_oid.clone()));
                    }
                    pass.land(merge_landing(task, merged));
                }
                FollowedPullRequestState::ClosedUnmerged if !task.closed_unmerged => {
                    pass.observation.closed_unmerged.push(task.task_id.clone());
                }
                FollowedPullRequestState::Open if task.closed_unmerged => {
                    pass.observation.reopened.push(task.task_id.clone());
                }
                FollowedPullRequestState::ClosedUnmerged
                | FollowedPullRequestState::Open
                | FollowedPullRequestState::Unknown => {}
            }
        }
    }

    // Rule 2: carriers, oldest merge first, so a change carried twice lands
    // at the first carrier and a second hop sees the first hop's landing.
    let mut carriers = merges
        .merged
        .iter()
        .filter(|merged| carrier(merged, &repository_name, tracked_branches))
        .collect::<Vec<_>>();
    carriers.sort_by_key(|merged| (merged.merged_at_epoch_ms, merged.number));
    for merged in carriers {
        for task in followed {
            let task_id = task.task_id.as_str();
            let known = pass.landings_of(task_id);
            if known
                .iter()
                .any(|landing| landing.branch == merged.base_branch)
                || pass.is_held(task_id, &merged.base_branch)
                || task.not_carried.iter().any(|(branch, number)| {
                    *branch == merged.base_branch && *number == merged.number
                })
            {
                continue;
            }
            let Some(source) = known
                .iter()
                .find(|landing| landing.branch == merged.head_branch)
            else {
                continue;
            };
            // A commit that landed after the carrier merged cannot be in
            // the carrier's head.
            if source.landed_at_epoch_ms > merged.merged_at_epoch_ms {
                continue;
            }
            if pass.budget == 0 {
                pass.hold(task_id, &merged.base_branch);
                continue;
            }
            let commit = source.commit_oid.clone();
            pass.budget -= 1;
            match host.compare(repository, &commit, &merged.head_oid) {
                Ok(comparison) if comparison.contains_base() => {
                    pass.land(merge_landing(task, merged));
                }
                Ok(_) => pass
                    .observation
                    .carrier_decisions
                    .push(PullRequestCarrierDecision {
                        task_id: task.task_id.clone(),
                        base_branch: merged.base_branch.clone(),
                        carrier_number: merged.number,
                    }),
                Err(failure) => {
                    pass.fail(failure);
                    pass.hold(task_id, &merged.base_branch);
                }
            }
        }
    }
    true
}

/// Where the merge of a pull request put a change.
fn merge_landing(task: &FollowedTaskChange, merged: &MergedPullRequest) -> TaskLanding {
    TaskLanding {
        task_id: task.task_id.clone(),
        branch: merged.base_branch.clone(),
        commit_oid: merged.merge_commit_oid.clone(),
        pull_request_number: Some(merged.number),
        landed_at_epoch_ms: merged.merged_at_epoch_ms,
        before_followed: false,
    }
}

/// Which of the pull requests a workflow `opened` stand differently now. One
/// that was closed is looked at again only when it is listed as open.
/// Blocking: asks the host. Never call under the core lock.
pub(super) fn observe_opened(
    host: &dyn PullRequestLandingHost,
    repository: &GitHubRepository,
    tracked_branches: &[String],
    opened: &[PlaybookActionPullRequest],
    open_numbers: &HashSet<u64>,
    rotation: usize,
) -> Result<Vec<PlaybookActionPullRequest>, ProviderFailure> {
    use PlaybookActionPullRequestState::{ClosedUnmerged, Merged, Open};
    let slug = format!("{}/{}", repository.owner, repository.name);
    let opened = opened
        .iter()
        .filter(|known| known.repository.eq_ignore_ascii_case(&slug))
        .collect::<Vec<_>>();
    let mut changed = opened
        .iter()
        .filter(|known| known.state == ClosedUnmerged && open_numbers.contains(&known.number))
        .map(|known| PlaybookActionPullRequest {
            state: Open,
            ..(*known).clone()
        })
        .collect::<Vec<_>>();
    let mut gone = opened
        .iter()
        .filter(|known| known.state == Open && !open_numbers.contains(&known.number))
        .map(|known| known.number)
        .collect::<Vec<_>>();
    if gone.len() > MAX_FOLLOWED_PULL_REQUESTS {
        let start = rotation % gone.len();
        gone.rotate_left(start);
        gone.truncate(MAX_FOLLOWED_PULL_REQUESTS);
    }
    if gone.is_empty() {
        return Ok(changed);
    }
    for (number, state) in host.merges(repository, tracked_branches, &gone)?.followed {
        let Some(known) = opened.iter().find(|known| known.number == number) else {
            continue;
        };
        match state {
            FollowedPullRequestState::Merged(merged) => changed.push(PlaybookActionPullRequest {
                state: Merged,
                base_branch: merged.base_branch,
                merge_commit: Some(merged.merge_commit_oid),
                merged_at_epoch_ms: Some(merged.merged_at_epoch_ms),
                ..(*known).clone()
            }),
            FollowedPullRequestState::ClosedUnmerged => changed.push(PlaybookActionPullRequest {
                state: ClosedUnmerged,
                ..(*known).clone()
            }),
            FollowedPullRequestState::Open | FollowedPullRequestState::Unknown => {}
        }
    }
    Ok(changed)
}

/// The pull requests asked about by number: every followed one that has not
/// merged and was not seen open, at most one request's worth. Unmarked ones
/// come first; a few places stay for ones marked closed, so a reopened (and
/// perhaps already merged) pull request is never starved. Each group rotates
/// on its own so every pull request is asked in turn.
fn followed_window(
    followed: &[&FollowedTaskChange],
    open_numbers: &HashSet<u64>,
    rotation: usize,
) -> Vec<u64> {
    let group = |marked: bool| {
        let mut numbers = followed
            .iter()
            .filter(|task| {
                task.closed_unmerged == marked
                    && !task.own_landed()
                    && !open_numbers.contains(&task.number)
            })
            .map(|task| task.number)
            .collect::<Vec<_>>();
        numbers.sort_unstable();
        numbers.dedup();
        numbers
    };
    let take = |mut numbers: Vec<u64>, places: usize| {
        if numbers.len() > places {
            let start = rotation % numbers.len();
            numbers.rotate_left(start);
            numbers.truncate(places);
        }
        numbers
    };
    let unmarked = group(false);
    let marked = group(true);
    let unmarked_places = unmarked
        .len()
        .min(MAX_FOLLOWED_PULL_REQUESTS - marked.len().min(MARKED_FOLLOWED_SLOTS_MIN));
    let marked_places = MAX_FOLLOWED_PULL_REQUESTS - unmarked_places;
    let mut window = take(unmarked, unmarked_places);
    window.extend(take(marked, marked_places));
    // Whose change it is may still be asked after it merged, in the places
    // nothing else needs.
    let mut unknown = followed
        .iter()
        .filter(|task| task.needs_developer && task.own_landed())
        .map(|task| task.number)
        .filter(|number| !window.contains(number) && !open_numbers.contains(number))
        .collect::<Vec<_>>();
    unknown.sort_unstable();
    unknown.dedup();
    let left = MAX_FOLLOWED_PULL_REQUESTS - window.len();
    window.extend(take(unknown, left));
    window
}

/// A merged pull request from one tracked branch into another, whose head
/// branch lives in the source's own repository. A fork is never a carrier.
pub(super) fn carrier(
    merged: &MergedPullRequest,
    repository: &str,
    tracked_branches: &[String],
) -> bool {
    !merged.cross_repository
        && merged.head_repository.eq_ignore_ascii_case(repository)
        && merged.head_branch != merged.base_branch
        && is_carrier_branch(&merged.head_branch, tracked_branches)
        && is_carrier_branch(&merged.base_branch, tracked_branches)
}

impl CoreRuntime {
    /// The Tasks `source` imported from pull requests, with what is already
    /// known about where their changes are. Archived Tasks are not followed.
    pub(super) fn followed_task_changes(
        &self,
        source: &TaskSourceConfiguration,
    ) -> Vec<FollowedTaskChange> {
        if source.provider != TaskSourceProvider::GithubPullRequests {
            return Vec::new();
        }
        self.store
            .issue_links()
            .iter()
            .filter(|link| {
                link.provider == IssueLinkProvider::PullRequest
                    && link.source_id.as_deref() == Some(source.id.as_str())
            })
            .filter(|link| {
                self.store.tasks().iter().any(|task| {
                    task.id == link.task_id
                        && task.project_id == source.project_id
                        && task.archived_at_epoch_ms.is_none()
                })
            })
            .filter_map(|link| {
                Some(FollowedTaskChange {
                    task_id: link.task_id.clone(),
                    number: link.external_id.as_deref()?.parse().ok()?,
                    repository: github_pull_request_repository(link.url.as_deref()?)?.to_owned(),
                    closed_unmerged: link.pull_request_closed_unmerged,
                    head_oid: link.head_oid.clone(),
                    landings: self
                        .store
                        .task_landings()
                        .iter()
                        .filter(|landing| landing.task_id == link.task_id)
                        .cloned()
                        .collect(),
                    not_carried: self
                        .store
                        .pull_request_carrier_decisions()
                        .iter()
                        .filter(|decision| decision.task_id == link.task_id)
                        .map(|decision| (decision.base_branch.clone(), decision.carrier_number))
                        .collect(),
                    needs_developer: self.developer_is_missing(&source.project_id, &link.task_id),
                })
            })
            .collect()
    }

    /// Records what a refresh learned, revalidated against the Tasks the
    /// source still links. `open_external_ids` are the source's pull requests
    /// this refresh saw open: a closed marker on one of them is cleared.
    pub(super) fn apply_pull_request_landings(
        &mut self,
        source: &TaskSourceConfiguration,
        mut observation: Option<PullRequestLandingObservation>,
        open_external_ids: &HashSet<String>,
        now_epoch_ms: u64,
    ) -> Result<(), CoreError> {
        if source.provider != TaskSourceProvider::GithubPullRequests {
            return Ok(());
        }
        // The merged head first: should recording the landing fail, the
        // verdict for the older head is already released, never left
        // standing for a commit nobody checked.
        if let Some(observation) = observation.as_mut() {
            let merged_heads = std::mem::take(&mut observation.merged_heads);
            self.apply_merged_pull_request_heads(source, merged_heads, now_epoch_ms)?;
        }
        self.settle_direct_merge_starts(source)?;
        let direct = self.follows_direct_merges(source);
        let linked = |task_id: &str| {
            self.store.issue_links().iter().find(|link| {
                link.task_id == task_id
                    && link.provider == IssueLinkProvider::PullRequest
                    && link.source_id.as_deref() == Some(source.id.as_str())
            })
        };
        let mut update = PullRequestLandingUpdate::default();
        if let Some(observation) = observation {
            update.landings = observation
                .landings
                .into_iter()
                .filter(|landing| linked(&landing.task_id).is_some())
                // The path may have changed while the host was asked.
                .filter(|landing| direct || landing.pull_request_number.is_some())
                .collect();
            if direct {
                update.direct_merge_starts = observation.direct_merge_starts;
                update.direct_merge_absences = observation
                    .direct_merge_absences
                    .into_iter()
                    .filter(|absence| linked(&absence.task_id).is_some())
                    .collect();
            }
            update.carrier_decisions = observation
                .carrier_decisions
                .into_iter()
                .filter(|decision| linked(&decision.task_id).is_some())
                .collect();
            for task_id in observation.reopened {
                if linked(&task_id).is_some_and(|link| link.pull_request_closed_unmerged) {
                    update.closed_unmerged.push((task_id, false));
                }
            }
            for task_id in observation.closed_unmerged {
                let unlanded = !self
                    .store
                    .task_landings()
                    .iter()
                    .any(|landing| landing.task_id == task_id);
                if linked(&task_id).is_some_and(|link| !link.pull_request_closed_unmerged)
                    && unlanded
                    && !update
                        .closed_unmerged
                        .iter()
                        .any(|(known, _)| *known == task_id)
                {
                    update.closed_unmerged.push((task_id, true));
                }
            }
        }
        for link in self.store.issue_links() {
            if link.pull_request_closed_unmerged
                && !update
                    .closed_unmerged
                    .iter()
                    .any(|(known, _)| *known == link.task_id)
                && link.source_id.as_deref() == Some(source.id.as_str())
                && link
                    .external_id
                    .as_ref()
                    .is_some_and(|id| open_external_ids.contains(id))
            {
                update.closed_unmerged.push((link.task_id.clone(), false));
            }
        }
        if update == PullRequestLandingUpdate::default() {
            return Ok(());
        }
        self.store
            .apply_pull_request_landing_update(&self.write_authority, update)
            .map_err(store_error)?;
        Ok(())
    }

    /// Moves each Task to the head its own pull request merged at, through
    /// the same write and verdict release a new commit on an open pull
    /// request takes. Title and brief stay as they are.
    fn apply_merged_pull_request_heads(
        &mut self,
        source: &TaskSourceConfiguration,
        merged_heads: Vec<(String, String)>,
        now_epoch_ms: u64,
    ) -> Result<(), CoreError> {
        let heads = merged_heads
            .into_iter()
            .filter(|(task_id, _)| {
                self.store.issue_links().iter().any(|link| {
                    link.task_id == *task_id
                        && link.provider == IssueLinkProvider::PullRequest
                        && link.source_id.as_deref() == Some(source.id.as_str())
                })
            })
            .collect();
        self.move_pull_request_task_heads(heads, now_epoch_ms)
    }

    /// The branches a Task's change has reached, oldest landing first.
    pub fn task_landings(&self, task_id: &str) -> Vec<TaskLanding> {
        let mut landings = self
            .store
            .task_landings()
            .iter()
            .filter(|landing| landing.task_id == task_id)
            .cloned()
            .collect::<Vec<_>>();
        landings.sort_by_key(|landing| landing.landed_at_epoch_ms);
        landings
    }
}

#[cfg(test)]
mod tests;
