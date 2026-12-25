//! Work a person, a workflow, or an approved request asks a Team agent for.
//!
//! One operation starts it for every person, `workflow_pull_request.rs` for a
//! step that was answered, and `request/build.rs` for an approved definition:
//! the request is recorded and waits its turn, in the order requests were
//! made, with a typed reason a person can act on. When everything it needs is there it gets a workspace at the newest
//! commit of its base branch and a container of its own, exactly as a step's
//! fixer does, and its agent starts. Only the run's own submission
//! (`submission.rs`) can push, and only to a new branch the server names. The
//! pull request it opens then walks the Playbook like any other.
//!
//! Requests live in the store; why one waits and which run belongs to it live
//! in memory. After a restart a request whose agent had not started waits
//! again, and one that was working has failed.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};
use termloop_domain::{
    AGENT_WORK_DETAIL_MAX_BYTES, AGENT_WORK_IN_FLIGHT_MAX, AGENT_WORK_OPEN_MAX,
    AgentLaunchSelection, AgentRunNote, AgentWorkFailure, AgentWorkFinding, AgentWorkRecord,
    AgentWorkSource, AgentWorkState, PlaybookDecisionActor, PlaybookRunCommands,
    ProjectRunEnvironment, TaskSourceProvider, TeamAgent, TeamAgentPermission, agent_work_branch,
    fold_case, may_not_be_public, valid_agent_work_instructions, valid_agent_work_title,
};
use termloop_providers::GitHubAppFailure;

use crate::companion_integrations::repository_pull_requests::observe_project_github_repository;
use crate::runtime::playbook_evaluation::run_container::RunContainer;
use crate::runtime::playbook_evaluation::workspace::fixer_lease::FIXER_WORKSPACE_FAILED;
use crate::runtime::playbook_evaluation::workspace::{
    EvaluationWorkspaceFailure, EvaluationWorkspacePlan, NO_FREE_WORKSPACE, PreparedEvaluation,
};
use crate::runtime::playbook_fixer::submission::{clean_summary, one_line};
use crate::runtime::playbook_fixer::{
    ChangeSubmissionRefusal, FIXER_SUBMISSIONS_MAX, GITHUB_APP_MISSING, GITHUB_TOKEN_REJECTED,
    GITHUB_UNAVAILABLE, may_push_to,
};
use crate::session_launch::{AgentLaunchPlan, AgentMcpRole};
use crate::task_source::OwnPullRequest;
use crate::team_agents::{TEAM_AGENT_MISSING, TEAM_AGENT_UNAVAILABLE};
use crate::{CoreError, CoreRuntime, required_string, store_error};

#[cfg(any(test, feature = "local-work-host"))]
mod local_host;
mod requests;
pub(crate) mod submission;
#[cfg(test)]
pub(crate) mod tests;

use submission::{WorkDestination, WorkHost, WorkOrigin};
pub use submission::{WorkOutcome, WorkRefusal, WorkSubmission};

/// The pause before a waiting request is tried again by itself.
const WAIT_RETRY_MS: u64 = 60 * 1_000;

// Why a request waits or is refused, beside the reasons a fixer has.
const PROJECT_LIMIT: &str = "projectLimit";
const BASE_BRANCH_NOT_TRACKED: &str = "baseBranchNotTracked";
const TEAM_AGENT_CANNOT_WRITE: &str = "teamAgentCannotWrite";
const REPOSITORY_UNAVAILABLE: &str = "repositoryUnavailable";
const GITHUB_TOKEN_PULL_REQUESTS_READ: &str = "githubTokenPullRequestsRead";
const GITHUB_APP_PULL_REQUESTS_READ: &str = "githubAppPullRequestsRead";
const TOO_MANY_OPEN: &str = "tooManyOpen";
const ALREADY_OVER: &str = "alreadyOver";
const ALREADY_SUBMITTING: &str = "alreadySubmitting";

#[derive(Default)]
pub(crate) struct AgentWorkRuntime {
    /// Why each queued request that was tried waits, by request.
    waits: HashMap<String, WorkWait>,
    /// The run being prepared for a request outside the core lock.
    preparing: HashMap<String, String>,
    /// By run, as its workspace is leased.
    pub(crate) runs: HashMap<String, WorkRun>,
    /// Stands in for GitHub in tests and in trials, see `local_host`.
    pub(crate) host: Option<Arc<dyn WorkHost>>,
}

