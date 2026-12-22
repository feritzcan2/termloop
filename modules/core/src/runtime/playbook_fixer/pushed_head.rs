//! The head a fixer's push gave the pull request. The server made that commit
//! itself, so its Task stands at it from then on instead of from the next
//! refresh, which may be minutes away and may still answer with the commit
//! before it. A judge started in between would judge a commit already replaced.

use crate::CoreRuntime;

/// How long after a push GitHub's answers may still be from before it. Once
/// it is over, the replaced commit is the head again if GitHub says so: a
/// person can put it back.
pub(super) const EARLIER_ANSWERS_MS: u64 = 2 * 60 * 1_000;

impl CoreRuntime {
    /// Moves the run's Task to the commit it pushed. The step it was blocked
    /// at is then due at once, and a check still under way for the replaced
    /// commit is given up. Nothing moves when the pull request is already
    /// known to be at a third commit.
    pub(super) fn follow_pushed_head(&mut self, run_id: &str, pushed: &str, now: u64) {
        let Some((task_id, replaced)) = self
            .store
            .playbook_fixer_runs()
            .iter()
            .find(|run| run.id == run_id)
            .map(|run| (run.task_id.clone(), run.head_commit.clone()))
        else {
            return;
        };
        if self
            .pull_request_task_head_oid(&task_id)
            .is_some_and(|known| known != replaced && known != pushed)
        {
            return;
        }
        // A refused write leaves the head to the next refresh.
        if self
            .move_pull_request_task_heads(vec![(task_id.clone(), pushed.to_owned())], now)
            .is_err()
        {
            return;
        }
        self.cancel_step_checks_at_head(&task_id, &replaced);
        // A check that failed to start at the old commit does not hold back
        // the first one at this commit.
        if let Some((routine_id, _)) = self.playbook_automatic_step_for_task(&task_id) {
            self.release_step_retry_floor(&routine_id, &task_id);
        }
    }

    /// The head a refresh observed for this Task, unless that is a commit the
    /// server itself has just pushed on top of.
    pub(crate) fn head_unless_just_replaced(
        &self,
        task_id: &str,
        observed: Option<String>,
        now: u64,
    ) -> Option<String> {
        let replaced_by = self
            .store
            .playbook_fixer_runs()
            .iter()
            .filter(|run| run.task_id == task_id && Some(&run.head_commit) == observed.as_ref())
            .filter(|run| {
                run.finished_at_epoch_ms
                    .is_some_and(|at| now < at.saturating_add(EARLIER_ANSWERS_MS))
            })
            .find_map(|run| run.pushed_commit.as_deref());
        let Some(pushed) = replaced_by else {
            return observed;
        };
        // Another commit may have followed the pushed one already.
        let known = self
            .pull_request_task_head_oid(task_id)
            .filter(|known| Some(*known) != observed.as_deref());
        Some(known.unwrap_or(pushed).to_owned())
    }
}
