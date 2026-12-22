//! Reading and saving a Project's run environment.

use serde::Deserialize;
use serde_json::{Value, json};
use termloop_domain::ProjectRunEnvironment;

use crate::{CoreError, CoreRuntime, required_string, store_error};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetParams {
    expected_revision: u64,
    configuration: ProjectRunEnvironment,
}

impl CoreRuntime {
    pub(crate) fn get_project_run_environment(&self, params: Value) -> Result<Value, CoreError> {
        let project_id = required_string(&params, "projectId")?;
        if !self.project_exists(&project_id) {
            return Err(CoreError::NotFound);
        }
        let configuration = self
            .store
            .project_run_environments()
            .iter()
            .find(|environment| environment.project_id == project_id)
            .cloned()
            .unwrap_or_else(|| ProjectRunEnvironment::unconfigured(&project_id));
        Ok(json!({
            "configuration": configuration,
            "stateRevision": self.store.revision(),
        }))
    }

    /// Saves it, and asks the steps that waited for one again. Runs under way
    /// keep their container but get no further command from a changed one.
    pub(crate) fn set_project_run_environment(
        &mut self,
        params: Value,
    ) -> Result<Value, CoreError> {
        let SetParams {
            expected_revision,
            mut configuration,
        } = serde_json::from_value(params)
            .map_err(|_| CoreError::InvalidParams("configuration".into()))?;
        if !self.project_exists(&configuration.project_id) {
            return Err(CoreError::NotFound);
        }
        configuration.image = configuration.image.trim().to_owned();
        for command in &mut configuration.setup_commands {
            *command = command.trim().to_owned();
        }
        if let Some(problem) = configuration.problem() {
            return Err(CoreError::InvalidParams(problem));
        }
        let state_revision = self
            .store
            .set_project_run_environment(
                &self.write_authority,
                configuration.clone(),
                expected_revision,
            )
            .map_err(store_error)?;
        if configuration.enabled {
            self.retry_steps_waiting_for_run_environment(&configuration.project_id);
        }
        Ok(json!({
            "configuration": configuration,
            "stateRevision": state_revision,
        }))
    }
}
