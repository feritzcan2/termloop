//! Keeping a yes honest while the change waits at a later step.
//!
//! A step with `keep_watching` ends its own yes when TermLoop reads on GitHub
//! that CI went red, a conflict appeared, or somebody the repository trusts
//! asked for something. No agent is asked for that; the watched step's own
//! evaluator then judges what it means.
//!
//! The Task's route, its entry limit, and its last exit are the ones every
//! other exit uses. Only what GitHub gives no time for, and the last fact the
//! Task was moved for, is kept beside them.

use termloop_domain::{
    PlaybookPosition, PlaybookPullRequestWatch, PlaybookWatchFact, PlaybookWatchReason,
    PlaybookWatchReasonKind, PlaybookWatchedConflict, TrackerReport, TrackerReportKind,
};
use termloop_providers::{ReviewFeedbackKind, WatchedPullRequest};

use super::exit_line;
use crate::{CoreError, CoreRuntime, store_error};

impl CoreRuntime {
    /// Whether this Task's pull request is read for the watch now.
    pub(crate) fn pull_request_is_watched(&self, task_id: &str) -> bool {
        self.watched_standing(task_id).is_some()
    }

    fn watched_standing(&self, task_id: &str) -> Option<WatchedStanding> {
        let task = self.store.tasks().iter().find(|task| task.id == task_id)?;
        let playbook = self.store.playbook_for_project(&task.project_id)?;
        // The common case, before walking any Task.
        if !playbook.milestones.iter().any(|step| step.keep_watching)
            || self
                .store
                .task_landings()
                .iter()
                .any(|landing| landing.task_id == task_id)
        {
            return None;
        }
        let (position, answers) = self.task_playbook_position(task_id)?;
        let route = self.walking_route(playbook, task_id, position)?;
        let PlaybookPosition::At(standing) = position else {
            return None;
        };
        route
            .is_watched(&playbook.milestones, position)
            .then_some(WatchedStanding {
                route,
                standing,
                answers,
            })
    }

    /// Keeps whether the pull request conflicts, as the evaluator of a watched
    /// step is about to be told: its yes then covers that conflict.
    pub(crate) fn note_watched_conflict(
        &mut self,
        task_id: &str,
        conflicting: Option<bool>,
        seen_at_epoch_ms: u64,
    ) -> Result<(), CoreError> {
        let mut watch = self.pull_request_watch(task_id);
        let Some(conflicting) = conflicting else {
            return Ok(());
        };
        watch.conflict = watch.conflict.seen(conflicting, seen_at_epoch_ms);
        self.store_watch(watch, None)
    }

    fn pull_request_watch(&self, task_id: &str) -> PlaybookPullRequestWatch {
        self.store
            .playbook_pull_request_watch(task_id)
            .cloned()
            .unwrap_or_else(|| PlaybookPullRequestWatch {
                task_id: task_id.to_owned(),
                ..PlaybookPullRequestWatch::default()
            })
    }

    fn store_watch(
        &mut self,
        watch: PlaybookPullRequestWatch,
        route_move: Option<termloop_domain::PlaybookRouteMove>,
    ) -> Result<(), CoreError> {
        if route_move.is_none() && self.pull_request_watch(&watch.task_id) == watch {
            return Ok(());
        }
        self.store
            .record_playbook_pull_request_watch(
                &self.write_authority,
                watch,
                route_move,
                self.store.revision(),
            )
            .map_err(store_error)
    }

