//! Asking for work, cancelling it, and what the clients and the pull request
//! import read of the requests.

use termloop_domain::PlaybookActionPullRequestState;

use super::*;

impl CoreRuntime {
    /// Asks a Team agent for one piece of work. The one way to start any,
    /// whoever calls: the caller says who asks and through what, and a request
    /// it repeats is not made twice.
    pub fn start_agent_work(
        &mut self,
        params: Value,
        requested_by: PlaybookDecisionActor,
    ) -> Result<Value, CoreError> {
        let params: StartParams = serde_json::from_value(params)
            .map_err(|_| CoreError::InvalidParams("agent work".into()))?;
        // Only an answered step or an approved request is one.
        if matches!(
            params.source,
            AgentWorkSource::Workflow | AgentWorkSource::Request
        ) {
            return Err(CoreError::InvalidParams("source".into()));
        }
        let title = params.title.trim().to_owned();
        let instructions = params.instructions.replace("\r\n", "\n");
        if !valid_agent_work_title(&title) {
            return Err(CoreError::InvalidParams("title".into()));
        }
        if !valid_agent_work_instructions(&instructions) {
            return Err(CoreError::InvalidParams("instructions".into()));
        }
        if !self.project_exists(&params.project_id) {
            return Err(CoreError::NotFound);
        }
        let agent = self
            .effective_team_agents()
            .into_iter()
            .find(|agent| agent.id == params.team_agent_id);
        let work = AgentWorkRecord {
            id: termloop_platform::generate_uuid_v4(),
            project_id: params.project_id,
            request_id: params.request_id,
            source: params.source,
            requested_by,
            base_branch: params.base_branch,
            title,
            instructions,
            team_agent_id: params.team_agent_id,
            team_agent_name: agent
                .as_ref()
                .map_or_else(String::new, |agent| agent.name.clone()),
            created_at_epoch_ms: termloop_platform::current_epoch_ms(),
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
            request: None,
            finding: None,
        };
        if let Some(known) = self
            .store
            .agent_work()
            .iter()
            .find(|known| known.request_id == work.request_id)
        {
            return if known.asks_the_same_as(&work) {
                Ok(json!({"accepted": true, "work": self.project_agent_work(known)}))
            } else {
                Err(CoreError::RevisionConflict)
            };
        }
        let open = self
            .store
            .agent_work()
            .iter()
            .filter(|known| known.project_id == work.project_id && !known.state.is_over())
            .count();
        let refusal = if !self.is_tracked_base(&work.project_id, &work.base_branch) {
            Some(BASE_BRANCH_NOT_TRACKED)
        } else {
            match agent {
                None => Some(TEAM_AGENT_MISSING),
                Some(agent) if agent.permission != TeamAgentPermission::Write => {
                    Some(TEAM_AGENT_CANNOT_WRITE)
                }
                Some(_) if open >= AGENT_WORK_OPEN_MAX => Some(TOO_MANY_OPEN),
                Some(_) => None,
            }
        };
        if let Some(refusal) = refusal {
            return Ok(json!({"accepted": false, "refusal": refusal}));
        }
        let answer = json!({"accepted": true, "work": self.project_agent_work(&work)});
        self.store
            .queue_agent_work(&self.write_authority, work)
            .map_err(store_error)?;
        Ok(answer)
    }

    /// Cancels a request that waits or works. Its Session and container are
    /// removed by the caller's next sweep.
    pub fn cancel_agent_work(&mut self, params: Value) -> Result<Value, CoreError> {
        let params: CancelParams = serde_json::from_value(params)
            .map_err(|_| CoreError::InvalidParams("agent work".into()))?;
        let work = self
            .store
            .agent_work()
            .iter()
            .find(|work| work.id == params.id && work.project_id == params.project_id)
            .cloned()
            .ok_or(CoreError::NotFound)?;
        let mut refusal = None;
        if work.state != AgentWorkState::Cancelled {
            if params
                .expected_state
                .is_some_and(|expected| expected != work.state)
            {
                return Err(CoreError::RevisionConflict);
            }
            let run = self
                .agent_work
                .runs
                .iter()
                .find(|(_, run)| run.work_id == work.id)
                .map(|(run_id, run)| (run_id.clone(), run.submitting));
            if work.state.is_over() {
                refusal = Some(ALREADY_OVER);
            } else if run.as_ref().is_some_and(|(_, submitting)| *submitting) {
                refusal = Some(ALREADY_SUBMITTING);
            } else {
                let commands = run
                    .as_ref()
                    .and_then(|(run_id, _)| self.noted_run_commands(run_id));
                self.end_agent_work(
                    &work.id,
                    AgentWorkState::Cancelled,
                    WorkEnd::default(),
                    commands,
                )?;
                if let Some((run_id, _)) = run {
                    self.let_go_of_work_run(&run_id);
                }
            }
        }
        let work = self
            .agent_work_record(&params.id)
            .ok_or(CoreError::NotFound)?;
        let mut answer = json!({
            "cancelled": refusal.is_none(),
            "work": self.project_agent_work(work),
        });
        if let Some(refusal) = refusal {
            answer["refusal"] = json!(refusal);
        }
        Ok(answer)
    }

