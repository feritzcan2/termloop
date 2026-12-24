//! What follows an approval. Whether a request is built, by whom, and from
//! which branch is copied onto it when it is made; an admin decides about the
//! next ones only, through the workflow assistant's proposal.
//!
//! The work itself is that of `agent_work.rs`: the same queue, container, new
//! branch, and pull request. Here is what lies between the two: it starts
//! once for an approval and once for every time an admin tries again, stored
//! in one commit with the request, and its thread is told what became of it.

use serde_json::{Value, json};
use termloop_domain::{
    AGENT_WORK_OPEN_MAX, AgentWorkFailure, AgentWorkRecord, AgentWorkRequest, AgentWorkSource,
    AgentWorkState, PlaybookDecisionActor, RequestBuild, RequestBuildNews, RequestBuildWork,
    RequestFlowBuild, RequestRecord, RequestState, TEAM_AGENT_PRODUCT_OWNER_ID,
    TeamAgentPermission,
};

use crate::{CoreError, CoreRuntime, required_string, store_error};

/// The Project has no room for more requested work, so this is not even in
/// the queue.
const TOO_MANY_OPEN: &str = "tooManyOpen";
/// What a list of work shows as asked: the definition is shown on its request.
const INSTRUCTIONS: &str = "Build what the approved definition of the request says.";

impl CoreRuntime {
    /// One pass over every approved request whose build is not over: starts
    /// the work it waits for, and takes over what became of it. Returns
    /// whether anything changed.
    pub fn advance_request_builds(&mut self, now: u64) -> bool {
        let open = self
            .store
            .requests()
            .iter()
            .filter(|request| request.open_build().is_some())
            .cloned()
            .collect::<Vec<_>>();
        let mut changed = false;
        for request in open {
            changed |= self.advance_request_build(request, now);
        }
        changed
    }

    /// Nothing changes when that cannot be kept; the next pass tries again.
    pub(super) fn advance_request_build(&mut self, mut request: RequestRecord, now: u64) -> bool {
        let Some(build) = request.open_build() else {
            return false;
        };
        let Some(known) = &build.work else {
            return self.start_request_build(request, now);
        };
        let work = self.agent_work_record(&known.id);
        // Without its record nobody looked at how it ended before it made room.
        let state = work.map_or(AgentWorkState::Failed, |work| work.state);
        let failure = (state == AgentWorkState::Failed).then(|| {
            work.and_then(|work| work.failure)
                .unwrap_or(AgentWorkFailure::PushUnknown)
        });
        let next = RequestBuildWork {
            id: known.id.clone(),
            state,
            failure,
            repository: work.and_then(|work| work.repository.clone()),
            pull_request_number: work.and_then(|work| work.pull_request_number),
        };
        let news = match next.state {
            AgentWorkState::Queued | AgentWorkState::Preparing => {
                return match self.agent_work_wait_reason(&next.id) {
                    Some(reason) => self.tell_why_a_build_waits(request, reason, now),
                    None => false,
                };
            }
            state if state == known.state => return false,
            AgentWorkState::Working => RequestBuildNews::Started,
            AgentWorkState::PushedAndOpened => {
                match (next.pull_request_number, next.pull_request_url()) {
                    (Some(number), Some(url)) => RequestBuildNews::Opened { number, url },
                    _ => return false,
                }
            }
            AgentWorkState::NothingToSubmit => RequestBuildNews::NothingToChange,
            AgentWorkState::Cancelled => RequestBuildNews::Cancelled,
            AgentWorkState::Failed => RequestBuildNews::Failed {
                failure: next.failure.unwrap_or(AgentWorkFailure::PushUnknown),
            },
        };
        if let Some(build) = &mut request.build {
            build.work = Some(next);
        }
        request.tell_of_build(news, termloop_platform::generate_opaque_id(), now);
        self.keep_request(request).is_ok()
    }

