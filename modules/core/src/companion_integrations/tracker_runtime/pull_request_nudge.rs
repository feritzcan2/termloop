//! Pull-request nudges: a Task whose pull request opened, merged, or changed
//! its checks is asked at its current automatic step soon, rather than after
//! the rest of that step's delay. The nudge only moves the next attempt
//! earlier; the evaluation still reads live provider state itself.

use super::*;

/// Coalesces a burst of observations (checks starting, then finishing) into
/// one evaluation.
pub(crate) const NUDGE_DEBOUNCE_MS: u64 = 15_000;
const NUDGES_MAX: usize = 256;

impl CoreRuntime {
    /// When this Task's step was nudged to run, or `u64::MAX` when it was not.
    pub(crate) fn step_nudge_epoch_ms(&self, routine_id: &str, task_id: &str) -> u64 {
        self.tracker_runtime
            .step_task_nudge
            .get(&(routine_id.to_owned(), task_id.to_owned()))
            .copied()
            .unwrap_or(u64::MAX)
    }

    /// Brings each Task's current automatic steps forward. Returns whether any
    /// step became due earlier, so the caller wakes the step scheduler.
    pub(crate) fn nudge_playbook_steps(&mut self, task_ids: &[String], now_epoch_ms: u64) -> bool {
        self.nudge_playbook_steps_after(task_ids, now_epoch_ms, NUDGE_DEBOUNCE_MS)
    }

    /// Like `nudge_playbook_steps`, with the caller choosing how long the
    /// re-check waits. Only a single finished event, which has no burst to
    /// coalesce, uses a shorter wait than `NUDGE_DEBOUNCE_MS`.
    pub(crate) fn nudge_playbook_steps_after(
        &mut self,
        task_ids: &[String],
        now_epoch_ms: u64,
        delay_ms: u64,
    ) -> bool {
        let steps = task_ids
            .iter()
            .flat_map(|task_id| {
                self.playbook_automatic_steps_for_task(task_id)
                    .into_iter()
                    .map(|(routine_id, _)| (routine_id, task_id.clone()))
            })
            .collect::<Vec<_>>();
        self.nudge_steps_after(&steps, now_epoch_ms, delay_ms)
    }

    /// The same for one step of each Task, by its Routine, where the Task
    /// stands at it: another line of the Task keeps its own delay.
    pub(crate) fn nudge_steps_after(
        &mut self,
        steps: &[(String, String)],
        now_epoch_ms: u64,
        delay_ms: u64,
    ) -> bool {
        let wake_at = now_epoch_ms.saturating_add(delay_ms);
        let mut nudged = false;
        for (routine_id, task_id) in steps {
            let Some((routine_id, due_at)) = self
                .playbook_automatic_steps_for_task(task_id)
                .into_iter()
                .find(|(asked, _)| asked == routine_id)
            else {
                continue;
            };
            let active = self.store.tracker_configurations().iter().any(|routine| {
                routine.id == routine_id
                    && routine.enabled
                    && !routine.trigger_mode.is_scheduled()
                    && self.playbook_automation_covers_task(&routine.project_id, task_id)
            });
            // A step that is already due, or being checked, needs no nudge.
            if !active
                || due_at <= wake_at
                || self
                    .tracker_runtime
                    .step_task_is_checked(&routine_id, task_id)
            {
                continue;
            }
            let entry = self
                .tracker_runtime
                .step_task_nudge
                .entry((routine_id, task_id.clone()))
                .or_insert(wake_at);
            *entry = (*entry).min(wake_at);
            nudged = true;
        }
        while self.tracker_runtime.step_task_nudge.len() > NUDGES_MAX {
            let Some(latest) = self
                .tracker_runtime
                .step_task_nudge
                .iter()
                .max_by_key(|(key, at)| (**at, (*key).clone()))
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            self.tracker_runtime.step_task_nudge.remove(&latest);
        }
        if nudged {
            self.initialize_routine_schedules();
        }
        nudged
    }
}
