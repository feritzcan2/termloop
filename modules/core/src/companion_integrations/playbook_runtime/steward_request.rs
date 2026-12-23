//! The Steward's latest request to a Task's Agent, kept on the answer for the
//! step that Task stands at so the step's evaluator reads it as a fact instead
//! of inferring it from the Agent's message queue.

use termloop_domain::{
    PLAYBOOK_STEWARD_REQUEST_SUMMARY_MAX_BYTES, PlaybookMilestone, PlaybookStewardRequest,
    PlaybookStewardRequestKind,
};

use std::collections::HashMap;

use crate::{CoreError, CoreRuntime};

/// How many Task steps may hold a request sent before the step's first
/// answer. Runtime-only: the oldest is dropped past this bound.
const PENDING_STEWARD_REQUESTS_MAX: usize = 256;

/// Requests the Steward sent a Task's Agent before that Task's current step
/// had an answer to carry them. Every path that writes the step's first
/// answer takes them over and a Task that moves drops them. A closed,
/// archived, or deleted Task's are dropped the next time one is held. They are
/// runtime-only on purpose: a daemon restart loses a request sent before the
/// step's first answer, and the evaluator then simply sees no request.
#[derive(Debug, Default)]
pub(crate) struct PendingPlaybookStewardRequests {
    by_step: HashMap<(String, String), (PlaybookStewardRequest, u32)>,
}

impl PendingPlaybookStewardRequests {
    fn hold(&mut self, task_id: &str, milestone_id: &str, request: PlaybookStewardRequest) {
        let key = (task_id.to_owned(), milestone_id.to_owned());
        if !self.by_step.contains_key(&key) && self.by_step.len() >= PENDING_STEWARD_REQUESTS_MAX {
            let oldest = self
                .by_step
                .iter()
                .min_by_key(|(_, (request, _))| request.sent_at_epoch_ms)
                .map(|(key, _)| key.clone());
            if let Some(oldest) = oldest {
                self.by_step.remove(&oldest);
            }
        }
        let entry = self.by_step.entry(key).or_insert((request.clone(), 0));
        if request.sent_at_epoch_ms >= entry.0.sent_at_epoch_ms {
            entry.0 = request;
        }
        entry.1 = entry.1.saturating_add(1);
    }

    /// The held request and count for one step, if any.
    pub(crate) fn get(
        &self,
        task_id: &str,
        milestone_id: &str,
    ) -> Option<&(PlaybookStewardRequest, u32)> {
        self.by_step
            .get(&(task_id.to_owned(), milestone_id.to_owned()))
    }

    pub(crate) fn release(&mut self, task_id: &str, milestone_id: &str) {
        self.by_step
            .remove(&(task_id.to_owned(), milestone_id.to_owned()));
    }

    /// Keeps only requests held for Tasks `live` accepts.
    fn retain_tasks(&mut self, live: impl Fn(&str) -> bool) {
        self.by_step.retain(|(task, _), _| live(task));
    }

    /// Drops every request held for `task_id` at `steps`, those of the line it
    /// moved in, except the one at `keep`, the step the Task still stands at,
    /// if any.
    pub(crate) fn release_steps(
        &mut self,
        task_id: &str,
        steps: &[PlaybookMilestone],
        keep: Option<&str>,
    ) {
        self.by_step.retain(|(task, milestone), _| {
            task != task_id
                || keep.is_some_and(|keep| keep == milestone)
                || !steps.iter().any(|step| step.id == *milestone)
        });
    }
}

/// The step's recorded request merged with one held before its first answer:
/// the later request wins and the counts add up.
fn merged_steward_request(
    recorded: Option<&PlaybookStewardRequest>,
    recorded_count: u32,
    held: Option<&(PlaybookStewardRequest, u32)>,
) -> (Option<PlaybookStewardRequest>, u32) {
    let Some((held_request, held_count)) = held else {
        return (recorded.cloned(), recorded_count);
    };
    let latest = match recorded {
        Some(recorded) if recorded.sent_at_epoch_ms > held_request.sent_at_epoch_ms => recorded,
        _ => held_request,
    };
    (
        Some(latest.clone()),
        recorded_count.saturating_add(*held_count),
    )
}