    fn start_request_build(&mut self, mut request: RequestRecord, now: u64) -> bool {
        let open = self
            .store
            .agent_work()
            .iter()
            .filter(|work| work.project_id == request.project_id && !work.state.is_over())
            .count();
        if open >= AGENT_WORK_OPEN_MAX {
            return self.tell_why_a_build_waits(request, TOO_MANY_OPEN, now);
        }
        let (Some(definition), Some(build)) = (&request.definition, &mut request.build) else {
            return false;
        };
        build.attempts += 1;
        let approved = AgentWorkRequest::new(request.id.clone(), definition);
        let work = AgentWorkRecord {
            id: termloop_platform::generate_uuid_v4(),
            project_id: request.project_id.clone(),
            request_id: format!("request:{}:{}", request.id, build.attempts),
            source: AgentWorkSource::Request,
            // Who approved it is on the request.
            requested_by: PlaybookDecisionActor::Local,
            base_branch: build.base_branch.clone(),
            title: approved.work_title(),
            instructions: INSTRUCTIONS.into(),
            team_agent_id: build.team_agent_id.clone(),
            team_agent_name: build.team_agent_name.clone(),
            created_at_epoch_ms: now,
            state: AgentWorkState::Queued,
            started_at_epoch_ms: None,
            finished_at_epoch_ms: None,
            repository: None,
            base_commit: None,
            branch: None,
            pushed_commit: None,
            pull_request_number: None,
            summary: None,
            failure: None,
            detail: None,
            commands: None,
            origin: None,
            request: Some(approved),
            finding: None,
        };
        build.work = Some(RequestBuildWork {
            id: work.id.clone(),
            state: AgentWorkState::Queued,
            failure: None,
            repository: None,
            pull_request_number: None,
        });
        request.updated_at_epoch_ms = now;
        self.store
            .start_request_build(&self.write_authority, request, work)
            .is_ok()
    }

    /// Once for each reason of an attempt.
    fn tell_why_a_build_waits(
        &mut self,
        mut request: RequestRecord,
        reason: &str,
        now: u64,
    ) -> bool {
        let Some(build) = &mut request.build else {
            return false;
        };
        if build.told_waits.iter().any(|told| told == reason) {
            return false;
        }
        build.told_waits.push(reason.to_owned());
        request.tell_of_build(
            RequestBuildNews::Waits {
                reason: reason.to_owned(),
            },
            termloop_platform::generate_opaque_id(),
            now,
        );
        self.keep_request(request).is_ok()
    }

    /// Has the same definition built once more, after a build that failed or
    /// was cancelled. False when there is none.
    pub(super) fn retry_request_build(
        &mut self,
        mut request: RequestRecord,
        now: u64,
    ) -> Result<bool, CoreError> {
        let Some(build) = request
            .build
            .as_mut()
            .filter(|build| build.may_be_tried_again())
        else {
            return Ok(false);
        };
        build.work = None;
        build.told_waits.clear();
        request.updated_at_epoch_ms = now;
        self.keep_request(request.clone())?;
        self.advance_request_build(request, now);
        Ok(true)
    }

    /// What a new request of the Project is made with.
    pub(super) fn build_of_new_request(&self, project_id: &str) -> Option<RequestBuild> {
        let flow = self.store.request_flow(project_id)?.build.clone()?;
        let name = self.build_agent_name(&flow);
        Some(RequestBuild::new(flow, name))
    }

    fn build_agent_name(&self, flow: &RequestFlowBuild) -> String {
        self.team_agent(Some(&flow.team_agent_id))
            .map_or_else(|| flow.team_agent_id.clone(), |agent| agent.name)
    }

