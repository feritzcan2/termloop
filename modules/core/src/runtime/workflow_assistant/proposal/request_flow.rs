//! What a proposal says about the Project's requests: whether an approved one
//! is built, by whom, and on which branch. The approval itself is no part of
//! it, so none can remove it.

use serde::{Deserialize, Serialize};
use termloop_domain::{RequestFlowBuild, TeamAgent};

use crate::CoreRuntime;
use crate::companion_integrations::playbook::present_value;

/// `build` has to be said: null turns it off.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct RequestFlowDraft {
    #[serde(deserialize_with = "present_value")]
    build: Option<Option<RequestFlowBuild>>,
}

/// Who builds the requests made after it is applied; nobody without `build`.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ProposedRequestFlow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    build: Option<ProposedBuild>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProposedBuild {
    team_agent_id: String,
    team_agent_name: String,
    base_branch: String,
}

impl ProposedRequestFlow {
    pub(super) fn build(&self) -> Option<RequestFlowBuild> {
        self.build.as_ref().map(|build| RequestFlowBuild {
            team_agent_id: build.team_agent_id.clone(),
            base_branch: build.base_branch.clone(),
        })
    }

    pub(super) fn line(&self) -> String {
        match &self.build {
            Some(build) => format!(
                "Approved requests are built by {} on {}",
                build.team_agent_name, build.base_branch
            ),
            None => "Approved requests are no longer built".into(),
        }
    }
}

impl CoreRuntime {
    /// `None` when it is so already. What cannot be is refused when the
    /// proposal is tried.
    pub(super) fn proposed_request_flow(
        &self,
        project_id: &str,
        draft: RequestFlowDraft,
        changed: &[TeamAgent],
        known: &[TeamAgent],
    ) -> Option<ProposedRequestFlow> {
        let build = draft.build.flatten();
        if build.as_ref() == self.request_flow_build(project_id) {
            return None;
        }
        Some(ProposedRequestFlow {
            build: build.map(|build| ProposedBuild {
                team_agent_name: changed
                    .iter()
                    .chain(known)
                    .find(|agent| agent.id == build.team_agent_id)
                    .map_or_else(|| build.team_agent_id.clone(), |agent| agent.name.clone()),
                team_agent_id: build.team_agent_id,
                base_branch: build.base_branch,
            }),
        })
    }
}
