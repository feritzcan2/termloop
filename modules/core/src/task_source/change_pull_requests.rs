//! Each change in its own pull request to the next branch.
//!
//! When the Project's Playbook says `pullRequestPerChange`, a trusted pull
//! request to a later tracked branch that is recognised as a change a Task
//! already follows joins that Task instead of becoming one. Recognising is
//! the `matching` module's; this one plans it, records what it found, and
//! lands a change on its next branch once its later pull request merged and
//! is proven to be the same change. What the code cannot prove, one agent run
//! compares (see `playbook_evaluation::change_comparison`).

use std::collections::HashSet;

use serde_json::{Value, json};
use termloop_domain::{
    ChangeComparison, ChangeProof, ChangePullRequestState, IssueLinkProvider, PlaybookChangePath,
    TaskChangePullRequest, TaskLanding, TaskSourceConfiguration, UnmatchedChangePullRequest,
    github_pull_request_repository,
};
use termloop_store::{ChangePullRequestUpdate, PullRequestLandingUpdate};

use crate::{CoreError, CoreRuntime, store_error};

mod evidence;
mod history;
mod matching;
mod reads;
mod releases;

pub(super) use evidence::tickets_in;
pub use history::ChangeHistoryCount;
pub use matching::ChangePullRequestObservation;
pub(super) use matching::{ChangeMatchPlan, FirstChange, ListedPullRequest, Matching};
pub(super) use reads::ChangeReadCache;
pub(super) use releases::{ListedRelease, observe_releases};
pub use releases::{ReleasePullRequest, ReleasePullRequestObservation};

/// The two commits a comparison is about.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangePair {
    pub first_number: u64,
    pub first_head_oid: String,
    pub second_number: u64,
    pub second_head_oid: String,
    pub target_branch: String,
}

/// Where a Task's change stands on its way to a branch, as far as its later
/// pull requests say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LaterPullRequest {
    /// The Playbook or the Task has none that matters here.
    None,
    /// Proven to be the change; `merged` says whether it already merged.
    Proven {
        number: u64,
        merged: bool,
    },
    /// A new commit arrived and nothing was computed for it yet.
    Unread {
        number: u64,
    },
    NeedsComparison(ChangePair),
    Compared {
        number: u64,
        comparison: ChangeComparison,
    },
    Reverted {
        number: u64,
        by: u64,
    },
}

impl CoreRuntime {
    pub(super) fn change_path_of(&self, project_id: &str) -> Option<PlaybookChangePath> {
        self.store.playbook_for_project(project_id)?.change_path
    }

    /// What recognising later pull requests needs, or `None` when the
    /// Project does not work this way.
    pub(crate) fn change_match_plan(
        &self,
        source: &TaskSourceConfiguration,
    ) -> Option<ChangeMatchPlan> {
        if self.change_path_of(&source.project_id) != Some(PlaybookChangePath::PullRequestPerChange)
            || source.tracked_branches.len() < 2
        {
            return None;
        }
        let mut plan = ChangeMatchPlan {
            settled_numbers: source
                .ignored_external_ids
                .iter()
                .filter_map(|id| id.parse().ok())
                .collect(),
            cache: self.task_source_runtime.change_reads.clone(),
            ..Default::default()
        };
        // One a workflow opened is a change of its own, however much it says
        // about the one it is for.
        plan.settled_numbers.extend(
            self.store
                .playbook_action_runs()
                .iter()
                .filter(|run| run.project_id == source.project_id)
                .filter_map(|run| run.pull_request.as_ref())
                .map(|opened| opened.number),
        );
        for link in self.store.issue_links().iter().filter(|link| {
            link.provider == IssueLinkProvider::PullRequest
                && link.source_id.as_deref() == Some(source.id.as_str())
        }) {
            let Some(number) = link.external_id.as_deref().and_then(|id| id.parse().ok()) else {
                continue;
            };
            plan.settled_numbers.insert(number);
            let known = self
                .store
                .task_change_pull_requests()
                .iter()
                .filter(|record| record.task_id == link.task_id);
            // An archived change is over: it takes no new pull request, and
            // the ones it has do not become changes of their own.
            let archived = !self.store.tasks().iter().any(|task| {
                task.id == link.task_id
                    && task.project_id == source.project_id
                    && task.archived_at_epoch_ms.is_none()
            });
            if archived {
                plan.settled_numbers
                    .extend(known.map(|record| record.number));
                continue;
            }
            plan.known.extend(known.cloned());
            if link.pull_request_closed_unmerged {
                continue;
            }
            plan.firsts.push(FirstChange {
                task_id: Some(link.task_id.clone()),
                number,
                head_oid: link.head_oid.clone(),
                merged: self.own_landing(&link.task_id, number).is_some(),
            });
        }
        Some(plan)
    }

