use termloop_domain::EnvironmentAutomation;

use super::super::{CoreWriteAuthority, CurrentState, Store, StoreError};

pub(crate) fn automations_are_invalid(state: &CurrentState) -> bool {
    let known = &state.environment_automations;
    known.iter().enumerate().any(|(index, automation)| {
        !automation.is_valid()
            || !state
                .projects
                .iter()
                .any(|project| project.id == automation.project_id)
            || known[..index]
                .iter()
                .any(|earlier| earlier.project_id == automation.project_id)
    })
}

impl Store {
    pub fn environment_automation(&self, project_id: &str) -> Option<&EnvironmentAutomation> {
        self.state
            .environment_automations
            .iter()
            .find(|automation| automation.project_id == project_id)
    }

    /// The same again commits nothing.
    pub fn keep_environment_automation(
        &mut self,
        _authority: &CoreWriteAuthority,
        automation: EnvironmentAutomation,
    ) -> Result<(), StoreError> {
        if self.environment_automation(&automation.project_id) == Some(&automation) {
            return Ok(());
        }
        let previous = self.state.clone();
        self.state
            .environment_automations
            .retain(|known| known.project_id != automation.project_id);
        self.state.environment_automations.push(automation);
        if automations_are_invalid(&self.state) {
            self.state = previous;
            return Err(StoreError::ConstraintViolation);
        }
        self.commit_or_restore(previous).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::EnvironmentAutomation;

    #[test]
    fn one_from_before_an_agent_could_help_is_read_and_written_as_it_was() {
        let before = serde_json::json!({
            "projectId": "project-1",
            "fingerprint": "a".repeat(64),
            "settled": true,
        });
        let read: EnvironmentAutomation = serde_json::from_value(before).unwrap();
        assert!(read.is_valid() && !read.taken_over && read.agent_setup.is_none());
        let written = serde_json::to_value(&read).unwrap();
        assert!(written.get("takenOver").is_none() && written.get("agentSetup").is_none());
        let taken = EnvironmentAutomation {
            taken_over: true,
            ..read
        };
        let again = serde_json::from_value(serde_json::to_value(&taken).unwrap());
        assert_eq!(again.ok(), Some(taken));
    }
}
