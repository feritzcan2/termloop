use termloop_domain::{RequestFlow, RequestFlowBuild};

use super::super::{CoreWriteAuthority, CurrentState, Store, StoreError};

pub(crate) fn flows_are_invalid(state: &CurrentState) -> bool {
    state.request_flows.iter().enumerate().any(|(index, flow)| {
        !flow.is_valid()
            || state.request_flows[..index]
                .iter()
                .any(|other| other.project_id == flow.project_id)
            || !state
                .projects
                .iter()
                .any(|project| project.id == flow.project_id)
    })
}

impl Store {
    /// `None` while no admin ever changed it.
    pub fn request_flow(&self, project_id: &str) -> Option<&RequestFlow> {
        self.state
            .request_flows
            .iter()
            .find(|flow| flow.project_id == project_id)
    }

    /// Says who builds the Project's new requests. No request that exists
    /// changes. The same as before writes nothing.
    pub fn set_request_flow_build(
        &mut self,
        _authority: &CoreWriteAuthority,
        project_id: &str,
        build: Option<RequestFlowBuild>,
    ) -> Result<(), StoreError> {
        let known = self.request_flow(project_id);
        if known.and_then(|flow| flow.build.as_ref()) == build.as_ref() {
            return Ok(());
        }
        let next = RequestFlow {
            project_id: project_id.to_owned(),
            revision: known.map_or(0, |flow| flow.revision) + 1,
            build,
        };
        let previous = self.state.clone();
        self.state
            .request_flows
            .retain(|flow| flow.project_id != project_id);
        self.state.request_flows.push(next);
        if flows_are_invalid(&self.state) {
            self.state = previous;
            return Err(StoreError::ConstraintViolation);
        }
        self.commit_or_restore(previous).map(|_| ())
    }
}