    fn own_landing(&self, task_id: &str, number: u64) -> Option<&TaskLanding> {
        self.store.task_landings().iter().find(|landing| {
            landing.task_id == task_id && landing.pull_request_number == Some(number)
        })
    }

    /// The Task of the source's Project that `external_id` is a later pull
    /// request of.
    pub(super) fn task_of_change_pull_request(
        &self,
        source: &TaskSourceConfiguration,
        external_id: &str,
    ) -> Option<&termloop_domain::TaskRecord> {
        if source.provider != termloop_domain::TaskSourceProvider::GithubPullRequests {
            return None;
        }
        let number = external_id.parse::<u64>().ok()?;
        self.store
            .task_change_pull_requests()
            .iter()
            .filter(|record| record.number == number)
            .filter(|record| {
                self.store.issue_links().iter().any(|link| {
                    link.task_id == record.task_id
                        && link.source_id.as_deref() == Some(source.id.as_str())
                })
            })
            .find_map(|record| {
                self.store
                    .tasks()
                    .iter()
                    .find(|task| task.id == record.task_id && task.project_id == source.project_id)
            })
    }

    /// Records what a refresh found, revalidated against the Tasks the source
    /// still follows, then lands and takes back what follows from it.
    pub(super) fn apply_change_pull_requests(
        &mut self,
        source: &TaskSourceConfiguration,
        observation: ChangePullRequestObservation,
        now_epoch_ms: u64,
    ) -> Result<(), CoreError> {
        // The setting, a Task, or a comparison may have changed meanwhile.
        let Some(plan) = self.change_match_plan(source) else {
            return Ok(());
        };
        let followed = plan
            .firsts
            .iter()
            .filter_map(|first| first.task_id.as_deref())
            .chain(plan.known.iter().map(|record| record.task_id.as_str()))
            .collect::<HashSet<_>>();
        let pull_requests = observation
            .pull_requests
            .into_iter()
            .filter(|record| {
                followed.contains(record.task_id.as_str())
                    && !plan.settled_numbers.contains(&record.number)
            })
            .map(|mut record| {
                record.comparison = plan
                    .known
                    .iter()
                    .find(|known| known.task_id == record.task_id && known.number == record.number)
                    .and_then(|known| known.comparison.clone());
                record
            })
            .collect::<Vec<_>>();
        let changed = pull_requests
            .iter()
            .map(|record| record.task_id.clone())
            .collect::<Vec<_>>();
        let reverted = pull_requests
            .iter()
            .filter_map(|record| {
                let by = record.reverted_by_number?;
                self.own_landing(&record.task_id, record.number)
                    .map(|landing| {
                        (
                            record.task_id.clone(),
                            record.number,
                            landing.branch.clone(),
                            by,
                        )
                    })
            })
            .collect::<Vec<_>>();
        // Undecided ones keep what was known about them until they are.
        let mut unmatched = self
            .store
            .unmatched_change_pull_requests()
            .iter()
            .filter(|known| {
                known.source_id == source.id && observation.undecided.contains(&known.number)
            })
            .cloned()
            .collect::<Vec<_>>();
        unmatched.extend(
            observation
                .unmatched
                .into_iter()
                .map(|(number, head_oid, task_ids)| UnmatchedChangePullRequest {
                    source_id: source.id.clone(),
                    number,
                    head_oid,
                    task_ids,
                }),
        );
        // The newest reason of one that got a Task of its own stays with it.
        for known in self.store.unmatched_change_pull_requests() {
            if known.source_id == source.id
                && plan.settled_numbers.contains(&known.number)
                && !unmatched.iter().any(|next| next.number == known.number)
            {
                unmatched.push(known.clone());
            }
        }
        unmatched.sort_by_key(|record| std::cmp::Reverse(record.number));
        unmatched.truncate(termloop_domain::UNMATCHED_CHANGE_PULL_REQUESTS_PER_SOURCE_MAX);
        self.store
            .apply_change_pull_request_update(
                &self.write_authority,
                ChangePullRequestUpdate {
                    pull_requests,
                    unmatched: Some((source.id.clone(), unmatched)),
                    withdrawn_landings: reverted
                        .iter()
                        .map(|(task_id, number, ..)| (task_id.clone(), *number))
                        .collect(),
                },
            )
            .map_err(store_error)?;
        for (task_id, number, branch, by) in reverted {
            self.reopen_reached_branch(
                &task_id,
                &branch,
                format!("PR #{by} took PR #{number} back from {branch}, so the change is no longer there."),
                now_epoch_ms,
            )?;
        }
        self.settle_change_landings()?;
        // What changed may be what a step waits for.
        self.nudge_playbook_steps(&changed, now_epoch_ms);
        Ok(())
    }