    pub(crate) fn list_agent_work(&self, params: Value) -> Result<Value, CoreError> {
        let project_id = required_string(&params, "projectId")?;
        if !self.project_exists(&project_id) {
            return Err(CoreError::NotFound);
        }
        Ok(json!({
            "work": self
                .store
                .agent_work()
                .iter()
                .rev()
                .filter(|work| work.project_id == project_id)
                .map(|work| self.project_agent_work(work))
                .collect::<Vec<_>>(),
        }))
    }

    pub(crate) fn agent_work_record(&self, work_id: &str) -> Option<&AgentWorkRecord> {
        self.store
            .agent_work()
            .iter()
            .find(|work| work.id == work_id)
    }

    pub(crate) fn project_agent_work(&self, work: &AgentWorkRecord) -> Value {
        let mut row = json!(work);
        if let Some(fields) = row.as_object_mut() {
            for private in ["requestId", "repository", "baseCommit", "origin", "request"] {
                fields.remove(private);
            }
        }
        if let Some(origin) = &work.origin {
            // An admin's words, and whoever may read the workflow finds them
            // there.
            row["instructions"] = json!("What the workflow's step says.");
            row["workflow"] = json!({
                "milestoneTitle": origin.milestone_title,
                "answer": origin.answer,
                "pullRequestNumber": origin.pull_request_number,
            });
        }
        if let Some(request) = &work.request {
            row["request"] = json!({
                "requestId": request.request_id,
                "title": request.title,
            });
        }
        if work.state == AgentWorkState::Queued
            && let Some(wait) = self.agent_work.waits.get(&work.id)
        {
            row["waitReason"] = json!(wait.reason);
        }
        if let Some(commands) = self
            .agent_work
            .runs
            .iter()
            .find(|(_, run)| run.work_id == work.id)
            .and_then(|(run_id, _)| self.noted_run_commands(run_id))
        {
            row["commands"] = json!(commands);
        }
        if let Some(task_id) = self.task_of_agent_work(work) {
            row["taskId"] = json!(task_id);
        }
        row
    }

    pub(crate) fn agent_work_wait_reason(&self, work_id: &str) -> Option<&'static str> {
        self.agent_work.waits.get(work_id).map(|wait| wait.reason)
    }

    /// Stops work nobody needs any more, unless it is over or being pushed.
    pub(crate) fn stop_agent_work(&mut self, work_id: &str) -> bool {
        let Some(project_id) = self
            .agent_work_record(work_id)
            .map(|work| work.project_id.clone())
        else {
            return false;
        };
        self.cancel_agent_work(json!({"projectId": project_id, "id": work_id}))
            .is_ok_and(|answer| answer["cancelled"] == true)
    }

    /// The Task the pull request of `work` was imported as.
    pub(crate) fn task_of_agent_work(&self, work: &AgentWorkRecord) -> Option<&str> {
        self.task_of_pull_request(
            Some(&work.project_id),
            work.repository.as_deref()?,
            work.pull_request_number?,
        )
    }

    /// Whether `team_agent_id` wrote the pull request this Task follows, or
    /// one it waited for and that its steps are now asked about.
    pub(crate) fn wrote_pull_request_of(&self, team_agent_id: &str, task_id: &str) -> bool {
        self.store.agent_work().iter().any(|work| {
            work.team_agent_id == team_agent_id
                && (self.task_of_agent_work(work) == Some(task_id)
                    || self.waited_for_work(task_id, work))
        })
    }

    fn waited_for_work(&self, task_id: &str, work: &AgentWorkRecord) -> bool {
        let (Some(repository), Some(number)) = (&work.repository, work.pull_request_number) else {
            return false;
        };
        self.store.playbook_action_runs().iter().any(|run| {
            run.waits
                && run.task_id == task_id
                && run.pull_request.as_ref().is_some_and(|opened| {
                    opened.is(repository, number)
                        && opened.state == PlaybookActionPullRequestState::Merged
                })
        })
    }

    /// The pull requests this server opened for recorded requests, each with
    /// the commits the server itself pushed to it.
    pub(crate) fn own_pull_requests(&self, project_id: &str) -> Vec<OwnPullRequest> {
        self.store
            .agent_work()
            .iter()
            .filter(|work| work.project_id == project_id)
            .filter_map(|work| {
                let fixes = self
                    .task_of_agent_work(work)
                    .into_iter()
                    .flat_map(|task_id| {
                        self.store
                            .playbook_fixer_runs()
                            .iter()
                            .filter(move |run| run.task_id == task_id)
                            .filter_map(|run| run.pushed_commit.clone())
                    });
                Some(OwnPullRequest {
                    repository: work.repository.clone()?,
                    number: work.pull_request_number?,
                    branch: work.branch.clone()?,
                    commits: work.pushed_commit.iter().cloned().chain(fixes).collect(),
                })
            })
            .chain(
                self.store
                    .playbook_action_runs()
                    .iter()
                    .filter(|run| run.project_id == project_id)
                    .flat_map(|run| &run.opened)
                    .map(|opened| OwnPullRequest {
                        repository: opened.repository.clone(),
                        number: opened.number,
                        branch: opened.branch.clone(),
                        commits: opened.commits.clone(),
                    }),
            )
            .collect()
    }
}
