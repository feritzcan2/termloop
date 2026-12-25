//! The fixer of a Playbook step: a second Team agent that changes the pull
//! request after the step's own agent blocked it.
//!
//! A blocked verdict on a pull request's head asks for one run at exactly that
//! commit. The request waits, with a typed reason a person can act on, until
//! everything the run needs is there; then the run is recorded, which spends
//! its attempt, and its agent starts in a container of its own. Only its own
//! submission (`submission.rs`) can push, and only while the step is still
//! blocked at that commit. A push is no verdict: the new head is judged again
//! like any other, and at once, since the server made it (`pushed_head.rs`).
//!
//! Requests and running state live in memory, runs in the store. After a
//! restart no run exists; a step still blocked at its commit is judged again
//! on its own cadence, which asks again.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};
use termloop_domain::{
    AgentRunNote, IssueLinkProvider, PlaybookCriterionCheck, PlaybookCriterionStatus,
    PlaybookFixerOutcome, PlaybookFixerRunRecord, PlaybookMilestone, PlaybookRunCommands,
    PlaybookStepVerdict, ProjectRunEnvironment, TaskStatus, TeamAgent, TeamAgentPermission,
    fold_case, github_pull_request_repository,
};
use termloop_invocation::PlaybookFixerFinding;
use termloop_providers::{GitHubAppContentsAccess, GitHubAppFailure, GitHubRepository};

use crate::runtime::playbook_evaluation::EVALUATOR_TEMPLATE;
use crate::runtime::playbook_evaluation::run_container::RunContainer;
use crate::runtime::playbook_evaluation::workspace::fixer_lease::FIXER_WORKSPACE_FAILED;
use crate::runtime::playbook_evaluation::workspace::{
    EvaluationWorkspaceFailure, EvaluationWorkspacePlan, PreparedEvaluation,
};
use crate::session_launch::{AgentLaunchPlan, AgentMcpRole};
use crate::{CoreError, CoreRuntime, store_error};

mod collection;
mod pushed_head;
pub(crate) mod submission;
#[cfg(test)]
mod tests;
mod turn;

pub use collection::{CHANGE_FILE_MAX_BYTES, CHANGE_FILES_MAX, CHANGE_TOTAL_MAX_BYTES};
use submission::{ChangeDestination, ChangeHost, clean_summary, one_line};
pub use submission::{ChangeSubmission, PushedChange, SubmissionFailure, sweep_fixer_commits};

/// Submissions one run may make, refused ones included.
pub const FIXER_SUBMISSIONS_MAX: u32 = 3;
/// The pause before a waiting request is tried again by itself.
const WAIT_RETRY_MS: u64 = 60 * 1_000;
/// Runs a client is shown for one Project, the newest.
const PROJECTED_RUNS_MAX: usize = 200;

// Why a request waits, beside the reasons the workspace and Team agents have.
const FIXER_CANNOT_WRITE: &str = "fixerCannotWrite";
pub(crate) const GITHUB_APP_MISSING: &str = "githubAppMissing";
pub(crate) const GITHUB_APP_NOT_INSTALLED: &str = "githubAppNotInstalled";
pub(crate) const GITHUB_APP_SUSPENDED: &str = "githubAppSuspended";
pub(crate) const GITHUB_APP_CONTENTS_READ: &str = "githubAppContentsRead";
pub(crate) const GITHUB_TOKEN_REJECTED: &str = "githubTokenRejected";
const GITHUB_TOKEN_CONTENTS_READ: &str = "githubTokenContentsRead";
pub(crate) const GITHUB_UNAVAILABLE: &str = "githubUnavailable";
const PULL_REQUEST_REFUSED: &str = "pullRequestRefused";

/// A Task and the step it is blocked at.
type StepKey = (String, String);

#[derive(Default)]
pub(crate) struct PlaybookFixerRuntime {
    requests: HashMap<StepKey, FixerRequest>,
    pub(crate) runs: HashMap<String, FixerRun>,
    /// Stands in for GitHub in tests.
    host: Option<Arc<dyn ChangeHost>>,
}

pub(crate) struct FixerRequest {
    pub(crate) project_id: String,
    head: String,
    finding: PlaybookFixerFinding,
    reason: Option<&'static str>,
    retry_at_epoch_ms: u64,
    /// The run being prepared for it outside the core lock.
    preparing: Option<String>,
}

impl FixerRequest {
    pub(crate) fn waits_for(&self, reason: &str) -> bool {
        self.reason == Some(reason)
    }
}