impl CoreRuntime {
    /// The request a new answer for this step carries: the step's recorded one
    /// merged with any held before its first answer. The caller releases the
    /// held request once that answer is committed.
    pub(crate) fn steward_request_with_held(
        &self,
        task_id: &str,
        milestone_id: &str,
        recorded: Option<&PlaybookStewardRequest>,
        recorded_count: u32,
    ) -> (Option<PlaybookStewardRequest>, u32) {
        merged_steward_request(
            recorded,
            recorded_count,
            self.pending_playbook_steward_requests
                .get(task_id, milestone_id),
        )
    }

    /// Records a request the Steward just delivered to `task_id`'s Agent on
    /// that Task's current step. Returns whether one was recorded: a Task with
    /// no Playbook or past its last step has no step to attach it to. A step
    /// not yet answered holds the request until its first answer. Of several
    /// independent lines it is the furthest one that is asked.
    pub fn record_playbook_steward_request(
        &mut self,
        project_id: &str,
        task_id: &str,
        kind: PlaybookStewardRequestKind,
        session_id: &str,
        message: &str,
        sent_at_epoch_ms: u64,
    ) -> Result<bool, CoreError> {
        let step = self
            .task_line_standings(task_id)
            .iter()
            .rev()
            .filter(|standing| standing.asks)
            .find_map(|standing| self.step_at(standing))
            .map(|milestone| milestone.id.clone());
        self.record_playbook_steward_request_at(
            project_id,
            task_id,
            step.as_deref(),
            kind,
            session_id,
            message,
            sent_at_epoch_ms,
        )
    }

    /// The same for a request about one step, when the Task still stands there.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record_playbook_steward_request_at(
        &mut self,
        project_id: &str,
        task_id: &str,
        milestone_id: Option<&str>,
        kind: PlaybookStewardRequestKind,
        session_id: &str,
        message: &str,
        sent_at_epoch_ms: u64,
    ) -> Result<bool, CoreError> {
        if !self
            .store
            .tasks()
            .iter()
            .any(|task| task.id == task_id && task.project_id == project_id)
        {
            return Err(CoreError::NotFound);
        }
        let Some(milestone_id) =
            milestone_id.filter(|milestone_id| self.step_is_asked(task_id, milestone_id))
        else {
            return Ok(false);
        };
        let Some(standing) = self.task_line_of_step(task_id, milestone_id) else {
            return Ok(false);
        };
        let answered = self.step_at(&standing).is_some_and(|milestone| {
            standing.answers.iter().any(|answer| {
                answer.milestone_id == milestone.id && answer.routine_id == milestone.routine_id
            })
        });
        let request = PlaybookStewardRequest {
            kind,
            session_id: session_id.to_owned(),
            summary: request_summary(message),
            sent_at_epoch_ms,
        };
        if !request.is_valid() {
            return Err(CoreError::InvalidParams("message".into()));
        }
        if !answered {
            let open = self
                .store
                .tasks()
                .iter()
                .filter(|task| {
                    task.status == termloop_domain::TaskStatus::Open
                        && task.archived_at_epoch_ms.is_none()
                })
                .map(|task| task.id.as_str())
                .collect::<std::collections::HashSet<_>>();
            self.pending_playbook_steward_requests
                .retain_tasks(|task_id| open.contains(task_id));
            self.pending_playbook_steward_requests
                .hold(task_id, milestone_id, request);
            return Ok(true);
        }
        let revision = self.store.revision();
        self.store
            .record_playbook_steward_request(
                &self.write_authority,
                task_id,
                milestone_id,
                request,
                revision,
            )
            .map_err(crate::store_error)?;
        Ok(true)
    }
}

/// The request's opening words on one line, cut on a character boundary.
fn request_summary(message: &str) -> String {
    let collapsed = message.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.len() <= PLAYBOOK_STEWARD_REQUEST_SUMMARY_MAX_BYTES {
        return collapsed;
    }
    let ellipsis = "…";
    let mut end = PLAYBOOK_STEWARD_REQUEST_SUMMARY_MAX_BYTES - ellipsis.len();
    while !collapsed.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{ellipsis}", collapsed[..end].trim_end())
}

#[cfg(test)]
mod tests {
    use super::request_summary;
    use crate::companion_integrations::playbook_runtime::tests::pipeline_runtime;
    use crate::runtime::playbook_evaluation::tests::attach_agents;
    use termloop_domain::{PLAYBOOK_STEWARD_REQUEST_SUMMARY_MAX_BYTES, PlaybookStewardRequestKind};