    /// Lands every change whose later pull request merged and is proven, once
    /// its own pull request merged and so has its last commit. Derived from
    /// what is recorded, so asking again changes nothing.
    pub(crate) fn settle_change_landings(&mut self) -> Result<(), CoreError> {
        let landings = self
            .store
            .task_change_pull_requests()
            .iter()
            .filter(|record| {
                record.state == ChangePullRequestState::Merged
                    && record.is_live()
                    && record.is_proven(self.pull_request_task_head_oid(&record.task_id))
                    && self.store.tasks().iter().any(|task| {
                        task.id == record.task_id
                            && task.archived_at_epoch_ms.is_none()
                            && self.change_path_of(&task.project_id)
                                == Some(PlaybookChangePath::PullRequestPerChange)
                    })
                    && self
                        .own_pull_request_number(&record.task_id)
                        .is_some_and(|own| self.own_landing(&record.task_id, own).is_some())
                    && !self.store.task_landings().iter().any(|landing| {
                        landing.task_id == record.task_id && landing.branch == record.target_branch
                    })
            })
            .filter_map(|record| {
                Some(TaskLanding {
                    task_id: record.task_id.clone(),
                    branch: record.target_branch.clone(),
                    commit_oid: record.merge_commit_oid.clone()?,
                    pull_request_number: Some(record.number),
                    landed_at_epoch_ms: record.merged_at_epoch_ms?,
                    before_followed: false,
                })
            })
            .collect::<Vec<_>>();
        if landings.is_empty() {
            return Ok(());
        }
        self.store
            .apply_pull_request_landing_update(
                &self.write_authority,
                PullRequestLandingUpdate {
                    landings,
                    ..Default::default()
                },
            )
            .map_err(store_error)?;
        Ok(())
    }

    pub(crate) fn own_pull_request_number(&self, task_id: &str) -> Option<u64> {
        self.store
            .issue_links()
            .iter()
            .find(|link| link.task_id == task_id && link.provider == IssueLinkProvider::PullRequest)
            .and_then(|link| link.external_id.as_deref()?.parse().ok())
    }