pub(crate) struct FixerRun {
    record: PlaybookFixerRunRecord,
    session_id: String,
    runtime_epoch: u64,
    pub(crate) container: Arc<RunContainer>,
    /// The pooled checkout, whose repository holds the commit.
    checkout: PathBuf,
    destination: ChangeDestination,
    submissions: u32,
    submitting: bool,
    last_refusal: Option<String>,
    /// What its commands had done when it last submitted.
    submitted_commands: Option<PlaybookRunCommands>,
}

impl PlaybookFixerRuntime {
    /// Each run with its agent's Session.
    pub(crate) fn sessions(&self) -> impl Iterator<Item = (&str, &str)> {
        self.runs
            .iter()
            .map(|(run_id, run)| (run_id.as_str(), run.session_id.as_str()))
    }

    pub(crate) fn has_session(&self, session_id: &str) -> bool {
        self.runs.values().any(|run| run.session_id == session_id)
    }
}

/// Why a submission was not even started. Fixed text the agent reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ChangeSubmissionRefusal {
    #[error(
        "This run cannot submit a change: it is over, or an admin changed its agent, its Project, or its step."
    )]
    NotAvailable,
    #[error("This run is already submitting a change. Wait for its answer.")]
    Busy,
    #[error("The summary must be one plain sentence that says what was changed.")]
    Summary,
    #[error(
        "The summary becomes public. It seems to hold a credential or an address of a person: say it in your own words without that."
    )]
    NotForThePublic,
    #[error(
        "Say with outcome what you found: change, notCausedByThisChange, or unsure. Nothing was submitted."
    )]
    OutcomeMissing,
    #[error("outcome is only for a run that was told to find a cause. Nothing was submitted.")]
    OutcomeNotAsked,
}

/// Whether the App or a stored token may push to `repository`, or the typed reason to wait.
/// Blocking: asks GitHub.
pub(crate) fn may_push_to(
    host: &(impl ChangeHost + ?Sized),
    repository: &GitHubRepository,
) -> Result<(), &'static str> {
    match host.contents_access(repository) {
        Ok(GitHubAppContentsAccess::Write) => Ok(()),
        Ok(GitHubAppContentsAccess::NoApp) => Err(GITHUB_APP_MISSING),
        Ok(GitHubAppContentsAccess::NotInstalled) => Err(GITHUB_APP_NOT_INSTALLED),
        Ok(GitHubAppContentsAccess::Suspended) => Err(GITHUB_APP_SUSPENDED),
        Ok(GitHubAppContentsAccess::ReadOnly) => Err(GITHUB_APP_CONTENTS_READ),
        Err(GitHubAppFailure::TokenRejected) => Err(GITHUB_TOKEN_REJECTED),
        Err(GitHubAppFailure::TokenRefused) => Err(GITHUB_TOKEN_CONTENTS_READ),
        Err(_) => Err(GITHUB_UNAVAILABLE),
    }
}

/// What a run needs from outside the core lock before it starts.
pub struct FixerPreparation {
    run_id: String,
    key: StepKey,
    destination: ChangeDestination,
    workspace: EvaluationWorkspacePlan,
}

pub struct PreparedFixer {
    run_id: String,
    key: StepKey,
    destination: ChangeDestination,
    outcome: Result<PreparedEvaluation, &'static str>,
}

impl FixerPreparation {
    /// What to settle when the preparation itself stops unexpectedly.
    pub fn unprepared(&self) -> PreparedFixer {
        PreparedFixer {
            run_id: self.run_id.clone(),
            key: self.key.clone(),
            destination: self.destination.clone(),
            outcome: Err(FIXER_WORKSPACE_FAILED),
        }
    }

    /// Blocking: GitHub, Git, and the container. Never call it under the core
    /// lock. Nothing is built before GitHub said that the App may push.
    pub fn prepare(self) -> PreparedFixer {
        let Self {
            run_id,
            key,
            destination,
            workspace,
        } = self;
        let outcome = match may_push_to(&*destination.host, &destination.repository) {
            Ok(()) => destination
                .branch()
                .map_err(|failure| {
                    if failure.last {
                        PULL_REQUEST_REFUSED
                    } else {
                        GITHUB_UNAVAILABLE
                    }
                })
                .and_then(|_| {
                    workspace.prepare().map_err(|failure| match failure {
                        EvaluationWorkspaceFailure::Run(failure) => failure.reason(),
                        _ => FIXER_WORKSPACE_FAILED,
                    })
                }),
            Err(reason) => Err(reason),
        };
        PreparedFixer {
            run_id,
            key,
            destination,
            outcome,
        }
    }
}