    pub(super) fn request_build_value(&self, request: &RequestRecord) -> Option<Value> {
        let build = request.build.as_ref()?;
        let mut value = json!({
            "teamAgentName": build.team_agent_name,
            "baseBranch": build.base_branch,
        });
        let told = build.told_waits.last().map(String::as_str);
        let waits = match &build.work {
            None => told.filter(|_| request.state == RequestState::Approved),
            Some(work) => {
                // Its own record is ahead of what the thread was told.
                let current = self.agent_work_record(&work.id);
                let state = current.map_or(work.state, |current| current.state);
                value["workId"] = json!(work.id);
                value["state"] = json!(state);
                if let Some(failure) = current.map_or(work.failure, |current| current.failure) {
                    value["failure"] = json!(failure);
                }
                if let Some(number) = work.pull_request_number {
                    value["pullRequestNumber"] = json!(number);
                }
                if let Some(url) = work.pull_request_url() {
                    value["pullRequestUrl"] = json!(url);
                }
                self.agent_work_wait_reason(&work.id)
                    .filter(|_| state == AgentWorkState::Queued)
            }
        };
        if let Some(reason) = waits {
            value["waitReason"] = json!(reason);
        }
        Some(value)
    }

    pub(crate) fn get_request_flow(&self, params: Value) -> Result<Value, CoreError> {
        let project_id = required_string(&params, "projectId")?;
        if !self.project_exists(&project_id) {
            return Err(CoreError::NotFound);
        }
        Ok(json!({ "flow": self.request_flow_value(&project_id) }))
    }

    pub(crate) fn request_flow_value(&self, project_id: &str) -> Value {
        let mut flow = json!({
            "projectId": project_id,
            "agentName": self
                .team_agent(Some(TEAM_AGENT_PRODUCT_OWNER_ID))
                .map(|agent| agent.name),
            "channels": self
                .current_slack_links()
                .iter()
                .filter(|link| link.project_id == project_id)
                .map(|link| {
                    json!({
                        "channelId": link.channel_id,
                        "channelName": link.channel_name,
                        "approverNames": link
                            .approvers
                            .iter()
                            .map(|approver| &approver.name)
                            .collect::<Vec<_>>(),
                    })
                })
                .collect::<Vec<_>>(),
        });
        if let Some(build) = self.request_flow_build(project_id) {
            flow["build"] = self.request_flow_build_value(build);
        }
        flow
    }

    pub(crate) fn request_flow_build(&self, project_id: &str) -> Option<&RequestFlowBuild> {
        self.store.request_flow(project_id)?.build.as_ref()
    }

    pub(crate) fn request_flow_build_value(&self, build: &RequestFlowBuild) -> Value {
        json!({
            "teamAgentId": build.team_agent_id,
            "teamAgentName": self.build_agent_name(build),
            "baseBranch": build.base_branch,
        })
    }

    /// Says who builds the Project's requests from now on, or that nobody
    /// does. Only an applied proposal does this.
    pub(crate) fn set_request_flow_build(
        &mut self,
        project_id: &str,
        build: Option<RequestFlowBuild>,
    ) -> Result<(), CoreError> {
        if let Some(build) = &build {
            let refused =
                |problem: String| Err(CoreError::InvalidParams(format!("requestFlow: {problem}")));
            match self.team_agent(Some(&build.team_agent_id)) {
                None => {
                    return refused(format!(
                        "there is no Team agent \"{}\"",
                        build.team_agent_id
                    ));
                }
                Some(agent) if agent.permission != TeamAgentPermission::Write => {
                    return refused(format!(
                        "\"{}\" may not write code; name an agent with the permission write",
                        agent.name
                    ));
                }
                Some(_) => {}
            }
            if !self.is_tracked_base(project_id, &build.base_branch) {
                return refused(format!(
                    "this Project does not follow the branch \"{}\"; name one of trackedBranches",
                    build.base_branch
                ));
            }
        }
        self.store
            .set_request_flow_build(&self.write_authority, project_id, build)
            .map_err(store_error)
    }

    /// The Projects whose requests this Team agent builds, by name.
    pub(crate) fn projects_built_by(&self, team_agent_id: &str) -> Vec<&str> {
        self.store
            .projects()
            .iter()
            .filter(|project| {
                self.request_flow_build(&project.id)
                    .is_some_and(|build| build.team_agent_id == team_agent_id)
            })
            .map(|project| project.name.as_str())
            .collect()
    }
}

#[cfg(test)]
mod tests;