    /// Takes what was read about the Task's pull request at
    /// `read_at_epoch_ms`. A fact later than the yes of a watched step behind
    /// the Task takes it back there.
    pub(crate) fn apply_watched_pull_request(
        &mut self,
        task_id: &str,
        read: &WatchedPullRequest,
        read_at_epoch_ms: u64,
        now_epoch_ms: u64,
    ) -> Result<(), CoreError> {
        // Whatever moved the Task since the read was planned is respected.
        let Some(standing) = self.watched_standing(task_id).filter(|_| read.open) else {
            return Ok(());
        };
        let mut watch = self.pull_request_watch(task_id);
        if let Some(conflicting) = read.conflicting {
            watch.conflict = watch.conflict.seen(conflicting, read_at_epoch_ms);
        }
        let same_head = read.head_oid.is_some()
            && read.head_oid.as_deref() == self.pull_request_task_head_oid(task_id);
        let facts = watch_facts(read, same_head, watch.conflict);
        let Some((playbook, back)) = self
            .store
            .tasks()
            .iter()
            .find(|task| task.id == task_id)
            .and_then(|task| self.store.playbook_for_project(&task.project_id))
            .and_then(|playbook| {
                let back = standing.route.watch_return(
                    &playbook.milestones,
                    &standing.answers,
                    standing.standing,
                    &facts,
                    watch.handled_until_epoch_ms,
                )?;
                Some((playbook, back))
            })
        else {
            return self.store_watch(watch, None);
        };
        watch.handled_until_epoch_ms = back.latest_fact_at_epoch_ms;
        let route_move = standing.route.return_to_watched(
            &playbook.milestones,
            standing.standing,
            &back,
            playbook.step_entries_max(),
            now_epoch_ms,
        );
        let left = playbook.milestones[standing.standing].clone();
        let line = exit_line(&route_move.taken);
        self.store_watch(watch, Some(route_move))?;
        self.tracker_runtime
            .cancel_step_task_check(&left.routine_id, task_id);
        self.ask_step_after_exit(task_id, now_epoch_ms);
        self.report_watch_return(task_id, &left, &line, now_epoch_ms);
        Ok(())
    }

    /// Says in the left step's report feed why the Task is gone.
    fn report_watch_return(
        &mut self,
        task_id: &str,
        left: &termloop_domain::PlaybookMilestone,
        line: &str,
        now_epoch_ms: u64,
    ) {
        let Some(task) = self.store.tasks().iter().find(|task| task.id == task_id) else {
            return;
        };
        let Some(generation) = self
            .store
            .tracker_configurations()
            .iter()
            .find(|routine| routine.id == left.routine_id)
            .map(|routine| routine.generation)
        else {
            return;
        };
        let report = TrackerReport {
            id: termloop_platform::generate_opaque_id(),
            project_id: task.project_id.clone(),
            routine_id: left.routine_id.clone(),
            check_id: termloop_platform::generate_opaque_id(),
            generation,
            kind: TrackerReportKind::Success,
            message: format!("{} — {}\n- {line}", left.title, task.title),
            source_references: Vec::new(),
            related_task_ids: vec![task_id.to_owned()],
            created_at_epoch_ms: now_epoch_ms,
        };
        if report.is_valid() {
            self.push_runtime_report(report);
        }
    }
}

struct WatchedStanding {
    route: termloop_domain::PlaybookTaskRoute,
    standing: usize,
    answers: Vec<termloop_domain::PlaybookStepProgress>,
}

/// CI counts only for the commit the Task's answers are about: another one
/// has the step asked again anyway.
fn watch_facts(
    read: &WatchedPullRequest,
    same_head: bool,
    conflict: PlaybookWatchedConflict,
) -> Vec<PlaybookWatchFact> {
    let fact = |kind, detail: Option<&str>, at_epoch_ms| PlaybookWatchFact {
        reason: PlaybookWatchReason::new(kind, detail),
        at_epoch_ms,
    };
    let checks = read
        .failed_checks
        .iter()
        .filter(|_| same_head)
        .map(|check| {
            fact(
                PlaybookWatchReasonKind::CiFailed,
                Some(&check.name),
                check.failed_at_epoch_ms,
            )
        });
    let conflicts = match conflict {
        PlaybookWatchedConflict::Conflicting {
            since_epoch_ms: Some(since),
        } => Some(fact(PlaybookWatchReasonKind::MergeConflict, None, since)),
        _ => None,
    };
    let feedback = read
        .feedback
        .iter()
        .filter(|item| !item.author_reply)
        .map(|item| match item.kind {
            ReviewFeedbackKind::ChangesRequested => fact(
                PlaybookWatchReasonKind::ChangesRequested,
                Some(&item.author),
                item.given_at_epoch_ms,
            ),
            ReviewFeedbackKind::Comment => fact(
                PlaybookWatchReasonKind::ReviewComment,
                item.path.as_deref(),
                item.given_at_epoch_ms,
            ),
        });
    checks.chain(conflicts).chain(feedback).collect()
}