struct WorkWait {
    reason: &'static str,
    retry_at_epoch_ms: u64,
    /// Found out by asking GitHub or the engine, which is not done again
    /// before then. Every other reason is looked at on each pass.
    asked: bool,
}

pub(crate) struct WorkRun {
    work_id: String,
    session_id: String,
    runtime_epoch: u64,
    pub(crate) container: Arc<RunContainer>,
    checkout: PathBuf,
    destination: WorkDestination,
    base_commit: String,
    submissions: u32,
    submitting: bool,
    last_refusal: Option<String>,
    /// What its commands had done when it last submitted.
    submitted_commands: Option<PlaybookRunCommands>,
}

impl AgentWorkRuntime {
    /// Each run with the work it is for and its agent's Session.
    pub(crate) fn sessions(&self) -> impl Iterator<Item = (&str, &str, &str)> {
        self.runs.iter().map(|(run_id, run)| {
            (
                run_id.as_str(),
                run.work_id.as_str(),
                run.session_id.as_str(),
            )
        })
    }

    /// The requests that wait for another run to end: with as many at work as
    /// a Project may have, none of its workspaces is free either.
    pub(crate) fn waiting_for_a_workspace(&self) -> impl Iterator<Item = &str> {
        self.waits
            .iter()
            .filter(|(_, wait)| matches!(wait.reason, NO_FREE_WORKSPACE | PROJECT_LIMIT))
            .map(|(work_id, _)| work_id.as_str())
    }

    pub(crate) fn has_session(&self, session_id: &str) -> bool {
        self.runs.values().any(|run| run.session_id == session_id)
    }
}

/// Why a prepared request does not start.
enum Stop {
    /// It waits in the queue, for a reason a person can act on.
    Wait(&'static str),
    Fail(AgentWorkFailure, String),
}

/// What a request needs from outside the core lock before its agent starts.
pub struct AgentWorkPreparation {
    work_id: String,
    run_id: String,
    host: Arc<dyn WorkHost>,
    project_folder: PathBuf,
    /// What a workflow answered about lies there, so nowhere else will do.
    only_repository: Option<String>,
    base_branch: String,
    branch: String,
    kept_branches: Vec<String>,
    workspace: EvaluationWorkspacePlan,
}

pub struct PreparedAgentWork {
    work_id: String,
    run_id: String,
    outcome: Result<(WorkDestination, PreparedEvaluation), Stop>,
}

impl AgentWorkPreparation {
    /// What to settle when the preparation itself stops unexpectedly.
    pub fn unprepared(&self) -> PreparedAgentWork {
        PreparedAgentWork {
            work_id: self.work_id.clone(),
            run_id: self.run_id.clone(),
            outcome: Err(Stop::Wait(FIXER_WORKSPACE_FAILED)),
        }
    }

    /// Blocking: GitHub, Git, and the container. Never call it under the core
    /// lock. Nothing is built before GitHub said that this server may push the
    /// branch and open its pull request.
    pub fn prepare(self) -> PreparedAgentWork {
        PreparedAgentWork {
            work_id: self.work_id.clone(),
            run_id: self.run_id.clone(),
            outcome: self.prepare_workspace(),
        }
    }

