use termloop_domain::{TeamAgent, TeamAgentLibrary};

use super::super::{CoreWriteAuthority, Store, StoreError};

impl Store {
    pub fn team_agents(&self) -> &TeamAgentLibrary {
        &self.state.team_agents
    }

    /// Adds the agent, or replaces the one with its id. An unchanged agent
    /// commits nothing. Returns the Team agent list's revision.
    pub fn save_team_agent(
        &mut self,
        _authority: &CoreWriteAuthority,
        agent: TeamAgent,
        expected_revision: u64,
    ) -> Result<u64, StoreError> {
        self.change_team_agents(expected_revision, |library| {
            match library.agents.iter_mut().find(|saved| saved.id == agent.id) {
                Some(saved) => *saved = agent,
                None => library.agents.push(agent),
            }
            Ok(())
        })
    }

    pub fn delete_team_agent(
        &mut self,
        _authority: &CoreWriteAuthority,
        id: &str,
        expected_revision: u64,
    ) -> Result<u64, StoreError> {
        self.change_team_agents(expected_revision, |library| {
            if termloop_domain::is_built_in_team_agent(id) {
                return Err(StoreError::ConstraintViolation);
            }
            let index = library
                .agents
                .iter()
                .position(|agent| agent.id == id)
                .ok_or(StoreError::NotFound)?;
            library.agents.remove(index);
            Ok(())
        })
    }

    fn change_team_agents(
        &mut self,
        expected_revision: u64,
        change: impl FnOnce(&mut TeamAgentLibrary) -> Result<(), StoreError>,
    ) -> Result<u64, StoreError> {
        if self.state.team_agents.revision != expected_revision {
            return Err(StoreError::RevisionConflict);
        }
        let mut library = self.state.team_agents.clone();
        change(&mut library)?;
        if library == self.state.team_agents {
            return Ok(expected_revision);
        }
        if !library.is_valid() {
            return Err(StoreError::ConstraintViolation);
        }
        library.revision = library
            .revision
            .checked_add(1)
            .ok_or(StoreError::ConstraintViolation)?;
        let previous = self.state.clone();
        self.state.team_agents = library;
        self.commit_or_restore(previous)?;
        Ok(self.state.team_agents.revision)
    }
}
