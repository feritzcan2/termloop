//! Which containers of a setup have a Docker of their own, and what its end
//! says about it.

use termloop_domain::AgentDockerRule as Rule;

use super::{ContainerRuntime, Ended, EnvironmentSetupPlan, Failure, Made, OwnDocker};
use crate::{CoreError, CoreRuntime};

impl EnvironmentSetupPlan {
    /// Without its image the setup goes on as if there were none.
    pub(super) fn fetch_docker(&self, containers: &ContainerRuntime) {
        if self.docker == Rule::Has || (self.docker == Rule::MayAsk && self.agent.is_some()) {
            containers.ensure_docker_image();
        }
    }

    pub(super) fn docker_of_the_agent(&self) -> OwnDocker {
        match self.docker {
            Rule::Has => OwnDocker::Started,
            Rule::MayAsk => OwnDocker::Prepared,
            Rule::NotNeeded | Rule::AdminDecides | Rule::TurnedOff => OwnDocker::Off,
        }
    }

    /// A repeat has one when the agent that submitted had one.
    pub(super) fn docker_of_a_trial(&self) -> OwnDocker {
        let is_granted = self.agent.as_ref().is_some_and(|bench| bench.has_docker());
        if self.docker == Rule::Has || is_granted {
            OwnDocker::Started
        } else {
            OwnDocker::Off
        }
    }
}

impl CoreRuntime {
    /// A setup that ended for a reason of the server's says nothing.
    pub(super) fn keep_docker_of(
        &mut self,
        project_id: &str,
        result: &Result<Made, Ended>,
    ) -> Result<(), CoreError> {
        let started = match result {
            Ok(made) => made.docker,
            Err(Ended::Failed(Failure::AgentGaveUp | Failure::TimedOut, _)) => None,
            Err(ended) if ended.is_of_the_project() => None,
            Err(_) => return Ok(()),
        };
        self.docker_of_setup_ended(project_id, started)
    }
}
