//! Keeping a yes honest while the change waits at a later step.
//!
//! A step with `keep_watching` ends its own yes when TermLoop reads on GitHub
//! that CI went red, a conflict appeared, or somebody the repository trusts
//! asked for something. No agent is asked for that; the watched step's own
//! evaluator then judges what it means.
//!
//! The Task's route, its entry limit, and its last exit are the ones every
//! other exit uses. Kept beside them is only what each watched step's run was
//! told, what the Task was last taken back for, and since when it conflicts.

use termloop_domain::{
    PlaybookPosition, PlaybookPullRequestWatch, PlaybookSeenFacts, PlaybookWatchFact,
    PlaybookWatchReason, PlaybookWatchReasonKind, PlaybookWatchedConflict, PlaybookWatchedRead,
    TrackerReport, TrackerReportKind,
};
use termloop_providers::{ReviewFeedbackKind, WatchedPullRequest};

use super::exit_line;
use crate::runtime::playbook_evaluation::review_feedback::WatchedRunRead;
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
        // Only the line of the pull request is walked while it is open.
        let at = self
            .task_line_standings(task_id)
            .into_iter()
            .find(|standing| !standing.line.starts_on_branch && standing.asks)?;
        let route = self.walking_route(playbook, &at.line, task_id, at.position)?;
        let steps = at.line.steps(&playbook.milestones);
        let standing = match at.position {
            PlaybookPosition::At(standing) => {
                route.is_watched(steps, at.position).then_some(standing)?
            }
            // With independent lines this one can be through before the pull
            // request merged; what it passed still has to hold then.
            PlaybookPosition::Done if playbook.independent_lines.is_some() => {
                route.watched_from_the_end(steps)?
            }
            PlaybookPosition::Done | PlaybookPosition::Stopped => return None,
        };
        Some(WatchedStanding {
            route,
            line: at.line,
            standing,
            answers: at.answers.into_iter().cloned().collect(),
        })
    }

    /// Keeps what GitHub said right before run `run_id` of a watched step, as
    /// its evaluator is about to be told: the yes of that run settles this and
    /// nothing that came later.
    pub(crate) fn note_watched_run(
        &mut self,
        task_id: &str,
        milestone_id: String,
        run_id: &str,
        read: &WatchedRunRead,
        commit: &str,
    ) -> Result<(), CoreError> {
        let mut watch = self.pull_request_watch(task_id);
        let conflicting = read.pull_request.as_ref().and_then(|read| read.conflicting);
        if let Some(conflicting) = conflicting {
            watch.conflict = watch.conflict.seen(conflicting, read.read_at_epoch_ms);
        }
        // A conflict GitHub was still working out is not one the run knew of.
        let conflict = if conflicting == Some(true) {
            watch.conflict
        } else {
            PlaybookWatchedConflict::NeverSeen
        };
        watch.note_read(PlaybookWatchedRead {
            milestone_id,
            run_id: run_id.to_owned(),
            read_at_epoch_ms: read.read_at_epoch_ms,
            seen: read.pull_request.as_ref().map(|read| {
                let same_head = read.head_oid.as_deref() == Some(commit);
                PlaybookSeenFacts::of(&watch_facts(read, same_head, conflict))
            }),
            yes_at_epoch_ms: None,
        });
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
    /// `read_at_epoch_ms`. A fact that the yes of a watched step behind the
    /// Task was given without takes it back there.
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
        // Read before a run was told more: it says nothing that is new.
        if watch
            .reads
            .iter()
            .any(|run| run.read_at_epoch_ms > read_at_epoch_ms)
        {
            return Ok(());
        }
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
                    standing.line.steps(&playbook.milestones),
                    &standing.answers,
                    standing.standing,
                    &facts,
                    &watch,
                )?;
                Some((playbook, back))
            })
        else {
            return self.store_watch(watch, None);
        };
        watch.handled = PlaybookSeenFacts::of(&facts);
        let route_move = standing.route.return_to_watched(
            standing.line.steps(&playbook.milestones),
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
        self.ask_step_after_exit(task_id, &left.id, now_epoch_ms);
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
    /// The line of the pull request, which starts at the first step.
    line: termloop_domain::PlaybookLine,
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
    let checks = read
        .failed_checks
        .iter()
        .filter(|_| same_head)
        .map(|check| PlaybookWatchFact::failed_check(&check.name, check.failed_at_epoch_ms));
    let feedback = read
        .feedback
        .iter()
        .filter(|item| !item.author_reply)
        .map(|item| {
            let reason = match item.kind {
                ReviewFeedbackKind::ChangesRequested => PlaybookWatchReason::new(
                    PlaybookWatchReasonKind::ChangesRequested,
                    Some(&item.author),
                ),
                ReviewFeedbackKind::Comment => PlaybookWatchReason::new(
                    PlaybookWatchReasonKind::ReviewComment,
                    item.path.as_deref(),
                ),
            };
            PlaybookWatchFact::feedback(reason, &item.id, item.given_at_epoch_ms)
        });
    checks.chain(conflict.fact()).chain(feedback).collect()
}
