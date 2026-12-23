//! What a pull request shows about a Task that walks through exits.
//!
//! The step whose no moved or stopped the Task says so. Once the walk is over
//! no status it left behind stays pending: a step the Task finished without is
//! `success` and says it was skipped, and after a stop every open one is
//! `failure`, since only a person takes it further. A verdict somebody gave is
//! never turned into another one.

use termloop_domain::{
    PlaybookConfiguration, PlaybookExitEnd, PlaybookPosition, PlaybookStepAnswer,
    PublishedVerdictState, PullRequestVerdictPublication,
};

use super::DesiredStep;
use crate::CoreRuntime;
use crate::companion_integrations::playbook_runtime::{LineProgress, PipelineStanding, exit_line};

/// Keeps the end of a status description readable next to a long title.
const STATUS_TITLE_MAX_CHARS: usize = 60;
const STOPPED: &str = "Stopped: needs a person";
const SKIPPED: &str = "Skipped: finished without this step";

impl CoreRuntime {
    /// Adjusts `steps`, as an ordered walk would show them, to the Task's
    /// path in one line. Changes nothing for a Task without one.
    pub(super) fn show_exits(
        &self,
        playbook: &PlaybookConfiguration,
        standing: &PipelineStanding<'_>,
        current_head: Option<&str>,
        record: Option<&PullRequestVerdictPublication>,
        steps: &mut Vec<DesiredStep>,
    ) {
        let Some(route) = standing
            .route
            .filter(|_| standing.progress == LineProgress::Started)
        else {
            return;
        };
        let (line, position) = (&standing.line, standing.position);
        let last = route.last_exit.as_ref();
        if let Some(exit) = last
            && (exit.answer == PlaybookStepAnswer::No || exit.stop_reason.is_some())
            && let Some(step) = steps
                .iter_mut()
                .find(|step| step.milestone_id == exit.milestone_id)
        {
            if let Some(comment) = &mut step.comment {
                comment.evidence = format!("{}\n\n{}", comment.evidence.trim(), exit_line(exit));
            }
            if exit.answer == PlaybookStepAnswer::No {
                let commit = step
                    .status
                    .as_ref()
                    .map(|(_, commit, _)| commit.as_str())
                    .filter(|_| exit.to != PlaybookExitEnd::Stopped)
                    .or(current_head)
                    .map(str::to_owned);
                let description = match &exit.to_milestone_title {
                    Some(title) if exit.stop_reason.is_none() => {
                        format!("Answered no: sent to {}", bounded(title))
                    }
                    _ => format!("Answered no. {STOPPED}"),
                };
                step.status =
                    commit.map(|commit| (PublishedVerdictState::Failure, commit, description));
            }
        }
        let (state, description) = match position {
            PlaybookPosition::At(_) => return,
            PlaybookPosition::Done => (PublishedVerdictState::Success, SKIPPED),
            PlaybookPosition::Stopped => (PublishedVerdictState::Failure, STOPPED),
        };
        let on_path = |id: &str| route.path.iter().any(|step| step.milestone_id == id);
        for step in steps.iter_mut() {
            if line.leaves_out(&playbook.milestones, &step.milestone_id) {
                continue;
            }
            // A pass nobody can tie to a commit stays what it is.
            if position == PlaybookPosition::Done && on_path(&step.milestone_id) {
                continue;
            }
            if let Some(status) = &mut step.status
                && status.0 == PublishedVerdictState::Pending
            {
                *status = (state, status.1.clone(), description.to_owned());
            }
        }
        let Some(head) = current_head else {
            return;
        };
        let limited = last
            .filter(|exit| exit.stop_reason.is_some())
            .and_then(|exit| exit.to_milestone_id.as_deref());
        for milestone in line.steps(&playbook.milestones) {
            let known = steps
                .iter()
                .any(|step| step.milestone_id == milestone.id && step.status.is_some());
            let shown = record
                .and_then(|record| record.status(&milestone.id))
                .is_some_and(|status| status.commit_oid == head);
            if !known && (shown || limited == Some(milestone.id.as_str())) {
                steps.push(DesiredStep {
                    milestone_id: milestone.id.clone(),
                    status: Some((state, head.to_owned(), description.to_owned())),
                    comment: None,
                });
            }
        }
    }
}

fn bounded(title: &str) -> String {
    let mut bounded = title
        .chars()
        .take(STATUS_TITLE_MAX_CHARS)
        .collect::<String>();
    if bounded.len() < title.len() {
        bounded.push('…');
    }
    bounded
}