impl CoreRuntime {
    /// The step's own agent just blocked this Task. Asks for a fixer when the
    /// step names one and none ran for this commit yet.
    pub(crate) fn request_playbook_fix(
        &mut self,
        project_id: &str,
        task_id: &str,
        milestone_id: &str,
        evidence: String,
        criteria: &[PlaybookCriterionCheck],
    ) {
        let Some(head) = self
            .blocked_head(project_id, task_id, milestone_id)
            .filter(|_| self.change_is_on(task_id))
        else {
            return;
        };
        let attempts = self
            .effective_run_environment(project_id)
            .effective_fixer_attempts_max();
        if self.fixer_ran_for(task_id, milestone_id, &head)
            || self.fixer_attempts_used(task_id, milestone_id) >= attempts
        {
            return;
        }
        let finding = PlaybookFixerFinding {
            evidence,
            open_criteria: criteria
                .iter()
                .filter(|check| check.status != PlaybookCriterionStatus::Met)
                .map(|check| (check.criterion.clone(), check.evidence.clone()))
                .collect(),
        };
        let key = (task_id.to_owned(), milestone_id.to_owned());
        let preparing = self
            .playbook_fixer
            .requests
            .get(&key)
            .filter(|request| request.head == head)
            .and_then(|request| request.preparing.clone());
        self.playbook_fixer.requests.insert(
            key,
            FixerRequest {
                project_id: project_id.to_owned(),
                head,
                finding,
                reason: None,
                retry_at_epoch_ms: 0,
                preparing,
            },
        );
    }

    /// The pull request commit this step is blocked at by its own agent, while
    /// the Task still stands there and the step names a fixer.
    fn blocked_head(&self, project_id: &str, task_id: &str, milestone_id: &str) -> Option<String> {
        let milestone = self.fixer_milestone(project_id, milestone_id)?;
        self.store.tasks().iter().find(|task| {
            task.id == task_id
                && task.project_id == project_id
                && task.status == TaskStatus::Open
                && task.archived_at_epoch_ms.is_none()
        })?;
        if !self.task_is_pull_request_import(task_id)
            || self
                .playbook_step_assignment_for_task(&milestone.routine_id, task_id)
                .is_none_or(|assignment| assignment.milestone.id != milestone_id)
            || !self.fixer_may_push_for(task_id, milestone_id)
        {
            return None;
        }
        let head = self
            .store
            .playbook_step_progress()
            .iter()
            .find(|answer| {
                answer.task_id == task_id
                    && answer.milestone_id == milestone_id
                    && answer.routine_id == milestone.routine_id
                    && answer.verdict == PlaybookStepVerdict::Blocked
            })?
            .reviewed_head_oid
            .clone()?;
        self.pull_request_task_head_oid(task_id)
            .is_none_or(|known| known == head)
            .then_some(head)
    }

    pub(crate) fn fixer_milestone(
        &self,
        project_id: &str,
        milestone_id: &str,
    ) -> Option<&PlaybookMilestone> {
        self.store
            .playbook_for_project(project_id)?
            .milestones
            .iter()
            .find(|milestone| {
                milestone.id == milestone_id && milestone.fixer_team_agent_id.is_some()
            })
    }

    pub(crate) fn effective_run_environment(&self, project_id: &str) -> ProjectRunEnvironment {
        self.store
            .project_run_environments()
            .iter()
            .find(|environment| environment.project_id == project_id)
            .cloned()
            .unwrap_or_else(|| ProjectRunEnvironment::unconfigured(project_id))
    }

    fn fixer_ran_for(&self, task_id: &str, milestone_id: &str, head: &str) -> bool {
        self.store.playbook_fixer_runs().iter().any(|run| {
            run.task_id == task_id && run.milestone_id == milestone_id && run.head_commit == head
        })
    }

    fn fixer_attempts_used(&self, task_id: &str, milestone_id: &str) -> u32 {
        self.store
            .playbook_fixer_runs()
            .iter()
            .filter(|run| run.task_id == task_id && run.milestone_id == milestone_id)
            .count() as u32
    }

