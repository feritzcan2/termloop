//! What an admin's Apply allows besides saving: the outside tools and
//! services the proposal's own steps, Jobs, and Team agents name and this
//! server does not allow yet. The daemon reads them from the finished content
//! when the proposal is made and keeps them with it, so an admin sees exactly
//! what Apply will allow. A tool taken back afterwards is not among them, and
//! Apply is refused.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use termloop_domain::{
    OUTSIDE_SERVICES_MAX, OUTSIDE_TOOLS_MAX, PlaybookAgentAction, PlaybookConfiguration,
    PlaybookStepAction,
};

use super::ProposalContent;
use crate::team_agents::has_same_outside_access;
use crate::{CoreError, CoreRuntime, store_error};

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Grants {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) outside_tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) outside_services: Vec<String>,
}

/// Sorts names an agent wrote in one list: exact tools, and services by the
/// name people use.
pub(super) fn tools_and_services(names: Vec<String>) -> (Vec<String>, Vec<String>) {
    names
        .into_iter()
        .partition(|name| name.starts_with("mcp__"))
}

impl Grants {
    pub(super) fn is_empty(&self) -> bool {
        self.outside_tools.is_empty() && self.outside_services.is_empty()
    }

    /// One line for each, for the version the change is kept as.
    pub(super) fn lines(&self) -> impl Iterator<Item = String> + '_ {
        let tools = self.outside_tools.iter().map(|name| ("tool", name));
        let services = self.outside_services.iter().map(|name| ("service", name));
        tools
            .chain(services)
            .map(|(what, name)| format!("Outside {what} {name} allowed"))
    }
}

impl CoreRuntime {
    /// What `content` needs that is not allowed yet. What an agent, Job, or
    /// action has already is left alone, as when a person saves it.
    pub(super) fn grants_of(&self, project_id: &str, content: &ProposalContent) -> Grants {
        let agents = self.effective_team_agents();
        let mut tools = Vec::new();
        let mut services = Vec::new();
        for agent in &content.team_agents {
            let known = agents.iter().find(|known| known.id == agent.id);
            if !known.is_some_and(|known| has_same_outside_access(known, agent)) {
                tools.extend(&agent.outside_tools);
                services.extend(&agent.outside_services);
            }
        }
        for job in &content.jobs {
            tools.extend(job.tools.iter().flatten());
        }
        let known = self
            .store
            .playbook_for_project(project_id)
            .into_iter()
            .flat_map(PlaybookConfiguration::all_milestones)
            .flat_map(|step| step.on_yes_actions.iter().chain(&step.on_no_actions))
            .collect::<Vec<_>>();
        for action in content
            .workflow
            .iter()
            .flat_map(|workflow| &workflow.steps)
            .flat_map(|step| step.on_yes_actions.iter().chain(&step.on_no_actions))
            .flatten()
            .filter(|action| !known.contains(action))
        {
            if let PlaybookStepAction::Agent(PlaybookAgentAction {
                tools: names,
                outside_services,
                ..
            }) = action
            {
                tools.extend(names);
                services.extend(outside_services);
            }
        }
        let allowed = self.store.outside_tools();
        let mut grants = Grants::default();
        for tool in tools {
            if !allowed.allowed.contains(tool) && !grants.outside_tools.contains(tool) {
                grants.outside_tools.push(tool.clone());
            }
        }
        for service in services {
            let key = termloop_domain::outside_service_key(service);
            if !allowed.allows_service(service)
                && !grants
                    .outside_services
                    .iter()
                    .any(|named| termloop_domain::outside_service_key(named) == key)
            {
                grants.outside_services.push(service.clone());
            }
        }
        grants
    }

    /// Allows `grants`. Only inside the transaction that saves the change:
    /// when that fails, nothing is allowed.
    pub(super) fn allow_grants(&mut self, grants: &Grants) -> Result<(), CoreError> {
        if grants.is_empty() {
            return Ok(());
        }
        let now = self.store.outside_tools();
        let still = |names: &[String], allowed: &dyn Fn(&str) -> bool| {
            names
                .iter()
                .filter(|name| !allowed(name))
                .cloned()
                .collect::<Vec<_>>()
        };
        let mut tools = now.allowed.clone();
        tools.extend(still(&grants.outside_tools, &|name| {
            now.allowed.iter().any(|allowed| allowed == name)
        }));
        let mut services = now.allowed_services.clone();
        services.extend(still(&grants.outside_services, &|name| {
            now.allows_service(name)
        }));
        if tools.len() > OUTSIDE_TOOLS_MAX || services.len() > OUTSIDE_SERVICES_MAX {
            return Err(CoreError::InvalidParams(
                "this server already allows as many outside tools as it can; an admin removes some under Agents, Outside tools first"
                    .into(),
            ));
        }
        if tools
            .iter()
            .any(|tool| !termloop_domain::valid_outside_tool(tool))
            || services
                .iter()
                .any(|service| !termloop_domain::valid_outside_service(service))
        {
            return Err(CoreError::InvalidParams(
                "tools: write exact tool names, and a service that is not connected by its plain name"
                    .into(),
            ));
        }
        let revision = now.revision;
        self.store
            .allow_outside_tools(&self.write_authority, tools, services, revision)
            .map(|_| ())
            .map_err(store_error)
    }

    /// Leaves in a shown proposal only what Apply would still allow.
    pub(super) fn show_grants(&self, open: bool, content: &mut Value) {
        let allowed = self.store.outside_tools();
        let Some(fields) = content.as_object_mut() else {
            return;
        };
        for field in ["outsideTools", "outsideServices"] {
            let Some(Value::Array(names)) = fields.get_mut(field) else {
                continue;
            };
            names.retain(|name| {
                open && name.as_str().is_some_and(|name| {
                    !allowed.allowed.iter().any(|tool| tool == name)
                        && !allowed.allows_service(name)
                })
            });
            if names.is_empty() {
                fields.remove(field);
            }
        }
    }
}
