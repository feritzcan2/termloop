//! Whether a step's fixer still gets to act before a no takes the step's exit.

use super::PlaybookFixerRuntime;
use super::pushed_head::EARLIER_ANSWERS_MS;
use crate::CoreRuntime;

impl PlaybookFixerRuntime {
    fn works_at(&self, task_id: &str, milestone_id: &str) -> bool {
        self.runs
            .values()
            .any(|run| run.record.task_id == task_id && run.record.milestone_id == milestone_id)
    }
}

impl CoreRuntime {
    /// Whether a no this step's own agent gave about `head` is the fixer's to
    /// answer first: it is at work, it still has an attempt for this commit,
    /// or it just replaced the commit. A request that waits for something a
    /// person must set up keeps its turn, and says what it waits for.
    pub(crate) fn fixer_has_a_turn(
        &self,
        project_id: &str,
        task_id: &str,
        milestone_id: &str,
        head: &str,
        now_epoch_ms: u64,
    ) -> bool {
        if self.fixer_milestone(project_id, milestone_id).is_none()
            || !self.task_is_pull_request_import(task_id)
            || !self.fixer_may_push_for(task_id, milestone_id)
        {
            return false;
        }
        if self.playbook_fixer.works_at(task_id, milestone_id) {
            return true;
        }
        if self.fixer_ran_for(task_id, milestone_id, head) {
            return self.store.playbook_fixer_runs().iter().any(|run| {
                run.task_id == task_id
                    && run.milestone_id == milestone_id
                    && run.head_commit == head
                    && run.pushed_commit.is_some()
                    && run
                        .finished_at_epoch_ms
                        .is_some_and(|at| now_epoch_ms < at.saturating_add(EARLIER_ANSWERS_MS))
            });
        }
        self.fixer_attempts_used(task_id, milestone_id)
            < self
                .effective_run_environment(project_id)
                .effective_fixer_attempts_max()
    }

    /// With independent lines a branch's own steps are asked while a fixer has
    /// nothing to push to: only an open pull request takes a commit.
    pub(crate) fn fixer_may_push_for(&self, task_id: &str, milestone_id: &str) -> bool {
        self.task_line_of_step(task_id, milestone_id)
            .is_some_and(|standing| standing.asks && !standing.line.starts_on_branch)
    }
}