    /// The branch the Task's own pull request leads to, when that is a later
    /// one than `branch` and the change is not on `branch` as far as
    /// anybody saw. It was brought there before it was followed here, or never
    /// goes there: no merge into `branch` is left to wait for.
    pub(crate) fn pull_request_past_branch(&self, task_id: &str, branch: &str) -> Option<String> {
        let link = self.store.issue_links().iter().find(|link| {
            link.task_id == task_id && link.provider == IssueLinkProvider::PullRequest
        })?;
        let source = self
            .store
            .task_source_configurations()
            .iter()
            .find(|source| link.source_id.as_deref() == Some(source.id.as_str()))?;
        if self.change_path_of(&source.project_id) != Some(PlaybookChangePath::PullRequestPerChange)
            || self
                .store
                .task_landings()
                .iter()
                .any(|landing| landing.task_id == task_id && landing.branch == branch)
        {
            return None;
        }
        let external_id = link.external_id.as_deref()?;
        let number = external_id.parse().ok()?;
        // Once merged it is no longer among the open ones.
        let target = match self.own_landing(task_id, number) {
            Some(landing) => landing.branch.as_str(),
            None => self
                .task_source_runtime
                .entries
                .get(&source.id)?
                .candidates
                .iter()
                .find(|observed| observed.candidate.external_id == external_id)?
                .candidate
                .pull_request
                .as_ref()?
                .base_branch
                .as_str(),
        };
        let place = |name: &str| {
            source
                .tracked_branches
                .iter()
                .position(|known| known == name)
        };
        (place(branch)? < place(target)?).then(|| target.to_owned())
    }

    /// The later pull request that decides whether the change of `task_id`
    /// reaches `branch`. One that is proven wins, then one nobody compared
    /// yet; a merged one comes before an open one, and a newer before an
    /// older.
    pub(crate) fn later_pull_request(&self, task_id: &str, branch: &str) -> LaterPullRequest {
        let per_change = self
            .store
            .tasks()
            .iter()
            .find(|task| task.id == task_id)
            .and_then(|task| self.change_path_of(&task.project_id))
            == Some(PlaybookChangePath::PullRequestPerChange);
        let Some(own) = self.own_pull_request_number(task_id).filter(|_| per_change) else {
            return LaterPullRequest::None;
        };
        let first_head = self.pull_request_task_head_oid(task_id);
        let mut records = self
            .store
            .task_change_pull_requests()
            .iter()
            .filter(|record| record.task_id == task_id && record.target_branch == branch)
            .collect::<Vec<_>>();
        records.sort_by_key(|record| {
            std::cmp::Reverse((
                record.state == ChangePullRequestState::Merged,
                record.number,
            ))
        });
        let live = || records.iter().filter(|record| record.is_live());
        if let Some(record) = live().find(|record| record.is_proven(first_head)) {
            return LaterPullRequest::Proven {
                number: record.number,
                merged: record.state == ChangePullRequestState::Merged,
            };
        }
        if let Some((record, first_head)) = live()
            .find(|record| record.proof(first_head) == ChangeProof::NeedsComparison)
            .zip(first_head)
        {
            return LaterPullRequest::NeedsComparison(ChangePair {
                first_number: own,
                first_head_oid: first_head.to_owned(),
                second_number: record.number,
                second_head_oid: record.head_oid.clone(),
                target_branch: branch.to_owned(),
            });
        }
        if let Some(record) = live().next() {
            return match record.proof(first_head) {
                ChangeProof::Compared(comparison) => LaterPullRequest::Compared {
                    number: record.number,
                    comparison: comparison.clone(),
                },
                _ => LaterPullRequest::Unread {
                    number: record.number,
                },
            };
        }
        records
            .iter()
            .find_map(|record| {
                Some(LaterPullRequest::Reverted {
                    number: record.number,
                    by: record.reverted_by_number?,
                })
            })
            .unwrap_or(LaterPullRequest::None)
    }

    /// When a later pull request that may have brought the change of `task_id`
    /// to `branch` merged, while an agent or a person still has to say whether
    /// it did. Like a landing it counts only once the change's own pull request
    /// merged.
    pub(crate) fn merged_undecided_change(&self, task_id: &str, branch: &str) -> Option<u64> {
        let number = match self.later_pull_request(task_id, branch) {
            LaterPullRequest::NeedsComparison(pair) => pair.second_number,
            LaterPullRequest::Compared { number, .. } => number,
            LaterPullRequest::None
            | LaterPullRequest::Proven { .. }
            | LaterPullRequest::Unread { .. }
            | LaterPullRequest::Reverted { .. } => return None,
        };
        let own = self.own_pull_request_number(task_id)?;
        self.own_landing(task_id, own)?;
        self.store
            .task_change_pull_requests()
            .iter()
            .find(|record| {
                record.task_id == task_id
                    && record.number == number
                    && record.target_branch == branch
                    && record.state == ChangePullRequestState::Merged
            })?
            .merged_at_epoch_ms
    }

