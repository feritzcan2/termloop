use std::collections::HashSet;

use termloop_domain::{
    AgentWorkRecord, PastAgentRun, REQUESTS_FINISHED_MAX, REQUESTS_OPEN_MAX, RequestRecord,
    RequestState, RequestTurnRecord,
};

use super::super::{CoreWriteAuthority, CurrentState, Store, StoreError};

/// Every request is valid, belongs to an existing Project, and is the only
/// one of its thread there.
pub(crate) fn records_are_invalid(state: &CurrentState) -> bool {
    let mut ids = HashSet::new();
    let mut threads = HashSet::new();
    state.requests.iter().any(|request| {
        !request.is_valid()
            || !ids.insert(&request.id)
            || !threads.insert((
                &request.project_id,
                &request.thread.channel_id,
                &request.thread.thread_key,
            ))
            || !state
                .projects
                .iter()
                .any(|project| project.id == request.project_id)
    })
}

fn drop_oldest_finished(state: &mut CurrentState, project_id: &str) {
    loop {
        let finished = state
            .requests
            .iter()
            .enumerate()
            .filter(|(_, request)| {
                request.project_id == project_id && request.open_build().is_none()
            })
            .filter_map(|(index, request)| Some((request.finished_at_epoch_ms?, index)))
            .collect::<Vec<_>>();
        if finished.len() <= REQUESTS_FINISHED_MAX {
            return;
        }
        if let Some((_, oldest)) = finished.into_iter().min() {
            state.requests.remove(oldest);
        }
    }
}

impl Store {
    /// Of all Projects, in the order they were asked.
    pub fn requests(&self) -> &[RequestRecord] {
        &self.state.requests
    }

    pub fn request(&self, id: &str) -> Option<&RequestRecord> {
        self.state.requests.iter().find(|known| known.id == id)
    }

    /// Whether the Project takes one more open request.
    pub fn has_room_for_open_request(&self, project_id: &str) -> bool {
        self.state
            .requests
            .iter()
            .filter(|request| request.project_id == project_id && !request.state.is_finished())
            .count()
            < REQUESTS_OPEN_MAX
    }

    /// Writes a request as it now stands. A closed one only changes in what
    /// became of its posts and in its conversation being forgotten.
    pub fn keep_request(
        &mut self,
        _authority: &CoreWriteAuthority,
        next: RequestRecord,
    ) -> Result<(), StoreError> {
        self.keep_with(next, None)
    }

    /// The same for one whose agent's turn ended. The turn itself is only
    /// kept among the past agent runs.
    pub fn keep_request_after_turn(
        &mut self,
        _authority: &CoreWriteAuthority,
        next: RequestRecord,
        ended: RequestTurnRecord,
    ) -> Result<(), StoreError> {
        if !ended.is_valid() || ended.end.is_none() || ended.request_id != next.id {
            return Err(StoreError::ConstraintViolation);
        }
        self.keep_with(next, Some(ended))
    }

    fn keep_with(
        &mut self,
        next: RequestRecord,
        ended: Option<RequestTurnRecord>,
    ) -> Result<(), StoreError> {
        let known = self.request(&next.id);
        let opens =
            !next.state.is_finished() && known.is_none_or(|known| known.state.is_finished());
        if !next.is_valid()
            || known.is_some_and(|known| {
                known.project_id != next.project_id
                    || (known.state.is_closed() && known.state != next.state)
            })
            || !self
                .state
                .projects
                .iter()
                .any(|project| project.id == next.project_id)
            || self.state.requests.iter().any(|other| {
                other.id != next.id
                    && other.project_id == next.project_id
                    && other.thread.channel_id == next.thread.channel_id
                    && other.thread.thread_key == next.thread.thread_key
            })
            || (opens && !self.has_room_for_open_request(&next.project_id))
        {
            return Err(StoreError::ConstraintViolation);
        }
        let previous = self.state.clone();
        let project_id = next.project_id.clone();
        match self
            .state
            .requests
            .iter_mut()
            .find(|known| known.id == next.id)
        {
            Some(known) => *known = next,
            None => self.state.requests.push(next),
        }
        drop_oldest_finished(&mut self.state, &project_id);
        if let Some(ended) = ended {
            self.state
                .pending_runs
                .past_run(PastAgentRun::Request(ended));
        }
        self.commit_or_restore(previous).map(|_| ())
    }

    /// Starts the work an approved request is waiting for, and says so on the
    /// request, in one commit: a daemon that stops never starts it twice.
    pub fn start_request_build(
        &mut self,
        _authority: &CoreWriteAuthority,
        next: RequestRecord,
        work: AgentWorkRecord,
    ) -> Result<(), StoreError> {
        let at = self
            .state
            .requests
            .iter()
            .position(|known| known.id == next.id)
            .ok_or(StoreError::NotFound)?;
        let known = &self.state.requests[at];
        let attempts =
            |request: &RequestRecord| request.open_build().map_or(0, |build| build.attempts);
        if !next.is_valid()
            || known.open_build().is_none_or(|build| build.work.is_some())
            || attempts(&next) != attempts(known) + 1
            || next
                .open_build()
                .and_then(|build| build.work.as_ref())
                .is_none_or(|asked| asked.id != work.id)
            || work.project_id != next.project_id
            || work
                .request
                .as_ref()
                .is_none_or(|request| request.request_id != next.id)
        {
            return Err(StoreError::ConstraintViolation);
        }
        let previous = self.state.clone();
        if !super::agent_work::push_queued(&mut self.state, work) {
            return Err(StoreError::ConstraintViolation);
        }
        self.state.requests[at] = next;
        self.commit_or_restore(previous).map(|_| ())
    }

    /// No agent outlives the daemon that started it, so its turn waits again.
    pub fn settle_requests_on_restart(
        &mut self,
        _authority: &CoreWriteAuthority,
    ) -> Result<(), StoreError> {
        let is_working = |request: &RequestRecord| request.state == RequestState::Working;
        if !self.state.requests.iter().any(is_working) {
            return Ok(());
        }
        let previous = self.state.clone();
        for request in self.state.requests.iter_mut().filter(|one| is_working(one)) {
            request.state = RequestState::WaitingForAgent;
            if let Some(turn) = &mut request.turn {
                turn.corrections = 0;
            }
        }
        self.commit_or_restore(previous).map(|_| ())
    }

    /// Forgets the agents' conversations of requests that ended long ago.
    pub fn forget_old_request_conversations(
        &mut self,
        _authority: &CoreWriteAuthority,
        now: u64,
    ) -> Result<(), StoreError> {
        if !self
            .state
            .requests
            .iter()
            .any(|request| request.conversation_is_over(now))
        {
            return Ok(());
        }
        let previous = self.state.clone();
        for request in &mut self.state.requests {
            if request.conversation_is_over(now) {
                request.conversation = None;
            }
        }
        self.commit_or_restore(previous).map(|_| ())
    }
}
