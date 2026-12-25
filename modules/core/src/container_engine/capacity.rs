//! Whether the engine is big enough, from what happened in the last seven
//! days with an engine and limits like those of now. So it clears by itself:
//! when the engine or a limit grew, and when nothing happens any more.

use std::collections::BTreeSet;

use serde_json::{Value, json};
use termloop_observability::ContainerRunRecord;

use super::limits::most_for_one_job;
use super::sizing::{Basis, Need, higher_limit, sizing};
use super::{ContainerEngineView, DAY_MS, EngineProject};
use crate::runtime::playbook_evaluation::run_container::memory_gate::ENGINE_RESERVE_MB;
use crate::runtime::playbook_evaluation::workspace::run_record::ENGINE_MEMORY;

const REASONS_LAST_MS: u64 = 7 * DAY_MS;
/// Commands that waited for less are no news.
const WAIT_MIN_MS: u64 = 2 * 60 * 1_000;
/// From here on a run reached its limit: what it wanted beyond is not known.
const AT_LIMIT_PERCENT: u64 = 95;
const DISK_LOW_MB: u64 = 10 * 1_024;
const REASONS_MAX: usize = 50;

/// The runs that still say something: of a Project that uses the engine, from
/// when neither the engine nor the Project's limit was smaller than now.
fn telling<'a>(
    view: &'a ContainerEngineView,
    runs: &'a [ContainerRunRecord],
    now: u64,
) -> impl Iterator<Item = (&'a EngineProject, &'a ContainerRunRecord)> {
    let has = view.machine.map(|machine| machine.memory_mb);
    runs.iter()
        .rev()
        .take_while(move |run| now.saturating_sub(run.finished_at_epoch_ms) <= REASONS_LAST_MS)
        .filter(move |run| {
            run.engine_memory_mb
                .zip(has)
                .is_none_or(|(had, has)| had >= has)
        })
        .filter_map(|run| {
            let mut projects = view.projects.iter();
            Some((
                projects.find(|project| project.project_id == run.project_id)?,
                run,
            ))
        })
}

fn was_killed(run: &ContainerRunRecord) -> bool {
    run.killed_for_memory == Some(true)
}

/// Whether this much is as good as the limit.
pub(crate) fn is_near(used_mb: u32, limit_mb: u32) -> bool {
    u64::from(used_mb) * 100 >= u64::from(limit_mb) * AT_LIMIT_PERCENT
}

/// Whether the run came up against its own limit, killed there or not.
pub(crate) fn hit_own_limit(run: &ContainerRunRecord) -> bool {
    let limit_mb = run.memory_limit_mb;
    run.memory_peak_mb
        .is_some_and(|peak| is_near(peak, limit_mb))
        || (was_killed(run) && !engine_was_full(run))
}

/// The same, and the Project's limit is no higher now.
fn is_at_limit(project: &EngineProject, run: &ContainerRunRecord) -> bool {
    run.memory_limit_mb >= project.limit_mb && hit_own_limit(run)
}

/// Whether the limit is all the engine has for one job, so only a larger
/// engine gives it more.
fn has_all_there_is(project: &EngineProject, view: &ContainerEngineView) -> bool {
    view.machine
        .is_some_and(|machine| project.limit_mb >= most_for_one_job(machine).0)
}

/// Whether the engine had nothing left while the run was at work. Where that
/// was not seen a kill counts as one at the run's own limit: a quick peak
/// falls between two looks.
fn engine_was_full(run: &ContainerRunRecord) -> bool {
    run.engine_used_peak_mb
        .zip(run.engine_memory_mb)
        .is_some_and(|(used, has)| used + u64::from(ENGINE_RESERVE_MB) >= u64::from(has))
}

/// What one run of this Project needs, its proxy included.
pub(super) fn need_of(
    project: &EngineProject,
    view: &ContainerEngineView,
    runs: &[ContainerRunRecord],
    now: u64,
) -> Need {
    let reaches_limit = telling(view, runs, now).any(|(of, run)| {
        let needs_more = was_killed(run) && has_all_there_is(of, view);
        of.project_id == project.project_id && (is_at_limit(of, run) || needs_more)
    });
    project.need(reaches_limit)
}

fn ids<'a>(projects: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    let projects = projects.into_iter().collect::<BTreeSet<_>>();
    projects.into_iter().take(100).collect()
}

