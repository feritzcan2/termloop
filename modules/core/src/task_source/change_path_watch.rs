//! Notices when a Project's changes no longer travel the way it chose.
//!
//! The rule reads only the merged pull requests a refresh lists anyway, and
//! only those between or into the later tracked branches:
//!
//! - Each path has merges that fit it: a release pull request (its head is a
//!   tracked branch) for `releasePullRequest`, any other pull request into a
//!   later branch for `pullRequestPerChange`, and none for `singleBranch`.
//! - The watch begins when the path was chosen, and again with every merge
//!   that fits it and with every new count.
//! - It warns once, since then, at least 8 ordinary or 3 release pull
//!   requests of the other kind merged into one later branch, the newest of
//!   them 14 days or more after the watch began and at most 30 days ago.
//!
//! So one fitting merge silences it for two weeks, and a few hotfixes beside
//! regular releases never raise it. The warning itself is not stored: the
//! next refresh finds it again.

use serde::Serialize;
use termloop_domain::{ChangePathWatch, PlaybookChangePath, TaskSourceConfiguration};

use crate::{CoreError, CoreRuntime, store_error};

const DAY_MS: u64 = 24 * 60 * 60 * 1_000;
const CONTRADICTED_FOR_MS: u64 = 14 * DAY_MS;
const STILL_RECENT_MS: u64 = 30 * DAY_MS;
const ORDINARY_MERGES_MIN: u64 = 8;
const RELEASE_MERGES_MIN: u64 = 3;

/// A pull request that merged into a tracked branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackedMerge {
    pub base_branch: String,
    /// It came from another tracked branch.
    pub release: bool,
    pub merged_at_epoch_ms: u64,
}

/// What the Project now seems to do instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChangePathMismatch {
    /// The path this was found for; another one makes it meaningless.
    #[serde(skip)]
    path: PlaybookChangePath,
    seems: PlaybookChangePath,
    branch: String,
    /// Pull requests that say so, since `since_epoch_ms`.
    count: u64,
    since_epoch_ms: u64,
}

/// When the watch now begins, and what contradicts the path since.
fn judge(
    watch: ChangePathWatch,
    tracked_branches: &[String],
    merges: &[TrackedMerge],
    now: u64,
) -> (u64, Option<ChangePathMismatch>) {
    let later = tracked_branches.iter().skip(1).collect::<Vec<_>>();
    let merges = merges
        .iter()
        .filter(|merge| {
            later.contains(&&merge.base_branch) && merge.merged_at_epoch_ms > watch.since_epoch_ms
        })
        .collect::<Vec<_>>();
    let fits = |merge: &TrackedMerge| match watch.path {
        // Neither expects a pull request there.
        PlaybookChangePath::SingleBranch | PlaybookChangePath::DirectMerge => false,
        PlaybookChangePath::ReleasePullRequest => merge.release,
        PlaybookChangePath::PullRequestPerChange => !merge.release,
    };
    let since = merges
        .iter()
        .filter(|merge| fits(merge))
        .map(|merge| merge.merged_at_epoch_ms)
        .fold(watch.since_epoch_ms, u64::max);
    let mismatch = later
        .into_iter()
        .flat_map(|branch| [(branch, true), (branch, false)])
        .filter_map(|(branch, release)| {
            let against = merges
                .iter()
                .filter(|merge| {
                    merge.base_branch == *branch
                        && merge.release == release
                        && !fits(merge)
                        && merge.merged_at_epoch_ms > since
                })
                .collect::<Vec<_>>();
            let newest = against.iter().map(|merge| merge.merged_at_epoch_ms).max()?;
            let count = against.len() as u64;
            let enough = if release {
                RELEASE_MERGES_MIN
            } else {
                ORDINARY_MERGES_MIN
            };
            (count >= enough
                && newest >= since.saturating_add(CONTRADICTED_FOR_MS)
                && now.saturating_sub(newest) <= STILL_RECENT_MS)
                .then(|| ChangePathMismatch {
                    path: watch.path,
                    seems: if release {
                        PlaybookChangePath::ReleasePullRequest
                    } else {
                        PlaybookChangePath::PullRequestPerChange
                    },
                    branch: branch.clone(),
                    count,
                    since_epoch_ms: since,
                })
        })
        .max_by_key(|mismatch| mismatch.count);
    (since, mismatch)
}

