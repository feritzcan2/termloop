use termloop_domain::{
    AGENT_WORK_OPEN_MAX, AGENT_WORK_PER_PROJECT_MAX, AgentWorkFailure, AgentWorkRecord,
    AgentWorkState, PastAgentRun,
};

use super::super::{CoreWriteAuthority, CurrentState, Store, StoreError};

pub(crate) fn records_are_invalid(state: &CurrentState) -> bool {
    let mut ids = std::collections::HashSet::new();
    state.agent_work.iter().any(|work| {
        !work.is_valid()
            || !ids.insert(&work.id)
            || !state
                .projects
                .iter()
                .any(|project| project.id == work.project_id)
    })
}

/// Adds a new request, unless it breaks a rule of the queue. Nothing changes
/// then.
pub(super) fn push_queued(state: &mut CurrentState, work: AgentWorkRecord) -> bool {
    let of_project = |other: &&AgentWorkRecord| other.project_id == work.project_id;
    let known = &state.agent_work;
    if !work.is_valid()
        || work.state != AgentWorkState::Queued
        || known
            .iter()
            .any(|other| other.id == work.id || other.request_id == work.request_id)
        || known
            .iter()
            .filter(of_project)
            .filter(|other| !other.state.is_over())
            .count()
            >= AGENT_WORK_OPEN_MAX
        || !state
            .projects
            .iter()
            .any(|project| project.id == work.project_id)
    {
        return false;
    }
    while state.agent_work.iter().filter(of_project).count() >= AGENT_WORK_PER_PROJECT_MAX {
        let Some(oldest) = state
            .agent_work
            .iter()
            .position(|other| other.project_id == work.project_id && other.state.is_over())
        else {
            break;
        };
        let past = state.agent_work.remove(oldest);
        state.pending_runs.past_run(PastAgentRun::Work(past));
    }
    state.agent_work.push(work);
    true
}

impl Store {
    /// In the order it was asked for, of all Projects.
    pub fn agent_work(&self) -> &[AgentWorkRecord] {
        &self.state.agent_work
    }

    /// Records a new request. The Project's oldest finished ones make room;
    /// one that is not over never does.
    pub fn queue_agent_work(
        &mut self,
        _authority: &CoreWriteAuthority,
        work: AgentWorkRecord,
    ) -> Result<(), StoreError> {
        let previous = self.state.clone();
        if !push_queued(&mut self.state, work) {
            return Err(StoreError::ConstraintViolation);
        }
        self.commit_or_restore(previous).map(|_| ())
    }

    /// Takes a request one step further, and refuses every other change.
    pub fn advance_agent_work(
        &mut self,
        _authority: &CoreWriteAuthority,
        next: AgentWorkRecord,
    ) -> Result<(), StoreError> {
        let previous = self.state.clone();
        let current = self
            .state
            .agent_work
            .iter_mut()
            .find(|current| current.id == next.id)
            .ok_or(StoreError::NotFound)?;
        if !next.is_valid() || !current.may_become(&next) {
            return Err(StoreError::ConstraintViolation);
        }
        *current = next;
        self.commit_or_restore(previous).map(|_| ())
    }

    /// No agent outlives the daemon that started it. A request whose agent
    /// never started waits again; it is not known how far any other got.
    pub fn settle_agent_work_on_restart(
        &mut self,
        _authority: &CoreWriteAuthority,
        now: u64,
    ) -> Result<(), StoreError> {
        let previous = self.state.clone();
        for work in &mut self.state.agent_work {
            match work.state {
                AgentWorkState::Preparing => work.state = AgentWorkState::Queued,
                AgentWorkState::Working => {
                    work.state = AgentWorkState::Failed;
                    work.failure = Some(AgentWorkFailure::ServerRestarted);
                    work.finished_at_epoch_ms = Some(now);
                    work.detail = Some(
                        "TermLoop restarted before this work ended. Its branch may exist on GitHub."
                            .into(),
                    );
                }
                _ => {}
            }
        }
        if self.state.agent_work == previous.agent_work {
            return Ok(());
        }
        self.commit_or_restore(previous).map(|_| ())
    }
}
