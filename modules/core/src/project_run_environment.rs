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
            .saved_run_environment(&project_id)
            .cloned()
            .unwrap_or_else(|| ProjectRunEnvironment::unconfigured(&project_id));
        let mut found = json!({
            "configuration": self.shown_run_environment(configuration),
            "stateRevision": self.store.revision(),
            "cache": self.run_cache_status(&project_id),
        });
        if let Some(set_up) = self.environment_set_up_status(&project_id) {
            found["setUp"] = set_up;
        }
        if let Some(automation) = self.environment_automation_status(&project_id) {
            found["automation"] = automation;
        }
        if let Some(docker) = self.agent_docker_status(&project_id) {
            found["agentDocker"] = docker;
        }
        Ok(found)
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
        configuration.source = None;
        // A client that does not know a setting keeps it.
        if let Some(saved) = self.saved_run_environment(&configuration.project_id) {
            if configuration.protected_paths.is_none() {
                configuration.protected_paths = saved.protected_paths.clone();
            }
            if configuration.fixer_attempts_max.is_none() {
                configuration.fixer_attempts_max = saved.fixer_attempts_max;
            }
            configuration.workspace_storage =
                configuration.workspace_storage.or(saved.workspace_storage);
            if configuration.warm_up_commands.is_none() {
                configuration.warm_up_commands = saved.warm_up_commands.clone();
            }
            configuration.warm_up_network = configuration.warm_up_network.or(saved.warm_up_network);
            if configuration.warm_up_branch.is_none() {
                configuration.warm_up_branch = saved.warm_up_branch.clone();
            }
            configuration.cache_copy = configuration.cache_copy.or(saved.cache_copy);
            if configuration.allowed_hosts.is_none() {
                configuration.allowed_hosts = saved.allowed_hosts.clone();
            }
            if configuration.warm_up_allowed_hosts.is_none() {
                configuration.warm_up_allowed_hosts = saved.warm_up_allowed_hosts.clone();
            }
        }
        for path in configuration.protected_paths.iter_mut().flatten() {
            *path = path.trim().to_owned();
        }
        configuration.image = configuration.image.trim().to_owned();
        for host in configuration
            .allowed_hosts
            .iter_mut()
            .chain(&mut configuration.warm_up_allowed_hosts)
            .flatten()
        {
            *host = host.trim().to_ascii_lowercase();
        }
        if let Some(branch) = &mut configuration.warm_up_branch {
            *branch = branch.trim().to_owned();
        }
        for command in configuration
            .setup_commands
            .iter_mut()
            .chain(configuration.warm_up_commands.iter_mut().flatten())
        {
            *command = command.trim().to_owned();
        }
        // One a person changed is that person's, and never renewed over it.
        let same = self
            .saved_run_environment(&configuration.project_id)
            .filter(|saved| configuration.is_same_place(saved));
        let is_a_persons = same.is_none();
        configuration.source = same.and_then(|saved| saved.source);
        // What a job may use is the server's one setting, whatever is asked.
        configuration = self.with_run_limits(configuration);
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
        if is_a_persons {
            self.leave_environment_to_people(&configuration.project_id)?;
        }
        // Turned off, too: their agents then decide by reading only.
        self.retry_steps_waiting_for_run_environment(&configuration.project_id);
        self.retry_waiting_fixers(|request| request.project_id == configuration.project_id);
        Ok(json!({
            "configuration": self.shown_run_environment(configuration),
            "stateRevision": state_revision,
        }))
    }

    /// With the limits its jobs have.
    pub(crate) fn shown_run_environment(
        &self,
        configuration: ProjectRunEnvironment,
    ) -> ProjectRunEnvironment {
        with_effective_settings(self.with_run_limits(configuration))
    }
}

/// Clients always see the settings that apply, chosen or not.
pub(crate) fn with_effective_settings(
    mut configuration: ProjectRunEnvironment,
) -> ProjectRunEnvironment {
    // Said with how the server came to it, and nothing a client sets.
    configuration.source = None;
    configuration.protected_paths = Some(configuration.effective_protected_paths());
    configuration.fixer_attempts_max = Some(configuration.effective_fixer_attempts_max());
    configuration.workspace_storage = Some(configuration.effective_workspace_storage());
    configuration.disk_mb = Some(configuration.effective_disk_mb());
    configuration.warm_up_commands.get_or_insert_with(Vec::new);
    configuration.warm_up_network = Some(configuration.effective_warm_up_network());
    configuration.warm_up_branch.get_or_insert_with(String::new);
    configuration.cache_copy = Some(configuration.copies_cache());
    configuration.allowed_hosts.get_or_insert_with(Vec::new);
    configuration
        .warm_up_allowed_hosts
        .get_or_insert_with(Vec::new);
    configuration
}