pub(super) fn of(view: &ContainerEngineView, runs: &[ContainerRunRecord], now: u64) -> Value {
    let mut capacity = size_of(view, runs, now);
    if let Some(runtime) = view.runtime {
        capacity["runtime"] = json!(runtime.code());
    }
    capacity
}

fn size_of(view: &ContainerEngineView, runs: &[ContainerRunRecord], now: u64) -> Value {
    let needs = view
        .projects
        .iter()
        .map(|project| (project, need_of(project, view, runs, now)))
        .collect::<Vec<_>>();
    let Some((_, most)) = needs.iter().max_by_key(|(_, need)| need.per_run_mb) else {
        return json!({ "state": "unknown", "reasons": [] });
    };
    let advice = sizing(
        most.clone(),
        view.machine,
        view.computer_memory_mb,
        view.jobs_at_once,
    );
    let Some(machine) = view.machine else {
        return json!({ "state": "unknown", "reasons": [], "sizing": advice });
    };

    let mut too_small = Vec::new();
    let mut tight = Vec::new();
    let mut limits = Vec::new();
    for (project, need) in &needs {
        let needed_mb = need.per_run_mb.saturating_add(ENGINE_RESERVE_MB);
        // A guess is no reason for a warning.
        if need.basis == Basis::Measured && needed_mb > machine.memory_mb {
            too_small.push(json!({
                "code": "runDoesNotFit",
                "projectIds": [project.project_id],
                "neededMb": need.per_run_mb,
            }));
        }
        let at_limit = telling(view, runs, now)
            .filter(|(of, run)| of.project_id == project.project_id && is_at_limit(of, run))
            .map(|(_, run)| (run.finished_at_epoch_ms, was_killed(run)))
            .collect::<Vec<_>>();
        if let Some((last, _)) = at_limit.iter().max() {
            let killed = at_limit.iter().filter(|(_, killed)| *killed).count();
            let mut reason = json!({
                "code": "limitTooLow",
                "projectIds": [project.project_id],
                "count": at_limit.len(),
                "lastAtEpochMs": last,
                "limitMb": project.limit_mb,
                "neededMb": higher_limit(project.limit_mb),
            });
            if killed > 0 {
                reason["killedCount"] = json!(killed);
            }
            // No higher one can be set there: `runDoesNotFit` says it.
            if !has_all_there_is(project, view) {
                limits.push(reason);
            }
        }
    }

    let killed = telling(view, runs, now)
        .filter(|(_, run)| was_killed(run) && !hit_own_limit(run))
        .collect::<Vec<_>>();
    if let Some(last) = killed.iter().map(|(_, run)| run.finished_at_epoch_ms).max() {
        too_small.insert(
            0,
            json!({
                "code": "killedForMemory",
                "projectIds": ids(killed.iter().map(|(project, _)| project.project_id.as_str())),
                "count": killed.len(),
                "lastAtEpochMs": last,
            }),
        );
    }

    let waited = telling(view, runs, now)
        .filter_map(|(_, run)| {
            let (ms, reason) = run.waited.as_ref()?;
            (reason == ENGINE_MEMORY && *ms >= WAIT_MIN_MS).then_some((
                run.project_id.as_str(),
                *ms,
                run.started_at_epoch_ms,
            ))
        })
        .collect::<Vec<_>>();
    let waiting = view
        .waiting()
        .map(|(project, since)| (project, now.saturating_sub(since), now))
        .filter(|(_, ms, _)| *ms >= WAIT_MIN_MS)
        .collect::<Vec<_>>();
    let all = || waited.iter().chain(&waiting);
    if let Some(last) = all().map(|(_, _, at)| at).max() {
        tight.push(json!({
            "code": "waitedForMemory",
            "projectIds": ids(all().map(|(project, _, _)| *project)),
            "count": waited.len() + waiting.len(),
            "lastAtEpochMs": last,
            "waitedMs": all().map(|(_, ms, _)| ms).sum::<u64>(),
            "waitingNow": waiting.len(),
        }));
    }
    tight.extend(limits);
    if let Some(free) = machine.free_disk_mb.filter(|free| *free < DISK_LOW_MB) {
        tight.push(json!({ "code": "diskLow", "projectIds": [], "freeDiskMb": free }));
    }
    let state = match (too_small.is_empty(), tight.is_empty()) {
        (false, _) => "tooSmall",
        (true, false) => "tight",
        (true, true) => "ok",
    };
    too_small.extend(tight);
    too_small.truncate(REASONS_MAX);
    json!({ "state": state, "reasons": too_small, "sizing": advice })
}