    /// Keeps what an agent found for exactly this pair and lands the change
    /// when that proves it. Refused when either head has moved since.
    pub(crate) fn record_change_comparison(
        &mut self,
        task_id: &str,
        pair: &ChangePair,
        result: termloop_domain::ChangeComparisonResult,
        evidence: String,
        now_epoch_ms: u64,
    ) -> Result<(), CoreError> {
        if self.later_pull_request(task_id, &pair.target_branch)
            != LaterPullRequest::NeedsComparison(pair.clone())
        {
            return Err(CoreError::TrackerReportStale);
        }
        let mut record = self
            .store
            .task_change_pull_requests()
            .iter()
            .find(|record| record.task_id == task_id && record.number == pair.second_number)
            .cloned()
            .ok_or(CoreError::TrackerReportStale)?;
        record.comparison = Some(ChangeComparison {
            first_head_oid: pair.first_head_oid.clone(),
            second_head_oid: pair.second_head_oid.clone(),
            result,
            evidence,
            compared_at_epoch_ms: now_epoch_ms,
        });
        self.store
            .apply_change_pull_request_update(
                &self.write_authority,
                ChangePullRequestUpdate {
                    pull_requests: vec![record],
                    ..Default::default()
                },
            )
            .map_err(store_error)?;
        self.settle_change_landings()
    }

    /// The commit the later pull request of `pair` merged as, when it did.
    pub(crate) fn change_pair_merged_as(&self, task_id: &str, pair: &ChangePair) -> Option<String> {
        self.store
            .task_change_pull_requests()
            .iter()
            .find(|record| record.task_id == task_id && record.number == pair.second_number)
            .and_then(|record| record.merge_commit_oid.clone())
    }

    /// `change_pull_requests` of a Task, or `None` when it has none.
    pub(crate) fn change_pull_requests_json(&self, task_id: &str) -> Option<Value> {
        let first_head = self.pull_request_task_head_oid(task_id);
        let own_url = self
            .store
            .issue_links()
            .iter()
            .find(|link| link.task_id == task_id && link.provider == IssueLinkProvider::PullRequest)
            .and_then(|link| link.url.as_deref())
            .filter(|url| github_pull_request_repository(url).is_some())
            .and_then(|url| url.rsplit_once('/'))
            .map(|(before, _)| before);
        let records = self
            .store
            .task_change_pull_requests()
            .iter()
            .filter(|record| record.task_id == task_id)
            .map(|record| change_pull_request_json(record, first_head, own_url))
            .collect::<Vec<_>>();
        (!records.is_empty()).then(|| records.into())
    }
}

fn change_pull_request_json(
    record: &TaskChangePullRequest,
    first_head: Option<&str>,
    url_before_number: Option<&str>,
) -> Value {
    let mut value = json!({
        "number": record.number,
        "target_branch": record.target_branch,
        "state": record.state,
        "head_oid": record.head_oid,
        "matched_by": record.matched_by,
        "proven": record.is_proven(first_head),
    });
    if let Some(before) = url_before_number {
        value["url"] = json!(format!("{before}/{}", record.number));
    }
    if let Some(by) = record.reverted_by_number {
        value["reverted_by_number"] = json!(by);
    }
    // One of older commits says nothing about these.
    if let ChangeProof::Compared(comparison) = record.proof(first_head) {
        value["comparison"] = json!({
            "result": comparison.result,
            "evidence": comparison.evidence,
            "first_head_oid": comparison.first_head_oid,
            "second_head_oid": comparison.second_head_oid,
            "compared_at_epoch_ms": comparison.compared_at_epoch_ms,
        });
    }
    value
}

#[cfg(test)]
mod tests;