impl CoreRuntime {
    /// Runs with every refresh that listed merges.
    pub(super) fn watch_change_path(
        &mut self,
        source: &TaskSourceConfiguration,
        merges: &[TrackedMerge],
        now: u64,
    ) -> Result<(), CoreError> {
        let project_id = &source.project_id;
        let known = self
            .store
            .project_change_history(project_id)
            .and_then(|record| record.watch);
        let path = self
            .change_path_of(project_id)
            .filter(|_| source.tracked_branches.len() > 1);
        let Some(path) = path else {
            self.forget_change_path_mismatch(project_id);
            return match known {
                Some(_) => self.keep_change_path_watch(project_id, None),
                None => Ok(()),
            };
        };
        let watch = known
            .filter(|watch| watch.path == path)
            .unwrap_or(ChangePathWatch {
                path,
                since_epoch_ms: now,
            });
        let (since, mismatch) = judge(watch, &source.tracked_branches, merges, now);
        match mismatch {
            Some(mismatch) => {
                self.task_source_runtime
                    .change_path_mismatches
                    .insert(project_id.clone(), mismatch);
            }
            None => self.forget_change_path_mismatch(project_id),
        }
        // Within a day nothing would be decided differently, and each write
        // is a durable one.
        if known.is_none_or(|known| {
            known.path != path || since >= known.since_epoch_ms.saturating_add(DAY_MS)
        }) {
            self.keep_change_path_watch(
                project_id,
                Some(ChangePathWatch {
                    path,
                    since_epoch_ms: since,
                }),
            )?;
        }
        Ok(())
    }

    fn keep_change_path_watch(
        &mut self,
        project_id: &str,
        watch: Option<ChangePathWatch>,
    ) -> Result<(), CoreError> {
        self.store
            .put_change_path_watch(&self.write_authority, project_id, watch)
            .map_err(store_error)
    }

    pub(crate) fn forget_change_path_mismatch(&mut self, project_id: &str) {
        self.task_source_runtime
            .change_path_mismatches
            .remove(project_id);
    }

    pub(crate) fn change_path_mismatch(&self, project_id: &str) -> Option<&ChangePathMismatch> {
        self.task_source_runtime
            .change_path_mismatches
            .get(project_id)
            .filter(|mismatch| self.change_path_of(project_id) == Some(mismatch.path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use PlaybookChangePath::{DirectMerge, PullRequestPerChange, ReleasePullRequest, SingleBranch};

    const NOW: u64 = 1_000 * DAY_MS;

    fn merge(base: &str, release: bool, days_ago: u64) -> TrackedMerge {
        TrackedMerge {
            base_branch: base.into(),
            release,
            merged_at_epoch_ms: NOW - days_ago * DAY_MS,
        }
    }

    /// `path`, watched for 40 days.
    fn judged(
        path: PlaybookChangePath,
        merges: &[TrackedMerge],
    ) -> (u64, Option<(PlaybookChangePath, u64)>) {
        let watch = ChangePathWatch {
            path,
            since_epoch_ms: NOW - 40 * DAY_MS,
        };
        let (since, mismatch) = judge(watch, &["development".into(), "master".into()], merges, NOW);
        (
            (NOW - since) / DAY_MS,
            mismatch.map(|mismatch| (mismatch.seems, mismatch.count)),
        )
    }

    fn many(release: bool, days_ago: impl IntoIterator<Item = u64>) -> Vec<TrackedMerge> {
        days_ago
            .into_iter()
            .map(|days| merge("master", release, days))
            .collect()
    }

    #[test]
    fn a_path_nobody_follows_any_more_is_noticed() {
        let ordinary = many(false, 1..=8);
        assert_eq!(
            judged(ReleasePullRequest, &ordinary),
            (40, Some((PullRequestPerChange, 8)))
        );
        let releases = many(true, [20, 12, 5]);
        assert_eq!(
            judged(PullRequestPerChange, &releases),
            (40, Some((ReleasePullRequest, 3)))
        );
        assert_eq!(
            judged(SingleBranch, &releases).1,
            Some((ReleasePullRequest, 3))
        );
        assert_eq!(
            judged(SingleBranch, &ordinary).1,
            Some((PullRequestPerChange, 8))
        );
    }

    #[test]
    fn a_few_pull_requests_or_a_short_time_say_nothing() {
        assert_eq!(judged(ReleasePullRequest, &many(false, 1..=7)).1, None);
        assert_eq!(judged(PullRequestPerChange, &many(true, [9, 5])).1, None);
        // A direct merge leaves no pull request, so many of them contradict it.
        assert!(judged(DirectMerge, &many(false, 1..=12)).1.is_some());
        // Enough of them, but only in the first days or long ago.
        assert_eq!(judged(ReleasePullRequest, &many(false, 31..=39)).1, None);
        // Merges into the first branch are how every path begins.
        let first = (1..=20)
            .map(|days| merge("development", false, days))
            .collect::<Vec<_>>();
        for path in [
            SingleBranch,
            ReleasePullRequest,
            PullRequestPerChange,
            DirectMerge,
        ] {
            assert_eq!(judged(path, &first), (40, None));
        }
    }

    #[test]
    fn one_merge_that_fits_begins_the_watch_again() {
        let mut merges = many(false, 1..=12);
        merges.push(merge("master", true, 10));
        assert_eq!(judged(ReleasePullRequest, &merges), (10, None));
        merges.last_mut().unwrap().merged_at_epoch_ms = NOW - 16 * DAY_MS;
        assert_eq!(
            judged(ReleasePullRequest, &merges),
            (16, Some((PullRequestPerChange, 12)))
        );
    }
}
