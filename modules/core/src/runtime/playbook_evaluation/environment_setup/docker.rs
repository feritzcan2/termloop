//! Who gets a Docker of its own: the Project's setups and jobs, by what the
//! server found, what a setup proved, and what a person decided.

use std::sync::Arc;

use serde_json::{Value, json};
use termloop_domain::{
    AgentDocker, AgentDockerNeed, AgentDockerNeedKind as Kind, AgentDockerRule as Rule,
    EnvironmentAutomation,
};

use crate::runtime::playbook_evaluation::run_container::ContainerRuntime;
use crate::{CoreError, CoreRuntime, required_string};

/// An agent has to say whether one is needed, and none was asked yet.
pub(super) fn may_ask_for_one(docker: &AgentDocker) -> bool {
    docker.rule() == Rule::MayAsk && !docker.is_tried
}

/// Whether a ready environment is made once more because of it. A recipe's
/// that builds and tests without one shows that it does without.
pub(super) fn is_worth_a_setup(automation: &EnvironmentAutomation, has_agent: bool) -> bool {
    let docker = &automation.docker;
    if docker.is_tried || docker.need.is_none() {
        return false;
    }
    match docker.rule() {
        Rule::Has => true,
        Rule::MayAsk => has_agent && automation.agent_setup.is_some(),
        _ => false,
    }
}

fn found(need: &AgentDockerNeed) -> String {
    let what = match need.kind {
        Kind::Compose => "a Compose file",
        Kind::Testcontainers => "tests that use Testcontainers",
        Kind::Aspire => "a .NET Aspire host",
        Kind::Dockerfile => "a Dockerfile among its tests",
    };
    format!("The repository has {what} ({}).", need.file)
}

fn explanation(docker: &AgentDocker) -> String {
    let need = docker.need.as_ref().map(found);
    let text = match (docker.is_on(), docker.chosen) {
        (true, Some(_)) => "An admin turned it on.",
        (true, None) => {
            "The server turned it on, because the setup worked with it. An admin can turn it off."
        }
        (false, Some(_)) => "An admin turned it off, and it stays off.",
        (false, None) => match docker.rule() {
            Rule::AdminDecides => {
                "The repository is public, or GitHub does not say, so an admin decides."
            }
            Rule::NotNeeded => "Nothing in the repository seems to need it.",
            _ if !docker.is_tried => {
                "The server tries it while it prepares the Project, and turns it on when that works."
            }
            _ => "The setup worked without it.",
        },
    };
    let mut all = need
        .into_iter()
        .chain([text.to_owned()])
        .collect::<Vec<_>>();
    if docker.did_not_start && docker.chosen != Some(false) {
        all.push("The server's container engine could not start one at the last setup.".into());
    }
    all.join(" ")
}

fn status(docker: &AgentDocker) -> Value {
    let mut status = json!({ "on": docker.is_on(), "explanation": explanation(docker) });
    if docker.chosen.is_some() {
        status["decidedBy"] = json!("person");
    } else if docker.is_on() {
        status["decidedBy"] = json!("server");
    }
    if let Some(need) = &docker.need {
        status["need"] = json!({ "kind": need.kind, "file": need.file });
    }
    if docker.rule() == Rule::AdminDecides {
        status["asks"] = json!(true);
    }
    status
}

impl CoreRuntime {
    fn docker_of(&self, project_id: &str) -> AgentDocker {
        self.automation_of(project_id).docker
    }

    pub(crate) fn docker_rule_of(&self, project_id: &str) -> Rule {
        self.docker_of(project_id).rule()
    }

    pub(crate) fn gives_docker_to_jobs(&self, project_id: &str) -> bool {
        self.docker_of(project_id).is_on()
    }

    /// `None` where the server prepares nothing by itself.
    pub(crate) fn agent_docker_status(&self, project_id: &str) -> Option<Value> {
        self.playbook_evaluation
            .workspaces
            .automatic
            .is_on()
            .then(|| status(&self.docker_of(project_id)))
    }

    /// Takes the end of a setup. `started` is `None` when it used none.
    pub(super) fn docker_of_setup_ended(
        &mut self,
        project_id: &str,
        started: Option<bool>,
    ) -> Result<(), CoreError> {
        let mut automation = self.automation_of(project_id);
        let had = automation.docker.clone();
        automation.docker.setup_ended(started);
        if automation.docker == had {
            return Ok(());
        }
        self.keep_automation(automation)
    }

    /// `project.agentDockerSet`, by an admin. With the engine that has to
    /// download its image now, off the core lock, when it was turned on.
    pub fn set_agent_docker(
        &mut self,
        params: &Value,
    ) -> Result<(Value, Option<Arc<ContainerRuntime>>), CoreError> {
        let project_id = required_string(params, "projectId")?;
        let on = params["on"]
            .as_bool()
            .ok_or_else(|| CoreError::InvalidParams("on".into()))?;
        if !self.project_exists(&project_id) {
            return Err(CoreError::NotFound);
        }
        let mut automation = self.automation_of(&project_id);
        automation.docker.choose(on);
        let shown = status(&automation.docker);
        self.keep_automation(automation)?;
        if on {
            self.look_later(&project_id, 0, None);
        }
        let containers = self.playbook_evaluation.workspaces.containers.clone();
        Ok((json!({ "agentDocker": shown }), containers.filter(|_| on)))
    }
}
