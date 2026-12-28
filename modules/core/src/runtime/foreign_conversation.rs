use std::collections::{HashMap, VecDeque};
use termloop_agents::{AgentSignal, NormalizedProviderObservation};

use crate::CoreRuntime;

const MAX_FOREIGN_CONVERSATIONS_PER_SESSION: usize = 32;

/// Provider conversations that report with a Session's hook credential but
/// never belonged to it, per Session.
///
/// Claude's background service keeps the environment of the Session that
/// started it, so an unrelated conversation it opens looks like that Session.
#[derive(Default)]
pub(crate) struct ForeignConversations(HashMap<String, VecDeque<String>>);

impl ForeignConversations {
    fn contains(&self, session_id: &str, native_session_id: &str) -> bool {
        self.0
            .get(session_id)
            .is_some_and(|known| known.iter().any(|known| known == native_session_id))
    }

    fn remember(&mut self, session_id: &str, native_session_id: &str) {
        let known = self.0.entry(session_id.to_owned()).or_default();
        if known.iter().any(|known| known == native_session_id) {
            return;
        }
        if known.len() == MAX_FOREIGN_CONVERSATIONS_PER_SESSION {
            known.pop_front();
        }
        known.push_back(native_session_id.to_owned());
    }

    fn forget(&mut self, session_id: &str, native_session_id: &str) {
        if let Some(known) = self.0.get_mut(session_id) {
            known.retain(|known| known != native_session_id);
        }
    }
}

impl CoreRuntime {
    /// Whether an authenticated hook speaks for a conversation other than the
    /// one a running Session shows, so nothing it reports is about the Session.
    ///
    /// A Session moves to another conversation by resuming, clearing, or
    /// forking one inside its live process, or by sending it to the background.
    /// None of those begins an empty conversation in a new process, and only
    /// the conversation on show can end the Session's.
    pub(crate) fn observes_foreign_conversation(
        &mut self,
        session: &termloop_domain::SessionRecord,
        observation: &NormalizedProviderObservation,
    ) -> bool {
        let (Some(current), Some(reported)) =
            (session.resume_ref.as_ref(), observation.resume_ref.as_ref())
        else {
            return false;
        };
        if session.lifecycle_state != "running" || current.provider != reported.provider {
            return false;
        }
        let native_session_id = reported.native_session_id.as_str();
        if current == reported {
            return false;
        }
        match observation.signal {
            AgentSignal::SessionEnded => true,
            AgentSignal::SessionStarted if observation.started_fresh_process => {
                self.foreign_conversations
                    .remember(&session.id, native_session_id);
                true
            }
            AgentSignal::SessionStarted => {
                self.foreign_conversations
                    .forget(&session.id, native_session_id);
                false
            }
            _ => self
                .foreign_conversations
                .contains(&session.id, native_session_id),
        }
    }
}

#[cfg(test)]
mod tests;
