//! Notices that the user answered a Claude prompt before the approved tool ends.

use crate::{ClaudeInterruptCheck, CoreError, CoreRuntime};
use termloop_agents::AgentSignal;

/// One bounded live-status question about a turn blocked on the user, planned
/// under the core lock and answered outside it.
#[derive(Debug, Clone)]
pub struct ClaudeAnswerCheck {
    pub turn: ClaudeInterruptCheck,
    pub awaiting_since_epoch_ms: u64,
}

impl CoreRuntime {
    pub fn plan_claude_answer_checks(&mut self) -> Vec<ClaudeAnswerCheck> {
        self.plan_claude_interrupt_checks()
            .into_iter()
            .filter_map(|turn| {
                let awaiting_since_epoch_ms = self
                    .claude_turn_watches
                    .get(&turn.session_id)?
                    .awaiting_since_epoch_ms?;
                Some(ClaudeAnswerCheck {
                    turn,
                    awaiting_since_epoch_ms,
                })
            })
            .collect()
    }

    /// Returns the turn to work after a proven answer. A hook received during
    /// the read, such as a second prompt, supersedes the planned question. The
    /// turn keeps its watch: it can still be interrupted.
    pub fn apply_claude_answer_observation(
        &mut self,
        check: &ClaudeAnswerCheck,
        sequence: u64,
        observed_at_epoch_ms: u64,
    ) -> Result<bool, CoreError> {
        let changed = self.apply_claude_turn_signal(
            &check.turn,
            AgentSignal::ToolStarted,
            sequence,
            observed_at_epoch_ms,
        )?;
        if let Some(watch) = self.claude_turn_watches.get_mut(&check.turn.session_id) {
            watch.awaiting_since_epoch_ms = None;
        }
        Ok(changed)
    }
}