    fn prepare_workspace(self) -> Result<(WorkDestination, PreparedEvaluation), Stop> {
        let repository = observe_project_github_repository(&self.project_folder)
            .map_err(|_| Stop::Wait(REPOSITORY_UNAVAILABLE))?;
        if self.only_repository.as_ref().is_some_and(|only| {
            !only.eq_ignore_ascii_case(&format!("{}/{}", repository.owner, repository.name))
        }) {
            return Err(Stop::Wait(REPOSITORY_UNAVAILABLE));
        }
        may_push_to(&*self.host, &repository).map_err(Stop::Wait)?;
        match self.host.may_open_pull_requests(&repository) {
            Ok(true) => {}
            Ok(false) => return Err(Stop::Wait(GITHUB_APP_PULL_REQUESTS_READ)),
            Err(GitHubAppFailure::TokenRejected) => return Err(Stop::Wait(GITHUB_TOKEN_REJECTED)),
            Err(GitHubAppFailure::TokenRefused) => {
                return Err(Stop::Wait(GITHUB_TOKEN_PULL_REQUESTS_READ));
            }
            Err(_) => return Err(Stop::Wait(GITHUB_UNAVAILABLE)),
        }
        let name = format!("{}/{}", repository.owner, repository.name);
        let destination = WorkDestination {
            host: self.host,
            repository,
            branch: self.branch,
            base_branch: self.base_branch,
            kept_branches: self.kept_branches,
        };
        destination
            .branch_is_free()
            .map_err(|refusal| match refusal.kind {
                AgentWorkFailure::BranchRefused => Stop::Fail(refusal.kind, refusal.failure.reason),
                _ => Stop::Wait(GITHUB_UNAVAILABLE),
            })?;
        let prepared = self
            .workspace
            .with_repository(name)
            .prepare()
            .map_err(|failure| {
                Stop::Wait(match failure {
                    EvaluationWorkspaceFailure::Run(failure) => failure.reason(),
                    _ => FIXER_WORKSPACE_FAILED,
                })
            })?;
        Ok((destination, prepared))
    }
}

/// How a request ended, beside when.
#[derive(Default)]
struct WorkEnd {
    failure: Option<AgentWorkFailure>,
    detail: Option<String>,
    pushed_commit: Option<String>,
    pull_request_number: Option<u64>,
    summary: Option<String>,
    finding: Option<AgentWorkFinding>,
}

impl WorkEnd {
    fn failed(failure: AgentWorkFailure, detail: impl Into<String>) -> Self {
        Self {
            failure: Some(failure),
            detail: Some(detail.into()),
            ..Self::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StartParams {
    project_id: String,
    request_id: String,
    source: AgentWorkSource,
    base_branch: String,
    title: String,
    instructions: String,
    team_agent_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CancelParams {
    project_id: String,
    id: String,
    expected_state: Option<AgentWorkState>,
}

impl CoreRuntime {
    pub(crate) fn is_tracked_base(&self, project_id: &str, branch: &str) -> bool {
        self.store
            .task_source_configurations()
            .iter()
            .any(|source| {
                source.project_id == project_id
                    && source.provider == TaskSourceProvider::GithubPullRequests
                    && source.enabled
                    && source
                        .tracked_branches
                        .iter()
                        .any(|tracked| tracked == branch)
            })
    }

    /// What must hold from the start of a request's preparation to its push.
    #[allow(clippy::type_complexity)]
    fn agent_work_needs(
        &self,
        work: &AgentWorkRecord,
    ) -> Result<((TeamAgent, AgentLaunchSelection), ProjectRunEnvironment), &'static str> {
        if !self.is_tracked_base(&work.project_id, &work.base_branch) {
            return Err(BASE_BRANCH_NOT_TRACKED);
        }
        let agent = self.launchable_team_agent(&work.team_agent_id)?;
        if agent.0.permission != TeamAgentPermission::Write {
            return Err(TEAM_AGENT_CANNOT_WRITE);
        }
        Ok((agent, self.environment_for_changes(&work.project_id)?))
    }

    /// Tries every waiting request once, the oldest first, and returns those
    /// whose preparation can start now, and whether anything a client shows
    /// changed. One that lacks something does not hold up the others.
    pub fn plan_due_agent_work(&mut self, now: u64) -> (Vec<AgentWorkPreparation>, bool) {
        let queued = self
            .store
            .agent_work()
            .iter()
            .filter(|work| work.state == AgentWorkState::Queued)
            // Its developer was turned off: the workflow takes it back.
            .filter(|work| !self.agent_work_is_dropped(work))
            .cloned()
            .collect::<Vec<_>>();
        self.agent_work
            .waits
            .retain(|id, _| queued.iter().any(|work| work.id == *id));
        let mut due = Vec::new();
        let mut changed = false;
        for work in queued {
            let known = self.agent_work.waits.get(&work.id);
            if known.is_some_and(|wait| wait.asked && wait.retry_at_epoch_ms > now) {
                continue;
            }
            let shown = known.map(|wait| wait.reason);
            match self.plan_agent_work_preparation(&work) {
                Ok(preparation) => {
                    self.agent_work.waits.remove(&work.id);
                    due.push(preparation);
                    changed = true;
                }
                Err(reason) => {
                    changed |= shown != Some(reason);
                    self.agent_work.waits.insert(
                        work.id,
                        WorkWait {
                            reason,
                            retry_at_epoch_ms: now.saturating_add(WAIT_RETRY_MS),
                            asked: false,
                        },
                    );
                }
            }
        }
        (due, changed)
    }

    fn plan_agent_work_preparation(
        &mut self,
        work: &AgentWorkRecord,
    ) -> Result<AgentWorkPreparation, &'static str> {
        let (_, environment) = self.agent_work_needs(work)?;
        let in_flight = self
            .store
            .agent_work()
            .iter()
            .filter(|other| {
                other.project_id == work.project_id
                    && matches!(
                        other.state,
                        AgentWorkState::Preparing | AgentWorkState::Working
                    )
            })
            .count();
        if in_flight >= AGENT_WORK_IN_FLIGHT_MAX {
            return Err(PROJECT_LIMIT);
        }
        let host: Arc<dyn WorkHost> = match &self.agent_work.host {
            Some(host) => host.clone(),
            None => Arc::new(
                self.github_client
                    .as_ref()
                    .ok_or(GITHUB_APP_MISSING)?
                    .app()
                    .clone(),
            ),
        };
        let project_folder = self
            .store
            .projects()
            .iter()
            .find(|project| project.id == work.project_id)
            .map(|project| PathBuf::from(&project.folder_path))
            .ok_or(REPOSITORY_UNAVAILABLE)?;
        let run_id = termloop_platform::generate_uuid_v4();
        let workspace = self.lease_work_workspace(&run_id, work, environment)?;
        let preparing = AgentWorkRecord {
            state: AgentWorkState::Preparing,
            ..work.clone()
        };
        if self
            .store
            .advance_agent_work(&self.write_authority, preparing)
            .is_err()
        {
            self.end_fixer_workspace(&run_id);
            return Err(FIXER_WORKSPACE_FAILED);
        }
        self.agent_work
            .preparing
            .insert(work.id.clone(), run_id.clone());
        Ok(AgentWorkPreparation {
            work_id: work.id.clone(),
            run_id,
            host,
            project_folder,
            only_repository: self.repository_of_workflow_work(work),
            base_branch: work.base_branch.clone(),
            branch: agent_work_branch(&work.id, &work.title, work.source),
            kept_branches: self.kept_branches(&work.project_id),
            workspace,
        })
    }

    /// When the next waiting request or running agent is due, for the
    /// server's scheduler.
    pub fn next_agent_work_due_epoch_ms(&self) -> Option<u64> {
        self.store
            .agent_work()
            .iter()
            .filter(|work| work.state == AgentWorkState::Queued)
            .map(|work| {
                self.agent_work
                    .waits
                    .get(&work.id)
                    .map_or(0, |wait| wait.retry_at_epoch_ms)
            })
            .chain(
                self.agent_work
                    .runs
                    .values()
                    .filter(|run| !run.submitting)
                    .map(|run| run.container.ends_at_epoch_ms()),
            )
            .min()
    }

    /// Starts the prepared request. `None` when it waits, failed, or was
    /// cancelled. The caller launches the plan and reports a launch that
    /// failed.
    pub fn settle_agent_work(
        &mut self,
        prepared: PreparedAgentWork,
    ) -> Option<(String, Box<AgentLaunchPlan>)> {
        let PreparedAgentWork {
            work_id,
            run_id,
            outcome,
        } = prepared;
        if let Ok((_, prepared)) = &outcome {
            self.settle_fixer_workspace(&run_id, prepared);
        }
        // Cancelled meanwhile, or its Project is gone.
        let current = self.agent_work.preparing.get(&work_id) == Some(&run_id);
        if current {
            self.agent_work.preparing.remove(&work_id);
        }
        let work = self
            .agent_work_record(&work_id)
            .filter(|work| current && work.state == AgentWorkState::Preparing)
            .cloned();
        let Some(work) = work else {
            self.end_fixer_workspace(&run_id);
            return None;
        };
        if self.agent_work_is_dropped(&work) {
            // Back in the queue, from where the workflow takes it back.
            let queued = AgentWorkRecord {
                state: AgentWorkState::Queued,
                ..work
            };
            let _ = self.store.advance_agent_work(&self.write_authority, queued);
            self.end_fixer_workspace(&run_id);
            return None;
        }
        let started = outcome.and_then(|(destination, prepared)| {
            self.start_prepared_agent_work(&run_id, &work, destination, prepared)
                .map_err(Stop::Wait)
        });
        match started {
            Ok(plan) => return Some((run_id, plan)),
            Err(Stop::Wait(reason)) => {
                let queued = AgentWorkRecord {
                    state: AgentWorkState::Queued,
                    ..work
                };
                self.agent_work.waits.insert(
                    work_id,
                    WorkWait {
                        reason,
                        retry_at_epoch_ms: termloop_platform::current_epoch_ms()
                            .saturating_add(WAIT_RETRY_MS),
                        asked: true,
                    },
                );
                let _ = self.store.advance_agent_work(&self.write_authority, queued);
            }
            Err(Stop::Fail(failure, detail)) => {
                let _ = self.end_agent_work(
                    &work_id,
                    AgentWorkState::Failed,
                    WorkEnd::failed(failure, detail),
                    None,
                );
            }
        }
        self.end_fixer_workspace(&run_id);
        None
    }

    /// Whether the developer of the change this work is for was turned off
    /// before it started.
    fn agent_work_is_dropped(&self, work: &AgentWorkRecord) -> bool {
        work.origin.as_ref().is_some_and(|origin| {
            self.store
                .playbook_action_runs()
                .iter()
                .find(|run| run.id == origin.action_run_id)
                .is_some_and(|run| !self.action_may_start(run))
        })
    }

    fn start_prepared_agent_work(
        &mut self,
        run_id: &str,
        work: &AgentWorkRecord,
        destination: WorkDestination,
        prepared: PreparedEvaluation,
    ) -> Result<Box<AgentLaunchPlan>, &'static str> {
        let (agent, environment) = self.agent_work_needs(work)?;
        let writer = agent.0.clone();
        let run = prepared.run.clone().ok_or(FIXER_WORKSPACE_FAILED)?;
        if !environment.lets_go_on(run.container.environment()) {
            return Err(FIXER_WORKSPACE_FAILED);
        }
        let protected_paths = self
            .effective_run_environment(&work.project_id)
            .effective_protected_paths();
        let plan = self
            .plan_agent_work(run_id, work, agent, protected_paths, &prepared)
            .ok()
            .flatten()
            .ok_or(TEAM_AGENT_UNAVAILABLE)?;
        let working = AgentWorkRecord {
            state: AgentWorkState::Working,
            started_at_epoch_ms: Some(termloop_platform::current_epoch_ms()),
            repository: Some(format!(
                "{}/{}",
                destination.repository.owner, destination.repository.name
            )),
            base_commit: Some(prepared.workspace.commit.clone()),
            branch: Some(destination.branch.clone()),
            ..work.clone()
        };
        self.store
            .advance_agent_work(&self.write_authority, working)
            .map_err(|_| FIXER_WORKSPACE_FAILED)?;
        let note = AgentRunNote {
            unbuilt: run.container.unbuilt_source(),
            ..AgentRunNote::default()
        };
        self.note_agent_run(&work.project_id, &work.id, None, Some(&writer), note);
        let (session_id, runtime_epoch) = plan.session_identity();
        self.occupy_evaluation_workspace(run_id, &session_id);
        self.agent_work.runs.insert(
            run_id.to_owned(),
            WorkRun {
                work_id: work.id.clone(),
                session_id,
                runtime_epoch,
                container: run.container,
                checkout: prepared.workspace.directory.into(),
                destination,
                base_commit: prepared.workspace.commit,
                submissions: 0,
                submitting: false,
                last_refusal: None,
                submitted_commands: None,
            },
        );
        Ok(Box::new(plan))
    }

    pub(crate) fn agent_work_may_start(
        &self,
        run_id: &str,
        session_id: &str,
        runtime_epoch: u64,
    ) -> bool {
        self.agent_work.runs.get(run_id).is_some_and(|run| {
            run.session_id == session_id
                && run.runtime_epoch == runtime_epoch
                && self.work_run_is_current(run)
        })
    }

    /// Whether everything that let this run start still holds.
    fn work_run_is_current(&self, run: &WorkRun) -> bool {
        self.agent_work_record(&run.work_id)
            .filter(|work| work.state == AgentWorkState::Working)
            .filter(|work| self.workflow_no_longer_asks_for(work).is_none())
            .and_then(|work| self.agent_work_needs(work).ok())
            .is_some_and(|(_, environment)| environment.lets_go_on(run.container.environment()))
    }

    /// The run of this token's own Session. The token decides which run it is;
    /// nothing the caller says is looked at.
    pub(crate) fn authenticated_work_run(&self, token: &str) -> Result<&WorkRun, CoreError> {
        self.work_run_of_token(token).map(|(_, run)| run)
    }

    fn work_run_of_token(&self, token: &str) -> Result<(String, &WorkRun), CoreError> {
        let principal = self.mcp_authorizer.authenticate(token)?;
        let AgentMcpRole::AgentWork { run_id } = principal.role() else {
            return Err(CoreError::CapabilityDenied);
        };
        self.agent_work
            .runs
            .get(run_id)
            .filter(|run| {
                self.change_run_is_live(&principal, run_id, &run.session_id, run.runtime_epoch)
                    && self.work_run_is_current(run)
            })
            .map(|run| (run_id.clone(), run))
            .ok_or(CoreError::CapabilityDenied)
    }

    /// What the caller's own run says about the cause it looked for. `None`
    /// goes on to submit its change; otherwise the run ended with nothing read
    /// from its container and nothing pushed, and this is its answer.
    pub fn settle_work_cause(
        &mut self,
        token: &str,
        outcome: Option<&str>,
        summary: &str,
    ) -> Result<Option<Value>, CoreError> {
        let refused = CoreError::ChangeSubmissionRefused;
        let unavailable = || refused(ChangeSubmissionRefusal::NotAvailable);
        let (run_id, run) = self.work_run_of_token(token).map_err(|_| unavailable())?;
        let finds_cause = self
            .agent_work_record(&run.work_id)
            .and_then(|work| work.origin.as_ref())
            .is_some_and(|origin| origin.finds_cause);
        if run.submitting {
            return Err(refused(ChangeSubmissionRefusal::Busy));
        }
        let finding = match (finds_cause, outcome) {
            (_, Some("change")) | (false, None) => return Ok(None),
            (false, Some(_)) => return Err(refused(ChangeSubmissionRefusal::OutcomeNotAsked)),
            (true, Some("notCausedByThisChange")) => AgentWorkFinding::NotCausedByChange,
            (true, Some("unsure")) => AgentWorkFinding::Unsure,
            (true, _) => return Err(refused(ChangeSubmissionRefusal::OutcomeMissing)),
        };
        let reason = clean_summary(summary).ok_or(refused(ChangeSubmissionRefusal::Summary))?;
        let commands = self.noted_run_commands(&run_id);
        self.finish_work_run(
            &run_id,
            AgentWorkState::NothingToSubmit,
            WorkEnd {
                detail: Some(reason),
                finding: Some(finding),
                ..WorkEnd::default()
            },
            commands,
        );
        Ok(Some(json!({"status": "noted", "submissionsLeft": 0})))
    }

    /// Plans the submission of what the caller's own run changed.
    pub fn plan_work_submission(
        &mut self,
        token: &str,
        summary: &str,
    ) -> Result<WorkSubmission, CoreError> {
        let refused = CoreError::ChangeSubmissionRefused;
        let unavailable = || refused(ChangeSubmissionRefusal::NotAvailable);
        let (run_id, run) = self.work_run_of_token(token).map_err(|_| unavailable())?;
        let work = self
            .agent_work_record(&run.work_id)
            .ok_or_else(unavailable)?;
        if run.submitting {
            return Err(refused(ChangeSubmissionRefusal::Busy));
        }
        let summary = clean_summary(summary).ok_or(refused(ChangeSubmissionRefusal::Summary))?;
        // It read what others can influence, and nobody looks before it is
        // public.
        if (work.origin.is_some() || work.request.is_some()) && may_not_be_public(&summary) {
            return Err(refused(ChangeSubmissionRefusal::NotForThePublic));
        }
        let submission = WorkSubmission {
            run_id: run_id.clone(),
            signed_in: self.signed_in_accounts(),
            container: run.container.clone(),
            checkout: run.checkout.clone(),
            state_directory: self.store.state_directory().to_path_buf(),
            destination: WorkDestination {
                kept_branches: self.kept_branches(&work.project_id),
                ..run.destination.clone()
            },
            base_commit: run.base_commit.clone(),
            protected_paths: self
                .effective_run_environment(&work.project_id)
                .effective_protected_paths(),
            summary,
            origin: WorkOrigin {
                work_id: work.id.clone(),
                requested_by: match &work.requested_by {
                    PlaybookDecisionActor::Local => "someone at the server itself".into(),
                    PlaybookDecisionActor::Device { device_name, .. } => device_name.clone(),
                },
                source: work.source.label(),
                team_agent: work.team_agent_name.clone(),
                title: work.title.clone(),
                instructions: work.instructions.clone(),
                answered: work.origin.clone(),
                approved: work.request.clone(),
                unbuilt: run.container.unbuilt(),
            },
        };
        let commands = self.noted_run_commands(&run_id);
        if let Some(run) = self.agent_work.runs.get_mut(&run_id) {
            run.submitting = true;
            run.submitted_commands = commands;
            run.submissions += 1;
        }
        Ok(submission)
    }

    /// Asked right before a push, when all else is done.
    pub fn agent_work_may_push(&self, run_id: &str) -> bool {
        self.agent_work.runs.get(run_id).is_some_and(|run| {
            run.submitting
                && self.work_run_is_current(run)
                && self.agent_work_record(&run.work_id).is_some_and(|work| {
                    let branch = fold_case(&run.destination.branch);
                    !self
                        .kept_branches(&work.project_id)
                        .iter()
                        .any(|kept| fold_case(kept) == branch)
                })
        })
    }

    /// Takes a submission's outcome and says what the agent is answered. A
    /// push, a refusal nothing can change, and the last submission end the run.
    pub fn settle_work_submission(
        &mut self,
        submission: &WorkSubmission,
        outcome: Result<WorkOutcome, WorkRefusal>,
    ) -> Value {
        let run_id = &submission.run_id;
        let mut left = 0;
        let mut submitted_commands = None;
        if let Some(run) = self.agent_work.runs.get_mut(run_id) {
            run.submitting = false;
            left = FIXER_SUBMISSIONS_MAX.saturating_sub(run.submissions);
            submitted_commands = run.submitted_commands;
        }
        match outcome {
            Ok(WorkOutcome {
                pushed,
                pull_request,
            }) => {
                let end = WorkEnd {
                    pushed_commit: Some(pushed.commit.clone()),
                    summary: Some(submission.summary.clone()),
                    ..WorkEnd::default()
                };
                let (state, end) = match pull_request {
                    Ok(number) => (
                        AgentWorkState::PushedAndOpened,
                        WorkEnd {
                            pull_request_number: Some(number),
                            ..end
                        },
                    ),
                    Err(reason) => (
                        AgentWorkState::Failed,
                        WorkEnd {
                            failure: Some(AgentWorkFailure::PullRequestNotOpened),
                            detail: Some(format!(
                                "{reason}. The change is on its branch, where a person can open one."
                            )),
                            ..end
                        },
                    ),
                };
                self.finish_work_run(run_id, state, end, submitted_commands);
                json!({
                    "status": "pushed",
                    "commit": pushed.commit,
                    "files": pushed.files,
                    "ignoredLeftOut": pushed.ignored,
                    "submissionsLeft": 0,
                })
            }
            Err(WorkRefusal { kind, failure }) => {
                let left = if failure.last { 0 } else { left };
                if left == 0 {
                    let commands = self.noted_run_commands(run_id);
                    self.finish_work_run(
                        run_id,
                        AgentWorkState::Failed,
                        WorkEnd::failed(kind, failure.reason.clone()),
                        commands,
                    );
                } else if let Some(run) = self.agent_work.runs.get_mut(run_id) {
                    run.last_refusal = Some(failure.reason.clone());
                }
                json!({
                    "status": "refused",
                    "reason": failure.reason,
                    "submissionsLeft": left,
                })
            }
        }
    }

    pub fn fail_agent_work_launch(&mut self, run_id: &str) {
        self.finish_work_run(
            run_id,
            AgentWorkState::Failed,
            WorkEnd::failed(
                AgentWorkFailure::AgentCouldNotStart,
                "The agent could not start on the server.",
            ),
            None,
        );
    }

    /// Ends every run whose agent is gone, whose time is over, or whose
    /// settings changed. One that is submitting ends with its submission.
    /// Returns whether any ended.
    pub fn end_finished_agent_work(&mut self, now: u64) -> bool {
        let ended = self
            .agent_work
            .runs
            .iter()
            .filter(|(_, run)| !run.submitting)
            .filter_map(|(id, run)| {
                let exited = self.store.sessions().iter().any(|session| {
                    session.id == run.session_id
                        && (session.lifecycle_state != "running"
                            || session.runtime_epoch != run.runtime_epoch)
                });
                let refused = run
                    .last_refusal
                    .as_ref()
                    .map(|refusal| format!(" Its last submission was refused: {refusal}"))
                    .unwrap_or_default();
                let failed = |failure, reason: &str| {
                    (
                        AgentWorkState::Failed,
                        WorkEnd::failed(failure, format!("{reason}{refused}")),
                    )
                };
                let (state, end) = if !self.work_run_is_current(run) {
                    failed(
                        AgentWorkFailure::SettingsChanged,
                        "Its agent, its base branch, or the Project's settings changed before a change was pushed.",
                    )
                } else if exited && run.last_refusal.is_some() {
                    failed(
                        AgentWorkFailure::SubmissionRefused,
                        "The agent ended without a change it could submit.",
                    )
                } else if exited {
                    (AgentWorkState::NothingToSubmit, WorkEnd::default())
                } else if now >= run.container.ends_at_epoch_ms() {
                    failed(AgentWorkFailure::TimedOut, "The agent ran out of time.")
                } else {
                    return None;
                };
                Some((id.clone(), state, end))
            })
            .collect::<Vec<_>>();
        let any = !ended.is_empty();
        for (id, state, end) in ended {
            let commands = self.noted_run_commands(&id);
            self.finish_work_run(&id, state, end, commands);
        }
        any
    }

    /// Ends the caller's own run when its container went over its disk budget.
    /// Whether the caller is such a run at all.
    pub(crate) fn end_work_over_disk_limit(&mut self, token: &str) -> bool {
        let Ok((run_id, run)) = self.work_run_of_token(token) else {
            return false;
        };
        // What was read for a submission may still be pushed, and that
        // submission then says how the run ended.
        if run.container.is_over_disk_budget() && !run.container.changes_were_read() {
            let commands = self.noted_run_commands(&run_id);
            self.finish_work_run(
                &run_id,
                AgentWorkState::Failed,
                WorkEnd::failed(
                    AgentWorkFailure::RunDiskLimit,
                    "The run used more disk space than the Project allows and was stopped.",
                ),
                commands,
            );
        }
        true
    }

    fn finish_work_run(
        &mut self,
        run_id: &str,
        state: AgentWorkState,
        end: WorkEnd,
        commands: Option<PlaybookRunCommands>,
    ) {
        if let Some(work_id) = self.let_go_of_work_run(run_id) {
            // Its Project may be gone, and its record with it.
            let _ = self.end_agent_work(&work_id, state, end, commands);
        }
    }

    /// Its Session and workspace are then swept like an evaluator's.
    fn let_go_of_work_run(&mut self, run_id: &str) -> Option<String> {
        let run = self.agent_work.runs.remove(run_id)?;
        self.mcp_authorizer.remove(&run.session_id);
        self.pending_agent_forks.remove(&run.session_id);
        Some(run.work_id)
    }

    fn end_agent_work(
        &mut self,
        work_id: &str,
        state: AgentWorkState,
        end: WorkEnd,
        commands: Option<PlaybookRunCommands>,
    ) -> Result<(), CoreError> {
        let work = self
            .agent_work_record(work_id)
            .cloned()
            .ok_or(CoreError::NotFound)?;
        self.store
            .advance_agent_work(
                &self.write_authority,
                AgentWorkRecord {
                    state,
                    finished_at_epoch_ms: Some(
                        termloop_platform::current_epoch_ms().max(work.created_at_epoch_ms),
                    ),
                    failure: end.failure,
                    detail: end
                        .detail
                        .map(|detail| one_line(&detail, AGENT_WORK_DETAIL_MAX_BYTES)),
                    pushed_commit: end.pushed_commit,
                    pull_request_number: end.pull_request_number,
                    summary: end.summary,
                    finding: end.finding,
                    commands,
                    ..work
                },
            )
            .map_err(store_error)?;
        self.agent_work.waits.remove(work_id);
        self.agent_work.preparing.remove(work_id);
        Ok(())
    }
}
