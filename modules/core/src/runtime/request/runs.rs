//! The agent's turns as the list of agent runs shows them. One that is not
//! over is read from its request; one that is, was kept when it ended. An
//! answer from before turns were kept is a turn nobody knows the start of.

use std::collections::HashSet;

use termloop_domain::{
    AgentRunKind, AgentRunNote, PastAgentRun, RequestRecord, RequestState, RequestTurnConversation,
    RequestTurnRecord, TEAM_AGENT_PRODUCT_OWNER_ID,
};

use crate::runtime::server_activity::{RunLabel, title};
use crate::{CoreError, CoreRuntime, store_error};

impl CoreRuntime {
    /// The turn a request waits for or that works on it, with what only its
    /// run knows.
    pub(crate) fn current_request_turn(
        &self,
        request: &RequestRecord,
    ) -> Option<RequestTurnRecord> {
        let mut turn = RequestTurnRecord::current(request)?;
        if request.state == RequestState::Working
            && let Some(run) = self.requests.runs.get(&turn.id)
        {
            turn.started_at_epoch_ms = Some(run.started_at_epoch_ms);
            turn.conversation = run.agent.as_ref().and_then(|agent| {
                if agent.continues {
                    Some(RequestTurnConversation::Continued)
                } else {
                    agent
                        .started_over
                        .then_some(RequestTurnConversation::StartedOver)
                }
            });
        }
        // Named now, because it may be renamed before anybody looks.
        turn.agent_name = self
            .team_agent(Some(TEAM_AGENT_PRODUCT_OWNER_ID))
            .map(|agent| agent.name);
        Some(turn)
    }

    pub(super) fn keep_request_after_turn(
        &mut self,
        request: RequestRecord,
        ended: Option<RequestTurnRecord>,
    ) -> Result<(), CoreError> {
        let Some(ended) = ended else {
            return self.keep_request(request);
        };
        self.store
            .keep_request_after_turn(&self.write_authority, request, ended)
            .map_err(store_error)
    }

    /// Provider and model of its agent, and the commit it reads.
    pub(super) fn note_request_turn(
        &mut self,
        project_id: &str,
        turn_id: &str,
        commit: Option<String>,
    ) {
        let agent = self.product_owner().map(|(agent, _)| agent);
        let note = AgentRunNote {
            commit,
            ..AgentRunNote::default()
        };
        self.note_agent_run(project_id, turn_id, None, agent.as_ref(), note);
    }

    /// What the state knows of a Project's turns beside the kept ones. The
    /// run history must have been read.
    pub(crate) fn request_turns_of_state(&self, project_id: &str) -> Vec<RequestTurnRecord> {
        let kept = self
            .store
            .project_run_history(project_id)
            .into_iter()
            .flat_map(|history| history.runs())
            .filter_map(|run| match run {
                PastAgentRun::Request(turn) => turn.message_id.as_deref(),
                _ => None,
            })
            .collect::<HashSet<_>>();
        self.store
            .requests()
            .iter()
            .filter(|request| request.project_id == project_id)
            .flat_map(|request| {
                request
                    .messages
                    .iter()
                    .filter(|message| {
                        !message.is_from_a_person() && !kept.contains(message.id.as_str())
                    })
                    .map(|message| RequestTurnRecord::of_message(request, message))
                    .chain(self.current_request_turn(request))
            })
            .collect()
    }

    pub(crate) fn request_turn_label(&self, turn_id: &str) -> RunLabel {
        let run = self.requests.runs.get(turn_id);
        run.and_then(|run| self.store.request(&run.request_id))
            .map(|request| RunLabel {
                project_id: Some(request.project_id.clone()),
                kind: Some(AgentRunKind::Request),
                id: Some(turn_id.to_owned()),
                title: Some(title(&request.title)),
            })
            .unwrap_or_default()
    }
}