    #[test]
    fn a_steward_message_to_a_task_agent_is_that_step_s_request() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        attach_agents(&mut runtime, &root, &["implementer"]);
        runtime.record_steward_agent_message(
            "steward-session",
            &project_id,
            "implementer",
            "Please open the pull request",
            1_000,
        );
        // A message to a Session that is no Task's Agent records nothing.
        assert!(
            runtime
                .record_steward_step_request(&project_id, "nobody", "x", 2_000)
                .is_none()
        );
        let (request, count) = runtime
            .pending_playbook_steward_requests
            .get("task-1", "pr-open")
            .cloned()
            .expect("the unanswered step holds the request");
        assert_eq!(count, 1);
        assert_eq!(request.kind, PlaybookStewardRequestKind::Message);
        assert_eq!(request.session_id, "implementer");
        assert_eq!(request.summary, "Please open the pull request");
        std::fs::remove_dir_all(root).ok();
    }

    fn hold(runtime: &mut crate::CoreRuntime, project_id: &str, task_id: &str, at: u64) {
        assert!(
            runtime
                .record_playbook_steward_request(
                    project_id,
                    task_id,
                    PlaybookStewardRequestKind::Message,
                    "agent-1",
                    "Please open the pull request",
                    at,
                )
                .unwrap()
        );
    }

    #[test]
    fn a_manual_move_hands_held_requests_to_the_passed_step_and_drops_the_rest() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        hold(&mut runtime, &project_id, "task-1", 1_000);
        let revision = runtime.state_revision();
        runtime
            .set_task_playbook_position(&project_id, "task-1", 1, 1, revision, 2_000)
            .unwrap();
        let passed = runtime
            .store
            .playbook_step_progress()
            .iter()
            .find(|answer| answer.task_id == "task-1" && answer.milestone_id == "pr-open")
            .unwrap()
            .clone();
        assert_eq!(passed.steward_request_count, 1);
        assert_eq!(passed.steward_request.unwrap().sent_at_epoch_ms, 1_000);
        assert!(
            runtime
                .pending_playbook_steward_requests
                .get("task-1", "pr-open")
                .is_none()
        );

        // A request held at the step the Task stands at survives a move that
        // keeps it there, and is dropped by one that leaves it.
        let current = runtime
            .store
            .playbook_for_project(&project_id)
            .unwrap()
            .milestones[1]
            .id
            .clone();
        hold(&mut runtime, &project_id, "task-1", 3_000);
        let revision = runtime.state_revision();
        runtime
            .set_task_playbook_position(&project_id, "task-1", 1, 1, revision, 4_000)
            .unwrap();
        assert!(
            runtime
                .pending_playbook_steward_requests
                .get("task-1", &current)
                .is_some()
        );
        let revision = runtime.state_revision();
        runtime
            .set_task_playbook_position(&project_id, "task-1", 0, 1, revision, 5_000)
            .unwrap();
        assert!(
            runtime
                .pending_playbook_steward_requests
                .get("task-1", &current)
                .is_none()
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_closed_task_s_held_request_is_dropped_when_another_is_held() {
        let (mut runtime, root, project_id) = pipeline_runtime();
        hold(&mut runtime, &project_id, "task-1", 1_000);
        runtime
            .store
            .set_task_status(
                &runtime.write_authority,
                "task-1",
                termloop_domain::TaskStatus::Closed,
                2_000,
            )
            .unwrap();
        hold(&mut runtime, &project_id, "task-2", 3_000);
        assert!(
            runtime
                .pending_playbook_steward_requests
                .get("task-1", "pr-open")
                .is_none()
        );
        assert!(
            runtime
                .pending_playbook_steward_requests
                .get("task-2", "pr-open")
                .is_some()
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn a_summary_is_one_bounded_line_cut_on_a_character_boundary() {
        assert_eq!(
            request_summary("Run\n  /investigate  now"),
            "Run /investigate now"
        );
        let long = "ğ".repeat(400);
        let summary = request_summary(&long);
        assert!(summary.len() <= PLAYBOOK_STEWARD_REQUEST_SUMMARY_MAX_BYTES);
        assert!(summary.ends_with('…'));
    }
}