    /// The step's fixer, when it may write and can run here.
    fn step_fixer(
        &self,
        milestone: &PlaybookMilestone,
    ) -> Result<(TeamAgent, termloop_domain::AgentLaunchSelection), &'static str> {
        let id = milestone
            .fixer_team_agent_id
            .as_deref()
            .ok_or(FIXER_CANNOT_WRITE)?;
        let (agent, selection) = self.launchable_team_agent(id)?;
        if agent.permission != TeamAgentPermission::Write {
            return Err(FIXER_CANNOT_WRITE);
        }
        Ok((agent, selection))
    }

    /// Every branch this Project tracks or names in its configuration, as
    /// plain branch names.
    pub(crate) fn kept_branches(&self, project_id: &str) -> Vec<String> {
        let plain = |branch: &str| {
            branch
                .strip_prefix("refs/remotes/")
                .and_then(|rest| rest.split_once('/').map(|(_, name)| name))
                .or_else(|| branch.strip_prefix("refs/heads/"))
                .unwrap_or(branch)
                .to_owned()
        };
        let sources = self
            .store
            .task_source_configurations()
            .iter()
            .filter(|source| source.project_id == project_id)
            .flat_map(|source| source.tracked_branches.iter());
        let checks = self
            .store
            .playbook_for_project(project_id)
            .into_iter()
            .flat_map(|playbook| &playbook.milestones)
            .filter_map(|milestone| milestone.deterministic_check.as_ref()?.base_branch.as_ref());
        let automation = self
            .store
            .project_task_automation_configurations()
            .iter()
            .filter(|configuration| configuration.project_id == project_id)
            .filter_map(|configuration| configuration.base_ref.as_ref());
        sources
            .chain(checks)
            .chain(automation)
            .map(|branch| plain(branch))
            .collect()
    }

    fn change_destination(
        &self,
        project_id: &str,
        task_id: &str,
        head: &str,
    ) -> Result<ChangeDestination, &'static str> {
        let host = match &self.playbook_fixer.host {
            Some(host) => host.clone(),
            None => Arc::new(
                self.github_client
                    .as_ref()
                    .ok_or(GITHUB_APP_MISSING)?
                    .app()
                    .clone(),
            ),
        };
        let link = self
            .store
            .issue_links()
            .iter()
            .find(|link| link.task_id == task_id && link.provider == IssueLinkProvider::PullRequest)
            .ok_or(PULL_REQUEST_REFUSED)?;
        let (owner, name) = link
            .url
            .as_deref()
            .and_then(github_pull_request_repository)
            .and_then(|repository| repository.split_once('/'))
            .ok_or(PULL_REQUEST_REFUSED)?;
        Ok(ChangeDestination {
            host,
            repository: GitHubRepository {
                owner: owner.to_owned(),
                name: name.to_owned(),
            },
            pull_request_number: link
                .external_id
                .as_deref()
                .and_then(|number| number.parse().ok())
                .ok_or(PULL_REQUEST_REFUSED)?,
            head: head.to_owned(),
            tracked_branches: self.kept_branches(project_id),
        })
    }

    fn wait_fixer(&mut self, key: &StepKey, reason: &'static str) {
        let retry_at = termloop_platform::current_epoch_ms().saturating_add(WAIT_RETRY_MS);
        if let Some(request) = self.playbook_fixer.requests.get_mut(key) {
            request.reason = Some(reason);
            request.retry_at_epoch_ms = retry_at;
            request.preparing = None;
        }
    }

    /// The Project of each request that waits for `reason`.
    pub(crate) fn fixers_waiting_for(&self, reason: &str) -> impl Iterator<Item = &str> {
        self.playbook_fixer
            .requests
            .values()
            .filter(move |request| request.preparing.is_none() && request.waits_for(reason))
            .map(|request| request.project_id.as_str())
    }

    /// Tries matching requests again now.
    pub(crate) fn retry_waiting_fixers(&mut self, matches: impl Fn(&FixerRequest) -> bool) {
        for request in self.playbook_fixer.requests.values_mut() {
            if matches(request) {
                request.retry_at_epoch_ms = 0;
            }
        }
    }

    /// When the next waiting request or running agent is due, for the server's scheduler.
    pub fn next_fixer_due_epoch_ms(&self) -> Option<u64> {
        self.playbook_fixer
            .requests
            .values()
            .filter(|request| request.preparing.is_none())
            .map(|request| request.retry_at_epoch_ms)
            .chain(
                self.playbook_fixer
                    .runs
                    .values()
                    .filter(|run| !run.submitting)
                    .map(|run| run.container.ends_at_epoch_ms()),
            )
            .min()
    }

    /// The next run whose preparation can start now. Requests whose step
    /// moved on are dropped, those that lack something wait with the reason.
    pub fn plan_next_fixer(&mut self, now: u64) -> Option<FixerPreparation> {
        let current = self
            .playbook_fixer
            .requests
            .iter()
            .filter(|((task_id, milestone_id), request)| {
                self.blocked_head(&request.project_id, task_id, milestone_id)
                    .as_deref()
                    == Some(request.head.as_str())
                    && self.change_is_on(task_id)
                    && !self.fixer_ran_for(task_id, milestone_id, &request.head)
                    && self.fixer_attempts_used(task_id, milestone_id)
                        < self
                            .effective_run_environment(&request.project_id)
                            .effective_fixer_attempts_max()
            })
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        self.playbook_fixer
            .requests
            .retain(|key, _| current.contains(key));
        let mut due = self
            .playbook_fixer
            .requests
            .iter()
            .filter(|(_, request)| request.preparing.is_none() && request.retry_at_epoch_ms <= now)
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        due.sort();
        for key in due {
            match self.plan_fixer(&key) {
                Ok(preparation) => return Some(preparation),
                Err(reason) => self.wait_fixer(&key, reason),
            }
        }
        None
    }

    fn plan_fixer(&mut self, key: &StepKey) -> Result<FixerPreparation, &'static str> {
        let request = self
            .playbook_fixer
            .requests
            .get(key)
            .ok_or(PULL_REQUEST_REFUSED)?;
        let (project_id, head) = (request.project_id.clone(), request.head.clone());
        let milestone = self
            .fixer_milestone(&project_id, &key.1)
            .ok_or(FIXER_CANNOT_WRITE)?;
        self.step_fixer(milestone)?;
        let environment = self.environment_for_changes(&project_id)?;
        let destination = self.change_destination(&project_id, &key.0, &head)?;
        let run_id = termloop_platform::generate_uuid_v4();
        let workspace =
            self.lease_fixer_workspace(&run_id, &project_id, &key.0, &key.1, &head, environment)?;
        if let Some(request) = self.playbook_fixer.requests.get_mut(key) {
            request.preparing = Some(run_id.clone());
        }
        Ok(FixerPreparation {
            run_id,
            key: key.clone(),
            destination,
            workspace,
        })
    }

    /// Starts the prepared run: its attempt is spent here. `None` when the
    /// request waits or is gone. The caller launches the plan and reports a
    /// launch that failed.
    pub fn settle_fixer(
        &mut self,
        prepared: PreparedFixer,
    ) -> Result<Option<(String, Box<AgentLaunchPlan>)>, CoreError> {
        let PreparedFixer {
            run_id,
            key,
            destination,
            outcome,
        } = prepared;
        if let Ok(prepared) = &outcome {
            self.settle_fixer_workspace(&run_id, prepared);
        }
        let planned = outcome.and_then(|prepared| {
            self.start_fixer(&run_id, &key, destination, prepared)
                .map_err(|reason| reason.unwrap_or(FIXER_WORKSPACE_FAILED))
        });
        match planned {
            Ok(plan) => Ok(Some((run_id, plan))),
            Err(reason) => {
                self.end_fixer_workspace(&run_id);
                // A newer request for the step is not this run's to change.
                if self
                    .playbook_fixer
                    .requests
                    .get(&key)
                    .is_some_and(|request| request.preparing.as_deref() == Some(&run_id))
                {
                    self.wait_fixer(&key, reason);
                }
                Ok(None)
            }
        }
    }

    fn start_fixer(
        &mut self,
        run_id: &str,
        key: &StepKey,
        destination: ChangeDestination,
        prepared: PreparedEvaluation,
    ) -> Result<Box<AgentLaunchPlan>, Option<&'static str>> {
        let (task_id, milestone_id) = key;
        let request = self
            .playbook_fixer
            .requests
            .get(key)
            .filter(|request| request.preparing.as_deref() == Some(run_id))
            .ok_or(None)?;
        let project_id = request.project_id.clone();
        if self
            .blocked_head(&project_id, task_id, milestone_id)
            .as_deref()
            != Some(destination.head.as_str())
            || prepared.workspace.commit != destination.head
            || !self.change_is_on(task_id)
        {
            return Err(Some(PULL_REQUEST_REFUSED));
        }
        let milestone = self
            .fixer_milestone(&project_id, milestone_id)
            .cloned()
            .ok_or(Some(FIXER_CANNOT_WRITE))?;
        let (agent, selection) = self.step_fixer(&milestone).map_err(Some)?;
        let environment = self.environment_for_changes(&project_id).map_err(Some)?;
        let run = prepared.run.clone().ok_or(None)?;
        if !environment.lets_go_on(run.container.environment()) {
            return Err(None);
        }
        let rules = self.effective_run_environment(&project_id);
        let complete_when = self
            .store
            .tracker_configurations()
            .iter()
            .find(|routine| routine.id == milestone.routine_id)
            .map(|routine| routine.prompt.clone())
            .ok_or(None)?;
        let writer = agent.clone();
        let note = AgentRunNote {
            asked: Some(request.finding.evidence.clone()),
            unbuilt: run.container.unbuilt_source(),
            ..AgentRunNote::default()
        };
        let now = termloop_platform::current_epoch_ms();
        let record = PlaybookFixerRunRecord {
            id: run_id.to_owned(),
            project_id: project_id.clone(),
            task_id: task_id.clone(),
            milestone_id: milestone_id.clone(),
            milestone_title: milestone.title.clone(),
            team_agent_id: agent.id.clone(),
            team_agent_name: agent.name.clone(),
            head_commit: destination.head.clone(),
            attempt: self.fixer_attempts_used(task_id, milestone_id) + 1,
            started_at_epoch_ms: now,
            finished_at_epoch_ms: None,
            outcome: PlaybookFixerOutcome::InProgress,
            pushed_commit: None,
            summary: None,
            reason: None,
            commands: None,
        };
        let plan = self
            .plan_playbook_fixer(
                run_id,
                &project_id,
                task_id,
                &milestone,
                &complete_when,
                (agent, selection),
                request.finding.clone(),
                rules.effective_protected_paths(),
                &prepared,
            )
            .ok()
            .flatten()
            .ok_or(Some(crate::team_agents::TEAM_AGENT_UNAVAILABLE))?;
        self.store
            .start_playbook_fixer_run(
                &self.write_authority,
                record.clone(),
                rules.effective_fixer_attempts_max(),
            )
            .map_err(|_| None)?;
        self.note_agent_run(&project_id, run_id, Some(task_id), Some(&writer), note);
        let (session_id, runtime_epoch) = plan.session_identity();
        self.occupy_evaluation_workspace(run_id, &session_id);
        self.playbook_fixer.requests.remove(key);
        self.playbook_fixer.runs.insert(
            run_id.to_owned(),
            FixerRun {
                record,
                session_id,
                runtime_epoch,
                container: run.container,
                checkout: prepared.workspace.directory.into(),
                destination,
                submissions: 0,
                submitting: false,
                last_refusal: None,
                submitted_commands: None,
            },
        );
        Ok(Box::new(plan))
    }

    pub(crate) fn fixer_run_may_start(
        &self,
        run_id: &str,
        session_id: &str,
        runtime_epoch: u64,
    ) -> bool {
        self.playbook_fixer.runs.get(run_id).is_some_and(|run| {
            run.session_id == session_id
                && run.runtime_epoch == runtime_epoch
                && self.fixer_run_is_current(run)
        })
    }

    /// Whether everything that let this run start still holds.
    fn fixer_run_is_current(&self, run: &FixerRun) -> bool {
        let record = &run.record;
        self.blocked_head(&record.project_id, &record.task_id, &record.milestone_id)
            .as_deref()
            == Some(record.head_commit.as_str())
            && self
                .fixer_milestone(&record.project_id, &record.milestone_id)
                .is_some_and(|milestone| {
                    milestone.fixer_team_agent_id.as_deref() == Some(&record.team_agent_id)
                        && self.step_fixer(milestone).is_ok()
                })
            && self
                .environment_for_changes(&record.project_id)
                .is_ok_and(|environment| environment.lets_go_on(run.container.environment()))
    }

    /// The run of this token's own Session. The token decides which run it is;
    /// nothing the caller says is looked at.
    pub(crate) fn authenticated_fixer_run(&self, token: &str) -> Result<&FixerRun, CoreError> {
        let principal = self.mcp_authorizer.authenticate(token)?;
        let AgentMcpRole::PlaybookFixer { run_id } = principal.role() else {
            return Err(CoreError::CapabilityDenied);
        };
        self.playbook_fixer
            .runs
            .get(run_id)
            .filter(|run| {
                self.change_run_is_live(&principal, run_id, &run.session_id, run.runtime_epoch)
                    && self.fixer_run_is_current(run)
            })
            .ok_or(CoreError::CapabilityDenied)
    }

    /// Whether the caller is the running Session of `run_id`, in its lease.
    pub(crate) fn change_run_is_live(
        &self,
        principal: &crate::McpPrincipal,
        run_id: &str,
        session_id: &str,
        runtime_epoch: u64,
    ) -> bool {
        session_id == principal.session_id()
            && runtime_epoch == principal.runtime_epoch()
            && self.leased_fixer_container(run_id, session_id).is_some()
            && self.store.sessions().iter().any(|session| {
                session.id == session_id
                    && session.runtime_epoch == runtime_epoch
                    && session.lifecycle_state == "running"
                    && session.process.template_ref.as_deref() == Some(EVALUATOR_TEMPLATE)
            })
    }

    /// Plans the submission of what the caller's own run changed.
    pub fn plan_change_submission(
        &mut self,
        token: &str,
        summary: &str,
    ) -> Result<ChangeSubmission, CoreError> {
        let refused = CoreError::ChangeSubmissionRefused;
        let run = self
            .authenticated_fixer_run(token)
            .map_err(|_| refused(ChangeSubmissionRefusal::NotAvailable))?;
        if run.submitting {
            return Err(refused(ChangeSubmissionRefusal::Busy));
        }
        let summary = clean_summary(summary).ok_or(refused(ChangeSubmissionRefusal::Summary))?;
        let submission = ChangeSubmission {
            signed_in: self.signed_in_accounts(),
            run_id: run.record.id.clone(),
            container: run.container.clone(),
            checkout: run.checkout.clone(),
            state_directory: self.store.state_directory().to_path_buf(),
            destination: ChangeDestination {
                tracked_branches: self.kept_branches(&run.record.project_id),
                ..run.destination.clone()
            },
            protected_paths: self
                .effective_run_environment(&run.record.project_id)
                .effective_protected_paths(),
            summary,
            team_agent_name: run.record.team_agent_name.clone(),
            milestone_title: run.record.milestone_title.clone(),
        };
        let commands = self.noted_run_commands(&submission.run_id);
        if let Some(run) = self.playbook_fixer.runs.get_mut(&submission.run_id) {
            run.submitting = true;
            run.submitted_commands = commands;
            run.submissions += 1;
        }
        Ok(submission)
    }

    /// Asked right before a push, when all else is done.
    pub fn fixer_may_push(&self, run_id: &str, branch: &str) -> bool {
        self.playbook_fixer.runs.get(run_id).is_some_and(|run| {
            run.submitting
                && self.fixer_run_is_current(run)
                && !self
                    .kept_branches(&run.record.project_id)
                    .iter()
                    .any(|kept| fold_case(kept) == fold_case(branch))
        })
    }

    /// Takes a submission's outcome and says what the agent is answered. A
    /// push, a refusal nothing can change, and the last submission end the run.
    pub fn settle_change_submission(
        &mut self,
        submission: &ChangeSubmission,
        outcome: Result<PushedChange, SubmissionFailure>,
    ) -> Value {
        let run_id = &submission.run_id;
        let mut left = 0;
        if let Some(run) = self.playbook_fixer.runs.get_mut(run_id) {
            run.submitting = false;
            left = FIXER_SUBMISSIONS_MAX.saturating_sub(run.submissions);
        }
        match outcome {
            Ok(pushed) => {
                self.finish_fixer_run(run_id, Ok((pushed.commit.clone(), &submission.summary)));
                self.follow_pushed_head(
                    run_id,
                    &pushed.commit,
                    termloop_platform::current_epoch_ms(),
                );
                json!({
                    "status": "pushed",
                    "commit": pushed.commit,
                    "files": pushed.files,
                    "ignoredLeftOut": pushed.ignored,
                    "submissionsLeft": 0,
                })
            }
            Err(failure) => {
                let left = if failure.last { 0 } else { left };
                if left == 0 {
                    self.finish_fixer_run(run_id, Err(failure.reason.clone()));
                } else if let Some(run) = self.playbook_fixer.runs.get_mut(run_id) {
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

    pub fn fail_fixer_launch(&mut self, run_id: &str) {
        self.finish_fixer_run(
            run_id,
            Err("The agent could not start on the server.".into()),
        );
    }

    /// Ends every run whose agent is gone, whose time is over, or whose step
    /// moved on. One that is submitting ends with its submission. Returns
    /// whether any ended.
    pub fn end_finished_fixer_runs(&mut self, now: u64) -> bool {
        let ended = self
            .playbook_fixer
            .runs
            .iter()
            .filter(|(_, run)| !run.submitting)
            .filter_map(|(id, run)| {
                let exited = self.store.sessions().iter().any(|session| {
                    session.id == run.session_id
                        && (session.lifecycle_state != "running"
                            || session.runtime_epoch != run.runtime_epoch)
                });
                let reason = if !self.fixer_run_is_current(run) {
                    "The pull request, the step, its agents, or the Project's settings changed before a change was pushed."
                } else if exited {
                    "The agent ended without a change it could submit."
                } else if now >= run.container.ends_at_epoch_ms() {
                    "The agent ran out of time."
                } else {
                    return None;
                };
                Some((
                    id.clone(),
                    match &run.last_refusal {
                        Some(refusal) => format!("{reason} Its last submission was refused: {refusal}"),
                        None => reason.to_owned(),
                    },
                ))
            })
            .collect::<Vec<_>>();
        for (id, reason) in &ended {
            self.finish_fixer_run(id, Err(reason.clone()));
        }
        !ended.is_empty()
    }

    /// Records the run's outcome and lets go of it: its Session and workspace
    /// are then swept like an evaluator's.
    fn finish_fixer_run(&mut self, run_id: &str, outcome: Result<(String, &str), String>) {
        let Some(run) = self.playbook_fixer.runs.remove(run_id) else {
            return;
        };
        let mut record = PlaybookFixerRunRecord {
            finished_at_epoch_ms: Some(
                termloop_platform::current_epoch_ms().max(run.record.started_at_epoch_ms),
            ),
            commands: self.noted_run_commands(run_id),
            ..run.record
        };
        let nothing_pushed = outcome.is_err();
        let (project_id, task_id, milestone_id) = (
            record.project_id.clone(),
            record.task_id.clone(),
            record.milestone_id.clone(),
        );
        match outcome {
            Ok((commit, summary)) => {
                record.outcome = PlaybookFixerOutcome::Pushed;
                record.pushed_commit = Some(commit);
                record.summary = Some(summary.to_owned());
                record.commands = run.submitted_commands;
            }
            Err(reason) => {
                record.outcome = PlaybookFixerOutcome::NothingPushed;
                record.reason = Some(one_line(&reason, termloop_domain::FIXER_REASON_MAX_BYTES));
            }
        }
        // Its Project may be gone, and its record with it.
        let _ = self
            .store
            .finish_playbook_fixer_run(&self.write_authority, record)
            .map_err(store_error);
        self.mcp_authorizer.remove(&run.session_id);
        self.pending_agent_forks.remove(&run.session_id);
        if nothing_pushed {
            // A refused write leaves the exit to the step's next answer.
            let _ = self.settle_no_after_fixer(
                &project_id,
                &task_id,
                &milestone_id,
                termloop_platform::current_epoch_ms(),
            );
        }
    }

    /// The Project's fixer runs and waiting requests, for clients.
    pub(crate) fn project_playbook_fixers(&self, project_id: &str, result: &mut Value) {
        let runs = self
            .store
            .playbook_fixer_runs()
            .iter()
            .rev()
            .filter(|run| run.project_id == project_id)
            .take(PROJECTED_RUNS_MAX)
            .map(|run| {
                let mut row = json!(run);
                if let Some(row) = row.as_object_mut() {
                    row.remove("projectId");
                }
                row
            })
            .collect::<Vec<_>>();
        if !runs.is_empty() {
            result["fixerRuns"] = json!(runs);
        }
        let mut waits = self
            .playbook_fixer
            .requests
            .iter()
            .filter(|(_, request)| request.project_id == project_id)
            .map(|((task_id, milestone_id), request)| {
                let mut row = json!({
                    "taskId": task_id,
                    "milestoneId": milestone_id,
                    "headCommit": request.head,
                });
                if let Some(reason) = request.reason {
                    row["reason"] = json!(reason);
                }
                row
            })
            .collect::<Vec<_>>();
        waits.sort_by_key(|row| (row["taskId"].to_string(), row["milestoneId"].to_string()));
        if !waits.is_empty() {
            result["fixerWaits"] = json!(waits);
        }
    }
}
