//! When each Agent was last used, as opposed to when its process last started.

use std::sync::atomic::AtomicBool;

use termloop_agents::{AgentAccountContext, AgentObservation, AgentSignal, AgentState};
use termloop_domain::{ResumeRef, SessionKind};

use crate::{CoreError, CoreRuntime, store_error, turn_is_running};

/// Agents whose activity predates its durable record, to be read from provider
/// history off the core lock.
pub struct AgentActivityBackfillPlan {
    session_ids: Vec<String>,
    conversations: Vec<(AgentAccountContext, ResumeRef)>,
}

pub struct ObservedAgentActivity(Vec<(String, u64)>);

impl AgentActivityBackfillPlan {
    pub fn is_empty(&self) -> bool {
        self.session_ids.is_empty()
    }

    pub fn observe(self, cancellation: &AtomicBool) -> ObservedAgentActivity {
        let activities =
            termloop_agents::last_agent_conversation_activity(&self.conversations, cancellation);
        ObservedAgentActivity(
            self.session_ids
                .into_iter()
                .zip(activities)
                .filter_map(|(session_id, at)| Some((session_id, at?)))
                .collect(),
        )
    }
}

impl CoreRuntime {
    /// A submitted prompt and the end of a turn are activity. A process that
    /// starts is activity only for an Agent never used before: a resumed one
    /// announces itself the same way, and counting that would make every Agent
    /// look freshly used after each daemon start.
    pub(crate) fn record_agent_activity(
        &mut self,
        session_id: &str,
        previous: Option<AgentObservation>,
        signal: AgentSignal,
        next: AgentObservation,
    ) -> Result<bool, CoreError> {
        let turn_ended = previous.is_some_and(|previous| {
            (turn_is_running(previous.state) || previous.state == AgentState::AwaitingInput)
                && previous.state != next.state
                && !turn_is_running(next.state)
        });
        let first_start = signal == AgentSignal::SessionStarted
            && !self.resume_reservations.contains(session_id)
            && self.store.agent_last_activity_at(session_id).is_none()
            && !self.agent_has_resumable_conversation(session_id);
        if signal != AgentSignal::PromptSubmitted && !turn_ended && !first_start {
            return Ok(false);
        }
        let revision = self.store.revision();
        self.store
            .record_agent_activity(&self.write_authority, session_id, next.observed_at_epoch_ms)
            .map_err(store_error)?;
        Ok(self.store.revision() != revision)
    }

    /// An Agent with a saved conversation has a past the backfill can recover.
    fn agent_has_resumable_conversation(&self, session_id: &str) -> bool {
        self.store.agent_conversation_readiness(session_id)
            == Some(termloop_domain::AgentConversationReadiness::Resumable)
    }

    pub fn plan_agent_activity_backfill(&self) -> AgentActivityBackfillPlan {
        let (session_ids, conversations) = self
            .store
            .sessions()
            .iter()
            .filter(|session| {
                session.kind == SessionKind::Agent
                    && self.store.agent_last_activity_at(&session.id).is_none()
            })
            .filter_map(|session| {
                let account = self.session_agent_account(session).ok()??;
                Some((session.id.clone(), (account, session.resume_ref.clone()?)))
            })
            .unzip();
        AgentActivityBackfillPlan {
            session_ids,
            conversations,
        }
    }

    pub fn apply_agent_activity_backfill(
        &mut self,
        observed: ObservedAgentActivity,
    ) -> Result<bool, CoreError> {
        let revision = self.store.revision();
        self.store
            .fill_missing_agent_activity(&self.write_authority, &observed.0)
            .map_err(store_error)?;
        Ok(self.store.revision() != revision)
    }
}

#[cfg(test)]
mod tests;
