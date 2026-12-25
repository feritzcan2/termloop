//! Workspaces for unattended evaluators. An unattended evaluator judges one
//! exact commit, which the Project's own checkout does not hold, so before it
//! starts it leases a workspace standing at that commit and runs there.
//!
//! Each Project has a small, fixed number of workspaces, which is therefore
//! also how many unattended evaluators it runs at once. A lease is planned
//! under the core lock, prepared outside it (Git, network, disk), and settled
//! under it again. It ends when its run is over: the evaluation is answered or
//! abandoned and its evaluator process is gone. That is derived from what Core
//! already knows rather than signalled by each way a run can end, so no end
//! path can forget it. Leases live in memory: after a daemon restart no
//! earlier run exists, every slot is free, and its leftover content is reused.
//!
//! What a workspace is stays behind [`EvaluationWorkspaceProvider`]. Today it
//! is a Git worktree on disk (`workspace_worktree.rs`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use termloop_observability::ContainerRunKind;

mod command_record;
pub(crate) mod engine_places;
pub(crate) mod fixer_lease;
pub(crate) mod proof_run;
pub(crate) mod run_record;

use serde_json::{Value, json};
use termloop_domain::{
    AgentRunKind, IssueLinkProvider, PlaybookConfiguration, PlaybookRunCommands,
    PlaybookStepVerdict, ProjectRunEnvironment, github_pull_request_repository,
};

use super::change_comparison;
use super::commit_ci::{CommitCiSource, read_commit_ci};
use super::environment_setup::files::SourceSize;
use super::pull_request_facts::{PullRequestFactsSource, read_pull_request};
use super::review_feedback::{PullRequestWatchSource, WatchedRunRead, read_for_run};
use super::run_commands::{EndedRunContainer, RUN_PREPARATION_ALLOWANCE_MS};
use crate::companion_integrations::tracker_runtime::{StewardRoutineClaim, TrackerCheckCapability};
use crate::runtime::request::REQUEST_WORKSPACES;
use crate::runtime::server_activity::RunLabel;
use crate::task_source::ChangePair;
use crate::task_source::OwnPullRequest;
use crate::{CoreError, CoreRuntime};
use engine_places::EnginePlaces;
use termloop_teams_containers::cache::RunCacheMount;
use termloop_teams_containers::journals::RunJournals;
use termloop_teams_containers::kept_tree::KeptTree;
use termloop_teams_containers::own_docker::OwnDocker;
use termloop_teams_containers::{
    CONTAINER_RUNTIME_UNAVAILABLE, ContainerRuntime, PreparedRun, RunContainer,
    RunContainerFailure, RunContainerRequest,
};

/// Workspaces per Project, and so its concurrent unattended evaluators.
pub const EVALUATION_WORKSPACES_PER_PROJECT: usize = 4;
/// Their places among the Project's worktrees. Those in between are where
/// requests read (`request/turn.rs`): a request keeps its place for good, so
/// more evaluators may only be given places nobody had.
const EVALUATION_SLOTS: [usize; EVALUATION_WORKSPACES_PER_PROJECT] = [0, 1, 4, 5];
/// Of what the server does by itself, which no run ever waits for.
const BACKGROUND_SLOT: usize = 6;
/// The wait reason of a step whose Project has no free workspace, or whose
/// server has no free run container.
pub(crate) const NO_FREE_WORKSPACE: &str = "evaluationCapacity";

/// Which commit one run judges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvaluationCommit {
    /// The pull request's head commit, as the step's claim recorded it, or
    /// its current head while that is unknown.
    PullRequestHead { head: Option<String> },
    /// The commit the change landed as on a tracked branch, or that branch's
    /// newest commit while the landing is unknown.
    Landed {
        branch: String,
        commit: Option<String>,
        /// The change itself, when `commit` is a branch head it was found in
        /// after a direct merge.
        change: Option<String>,
    },
    /// The head of a change's later pull request, to compare with its own.
    Comparison {
        pair: ChangePair,
        /// The commit the later pull request merged as, when it did.
        second_merged_as: Option<String>,
    },
}

/// "Give me a workspace at this commit for this run."
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvaluationWorkspaceRequest {
    pub run_id: String,
    pub project_id: String,
    /// The Project's workspace to use, from zero. No other run holds it.
    pub slot: usize,
    pub project_folder: PathBuf,
    /// `owner/name` of the pull request's repository, when known.
    pub repository: Option<String>,
    pub pull_request_number: Option<u64>,
    pub commit: EvaluationCommit,
    /// The branches the pull request's source tracks: where the change
    /// started from.
    pub tracked_branches: Vec<String>,
    /// The branch the pull request goes to, when it could be read.
    pub target_branch: Option<String>,
    /// The commit the pull request itself already merged as, when it has.
    pub merged_as: Option<String>,
    /// Where GitHub says each pull request of a comparison begins, by number:
    /// for one whose beginning the tracked branches do not show.
    pub known_bases: Vec<(u64, String)>,
}

impl EvaluationWorkspaceRequest {
    /// The branch the commit is on or goes to.
    pub(crate) fn branch(&self) -> &str {
        match (&self.commit, &self.target_branch) {
            (EvaluationCommit::Landed { branch, .. }, _) => branch,
            (EvaluationCommit::Comparison { pair, .. }, _) => &pair.target_branch,
            (_, Some(branch)) => branch,
            _ => self.tracked_branches.first().map_or("main", String::as_str),
        }
    }
}

/// A workspace that stands at exactly `commit`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvaluationWorkspace {
    /// Where the evaluator runs.
    pub directory: String,
    pub commit: String,
    /// The commit the change is compared with, when it could be determined.
    pub base_commit: Option<String>,
    /// The same for the pull request a comparison compares with.
    pub compared_base_commit: Option<String>,
    /// Where the repository's own rules are read: a commit of the target
    /// branch, never one only the pull request has. `None` when unknown.
    pub rules_commit: Option<String>,
}

/// A workspace ready for its evaluator, with what CI reported for its commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedEvaluation {
    pub workspace: EvaluationWorkspace,
    pub ci_results: termloop_invocation::PlaybookEvaluatorCiResults,
    /// What the pull request says about itself.
    pub pull_request: termloop_invocation::PlaybookPullRequest,
    pub repository_rules: termloop_invocation::RepositoryRules,
    /// Whether the agent may use the server's own `gh` login.
    pub github_cli: bool,
    /// What reviewers still ask for. Read only for a watched step.
    pub watched_read: Option<WatchedRunRead>,
    /// The container for the run's commands, when its agent runs any.
    pub run: Option<PreparedRun>,
}

impl PreparedEvaluation {
    /// False when the evaluator is told that CI could not be read.
    pub fn ci_results_were_read(&self) -> bool {
        self.ci_results != termloop_invocation::PlaybookEvaluatorCiResults::Unavailable
    }
}

/// Why no workspace could be prepared. It becomes the step's evidence, which
/// may be published on a public pull request, so it names no path or account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvaluationWorkspaceFailure {
    RepositoryUnavailable,
    RemoteUnavailable,
    /// GitHub did not let the server's App or stored token read it.
    AccessRefused,
    CommitMissing,
    StorageFailed,
    TimedOut,
    GitUnavailable,
    Failed,
    /// The checkout stands, but the run got no container. The step waits with
    /// the failure's typed reason instead of recording this as evidence.
    Run(RunContainerFailure),
}

impl EvaluationWorkspaceFailure {
    fn evidence(self) -> String {
        let (problem, action) = self.explanation();
        format!(
            "Nobody checked this step yet: {problem}. {action}. TermLoop tries again by itself."
        )
    }

    /// What went wrong and who can do what about it, without a path or
    /// account.
    pub(crate) fn explanation(self) -> (&'static str, &'static str) {
        match self {
            Self::RepositoryUnavailable => (
                "the Project folder on the server is not a readable Git repository",
                "An admin should check the Project folder",
            ),
            Self::RemoteUnavailable => (
                "the server could not fetch from the repository's remote",
                "An admin should check the server's network and its Git sign-in (gh auth status, gh auth setup-git)",
            ),
            Self::AccessRefused => (
                "GitHub did not let the server read the repository with its GitHub App or stored access token",
                "An admin should check the dashboard's GitHub page",
            ),
            Self::CommitMissing => (
                "the commit to check could not be found on the repository's remote",
                "If the pull request was force-pushed or its branch deleted, push again; otherwise an admin should check the Project's remote",
            ),
            Self::StorageFailed => (
                "the server could not write the evaluation checkout",
                "An admin should check free disk space and the permissions of the daemon's state directory",
            ),
            Self::TimedOut => (
                "preparing the evaluation checkout took too long and was stopped",
                "An admin should check the server's network and disk",
            ),
            Self::GitUnavailable => (
                "Git is missing or too old on the server",
                "An admin should install a current Git",
            ),
            Self::Failed => (
                "Git could not prepare the evaluation checkout",
                "An admin should look at the server log",
            ),
            Self::Run(_) => (
                "the container for the run's commands could not be prepared",
                "An admin should check the Project's run environment",
            ),
        }
    }
}

/// Supplies workspaces. A directory on disk today; a container or sandbox can
/// take its place without the pool or the evaluator launch changing.
pub trait EvaluationWorkspaceProvider: Send + Sync {
    /// Blocking: Git, network, and disk. Never called under the core lock.
    /// Must return the slot's workspace at exactly the requested commit with
    /// nothing left from an earlier run, or fail.
    fn prepare(
        &self,
        request: &EvaluationWorkspaceRequest,
    ) -> Result<EvaluationWorkspace, EvaluationWorkspaceFailure>;

    /// The named files at the newest commit of a branch, and that commit.
    /// Blocking: Git and network. Nothing is checked out.
    fn read_branch(
        &self,
        _project_id: &str,
        _project_folder: &std::path::Path,
        _branch: &str,
    ) -> Result<(String, termloop_gitio::TreeFiles), EvaluationWorkspaceFailure> {
        Err(EvaluationWorkspaceFailure::RepositoryUnavailable)
    }

    /// The Project's repository on GitHub, as `owner/name`. Blocking: Git.
    fn github_repository(&self, _project_folder: &std::path::Path) -> Option<String> {
        None
    }

    /// How much there is to build at a commit [`Self::read_branch`] read.
    /// Blocking: Git, but not the network.
    fn source_size(&self, _project_folder: &std::path::Path, _commit: &str) -> Option<SourceSize> {
        None
    }

    /// A small repository of its own for a copy of the workspace, see
    /// `termloop_gitio::WorkspaceCommit`: only what a run's container is
    /// given. It lasts as long as the lease. Blocking: Git, but not the
    /// network. A run does without it when it cannot be made.
    fn git_for_a_copy(
        &self,
        _request: &EvaluationWorkspaceRequest,
        _workspace: &EvaluationWorkspace,
    ) -> Option<PathBuf> {
        None
    }

    /// The repository's own rules at the workspace's `rules_commit`. Blocking:
    /// Git, but not the network. It cannot fail a preparation.
    fn repository_rules(
        &self,
        _project_folder: &std::path::Path,
        _workspace: &EvaluationWorkspace,
    ) -> termloop_invocation::RepositoryRules {
        termloop_invocation::RepositoryRules::Unavailable
    }

    /// The run is over and its process gone. Called under the core lock, so
    /// it must not block. A plain directory has nothing to do here: its next
    /// lease resets it.
    fn release(&self, _run_id: &str) {}
}

/// What a person is told a workspace is used for.
#[derive(Debug, Clone, Default)]
pub(crate) struct LeaseUse {
    pub(crate) since_epoch_ms: u64,
    /// Its run may have no record until its agent starts.
    pub(crate) run: RunLabel,
    /// The title of the step it works at.
    pub(crate) step: Option<String>,
    /// It fills the Project's dependency cache and belongs to no run.
    pub(crate) warm_up: bool,
}

impl LeaseUse {
    fn by_run(
        project_id: &str,
        kind: AgentRunKind,
        id: &str,
        title: Option<String>,
        step: Option<String>,
    ) -> Self {
        Self {
            since_epoch_ms: termloop_platform::current_epoch_ms(),
            run: RunLabel {
                project_id: Some(project_id.to_owned()),
                kind: Some(kind),
                id: Some(id.to_owned()),
                title,
            },
            step,
            warm_up: false,
        }
    }
}

pub(super) struct Lease {
    project_id: String,
    slot: usize,
    commit: EvaluationCommit,
    prepared: Option<(PreparedEvaluation, u64)>,
    /// The evaluator Session started in this workspace.
    pub(super) session_id: Option<String>,
    /// The run environment the step's agent needed when it was leased.
    run: Option<ProjectRunEnvironment>,
    /// What it is listed as.
    kind: ContainerRunKind,
    /// How a warm-up or setup ended, with the end of what failed.
    ended_as: Option<(String, Option<String>)>,
    /// The cache volume the run reads or fills, which stays until then.
    pub(super) cache: Option<String>,
    /// Taken when the run ends; the lease then lasts until it is removed.
    pub(super) container: Option<Arc<RunContainer>>,
    /// Its container is being removed.
    ending: bool,
    /// What the commands of its agent did so far.
    commands: PlaybookRunCommands,
    used_for: LeaseUse,
}

impl Lease {
    /// One no evaluator settles: the warm-up itself ends it.
    pub(super) fn for_warm_up(
        project_id: String,
        slot: usize,
        commit: EvaluationCommit,
        environment: ProjectRunEnvironment,
        cache: String,
        kind: ContainerRunKind,
    ) -> Self {
        Self {
            project_id,
            slot,
            commit,
            prepared: None,
            session_id: None,
            run: Some(environment),
            kind,
            ended_as: None,
            cache: Some(cache),
            container: None,
            ending: false,
            commands: PlaybookRunCommands::default(),
            used_for: LeaseUse {
                since_epoch_ms: termloop_platform::current_epoch_ms(),
                warm_up: true,
                ..LeaseUse::default()
            },
        }
    }
}

#[derive(Default)]
pub(crate) struct EvaluationWorkspacePool {
    pub(super) provider: Option<Arc<dyn EvaluationWorkspaceProvider>>,
    /// Where CI results are read. Without it they are given as not read.
    pub(super) ci_source: Option<Arc<dyn CommitCiSource>>,
    /// Where a pull request's own text is read, and who reads it.
    pub(super) facts_source: Option<Arc<dyn PullRequestFactsSource>>,
    /// Where the review feedback of a watched step is read.
    pub(super) watch_source: Option<Arc<dyn PullRequestWatchSource>>,
    /// By run: the step check an evaluator answers.
    pub(super) leases: HashMap<String, Lease>,
    /// The engine that runs commands. Without it a step needing them waits.
    pub(super) containers: Option<Arc<ContainerRuntime>>,
    /// The engine's own, once there is one.
    pub(crate) journals: RunJournals,
    /// Containers of ended runs, until the server takes them to remove them.
    pub(super) ended_containers: Vec<EndedRunContainer>,
    pub(super) caches: super::cache_warm_up::RunCaches,
    pub(super) set_up: Option<super::environment_setup::set_up::RunningSetup>,
    pub(super) automatic: super::environment_setup::automation::AutomaticSetups,
    pub(super) engine: EnginePlaces,
    ended_runs: Vec<run_record::EndedContainerRun>,
}

/// Every place a Project's worktrees can have.
pub(crate) fn workspace_slots() -> impl Iterator<Item = usize> {
    EVALUATION_SLOTS
        .into_iter()
        .chain(REQUEST_WORKSPACES)
        .chain([BACKGROUND_SLOT])
}

impl EvaluationWorkspacePool {
    /// The place for what the server does by itself, while nothing else is at
    /// work.
    pub(super) fn background_slot(&self) -> Option<usize> {
        self.leases.is_empty().then_some(BACKGROUND_SLOT)
    }

    pub(crate) fn is_background_slot(slot: usize) -> bool {
        slot == BACKGROUND_SLOT
    }

    /// Every place for a container is taken: by runs, setups, and cache
    /// warm-ups of all Projects together, those being removed included. Each
    /// has at most one proxy container beside its own, and before that a short
    /// one that readies its volumes; both belong to its place. What the server
    /// does by itself takes none, as it must not keep a run waiting.
    pub(super) fn containers_are_full(&self, jobs_at_once: u32) -> bool {
        self.leases
            .values()
            .filter(|lease| lease.run.is_some() && lease.slot != BACKGROUND_SLOT)
            .count()
            >= jobs_at_once as usize
    }

    pub(super) fn free_slot(&self, project_id: &str) -> Option<usize> {
        EVALUATION_SLOTS.into_iter().find(|slot| {
            !self
                .leases
                .values()
                .any(|lease| lease.project_id == project_id && lease.slot == *slot)
        })
    }
}

/// What a claimed step needs before its evaluator can be planned.
pub enum EvaluationWorkspaceStep {
    /// Not an unattended evaluation: plan it as it is.
    NotNeeded,
    /// Prepare this outside the core lock, then settle it.
    Prepare(Box<EvaluationWorkspacePlan>),
    /// The claim is answered; there is nothing to start.
    Answered(Value),
}

pub struct EvaluationWorkspacePlan {
    provider: Arc<dyn EvaluationWorkspaceProvider>,
    ci_source: Option<Arc<dyn CommitCiSource>>,
    facts_source: Option<Arc<dyn PullRequestFactsSource>>,
    /// `None` unless the step is watched.
    feedback: Option<WatchedFeedbackPlan>,
    request: EvaluationWorkspaceRequest,
    run: Option<RunContainerPlan>,
    /// Whether its agent is given the repository's own rules.
    gives_rules: bool,
    /// Those this server opened itself.
    own_pull_requests: Vec<OwnPullRequest>,
}

/// The container a leased run gets.
pub(super) struct RunContainerPlan {
    pub(super) containers: Arc<ContainerRuntime>,
    pub(super) environment: ProjectRunEnvironment,
    pub(super) cache: RunCacheMount,
    pub(super) tree: KeptTree,
    /// The Project's jobs get a Docker of their own.
    pub(super) has_docker: bool,
}

/// Where a watched step's feedback is read; without a source it is given as
/// not read.
pub(super) struct WatchedFeedbackPlan {
    source: Option<Arc<dyn PullRequestWatchSource>>,
}

impl EvaluationWorkspacePlan {
    /// Blocking: runs Git and the network. Never call under the core lock.
    /// CI is read next, for the commit the workspace turned out to stand at;
    /// it takes a short, bounded time and cannot fail the preparation. The
    /// container comes after it, since the run's time starts with it.
    pub fn prepare(mut self) -> Result<PreparedEvaluation, EvaluationWorkspaceFailure> {
        let facts = read_pull_request(
            self.facts_source.as_deref(),
            self.request.repository.as_deref(),
            self.request.pull_request_number,
            match &self.request.commit {
                EvaluationCommit::Comparison { pair, .. } => Some(pair.second_number),
                _ => None,
            },
        );
        self.request.known_bases.clone_from(&facts.bases);
        if let termloop_invocation::PlaybookPullRequest::Read { base_branch, .. } =
            &facts.pull_request
        {
            self.request.target_branch = Some(base_branch.clone());
        }
        let workspace = self.provider.prepare(&self.request)?;
        let repository_rules = if self.gives_rules {
            self.provider
                .repository_rules(&self.request.project_folder, &workspace)
        } else {
            termloop_invocation::RepositoryRules::None
        };
        // Before CI: a check that turns red in between may bring the Task back
        // once more, but is never taken as known to a run nobody told.
        let watched_read = self.feedback.as_ref().map(|plan| {
            read_for_run(
                plan.source.as_deref(),
                self.request.repository.as_deref(),
                self.request.pull_request_number,
            )
        });
        let ci_results = read_commit_ci(
            self.ci_source.as_deref(),
            self.request.repository.as_deref(),
            &workspace.commit,
        );
        let docker = match &self.run {
            Some(run) if run.has_docker => {
                let own = &self.own_pull_requests;
                if facts.is_by_members(&self.request, own, &workspace.commit) {
                    OwnDocker::Started
                } else {
                    OwnDocker::ForMembersOnly
                }
            }
            _ => OwnDocker::Off,
        };
        let run = self
            .run
            .map(|run| {
                run.containers.start(&RunContainerRequest {
                    run_id: self.request.run_id.clone(),
                    environment: run.environment,
                    source: PathBuf::from(&workspace.directory),
                    git: run
                        .containers
                        .noting_no_git(self.provider.git_for_a_copy(&self.request, &workspace)),
                    cache: run.cache,
                    makes_image: false,
                    tree: run.tree,
                    docker,
                })
            })
            .transpose()
            .map_err(EvaluationWorkspaceFailure::Run)?;
        Ok(PreparedEvaluation {
            workspace,
            ci_results,
            pull_request: facts.pull_request,
            repository_rules,
            github_cli: facts.github_cli,
            watched_read,
            run,
        })
    }

    pub fn request(&self) -> &EvaluationWorkspaceRequest {
        &self.request
    }
}

impl CoreRuntime {
    pub(crate) fn evaluation_workspace_provider(
        &self,
    ) -> Option<Arc<dyn EvaluationWorkspaceProvider>> {
        self.playbook_evaluation.workspaces.provider.clone()
    }

    /// The runs that may still use their workspace and container, each with
    /// its Project. One whose container is being removed is over.
    pub(crate) fn runs_with_workspace(&self) -> impl Iterator<Item = (&str, &str)> {
        self.playbook_evaluation
            .workspaces
            .leases
            .iter()
            .filter(|(_, lease)| !lease.ending)
            .map(|(run_id, lease)| (run_id.as_str(), lease.project_id.as_str()))
    }

    /// Every workspace in use, with its Project and its place there. One whose
    /// container is being removed is not free yet.
    pub(crate) fn workspaces_in_use(&self) -> impl Iterator<Item = (&str, usize, &LeaseUse)> {
        self.playbook_evaluation
            .workspaces
            .leases
            .values()
            .map(|lease| (lease.project_id.as_str(), lease.slot, &lease.used_for))
    }

    /// Composes where unattended evaluators run. Without it none starts.
    pub fn configure_evaluation_workspaces(
        &mut self,
        provider: Arc<dyn EvaluationWorkspaceProvider>,
    ) {
        self.playbook_evaluation.workspaces.provider = Some(provider);
    }

    /// Lets unattended evaluators be given CI results, the pull request's own
    /// text, and review feedback, read with the same GitHub client, accounts, and rate-limit pauses as every other GitHub
    /// read. Call it once that client exists.
    pub fn configure_evaluation_ci_results(&mut self) {
        self.playbook_evaluation.workspaces.ci_source = self
            .github_client
            .clone()
            .map(|client| Arc::new(client) as Arc<dyn CommitCiSource>);
        self.playbook_evaluation.workspaces.facts_source = self
            .github_client
            .clone()
            .map(|client| Arc::new(client) as Arc<dyn PullRequestFactsSource>);
        self.playbook_evaluation.workspaces.watch_source = self
            .github_client
            .clone()
            .map(|client| Arc::new(client) as Arc<dyn PullRequestWatchSource>);
    }

    /// The feedback a run about `milestone` reads.
    pub(super) fn watched_feedback_plan(
        &self,
        milestone: Option<&termloop_domain::PlaybookMilestone>,
    ) -> Option<WatchedFeedbackPlan> {
        milestone
            .is_some_and(|milestone| milestone.keep_watching)
            .then(|| WatchedFeedbackPlan {
                source: self.playbook_evaluation.workspaces.watch_source.clone(),
            })
    }

    /// Leases a workspace for a claimed step that an unattended evaluator is
    /// about to check. With none free the step waits, and starts once one is
    /// released.
    pub fn lease_evaluation_workspace(
        &mut self,
        claim: &StewardRoutineClaim,
    ) -> Result<EvaluationWorkspaceStep, CoreError> {
        let Some(capability) = claim.capability.as_ref() else {
            return Ok(EvaluationWorkspaceStep::NotNeeded);
        };
        let Some(task_id) = self.tracker_check_task_id(capability)? else {
            return Ok(EvaluationWorkspaceStep::NotNeeded);
        };
        let now = termloop_platform::current_epoch_ms();
        self.validate_current_check(capability, now)?;
        let run_id = &capability.check_id;
        if self.playbook_evaluation.evaluations.contains_key(run_id)
            || !self.starts_unattended_evaluator(
                &capability.project_id,
                &task_id,
                &claim.result,
                now,
            )?
        {
            return Ok(EvaluationWorkspaceStep::NotNeeded);
        }
        let pool = &self.playbook_evaluation.workspaces;
        if pool.leases.contains_key(run_id) {
            // This very claim is already being prepared.
            return Ok(EvaluationWorkspaceStep::Answered(json!({"status": "idle"})));
        }
        let run = match self.run_requirement(&capability.project_id, &claim.result) {
            None => None,
            Some(environment) => {
                let containers = pool.containers.clone();
                let Some(containers) = containers else {
                    return self
                        .defer_playbook_evaluation(claim, CONTAINER_RUNTIME_UNAVAILABLE)
                        .map(EvaluationWorkspaceStep::Answered);
                };
                Some(RunContainerPlan {
                    containers,
                    environment,
                    cache: self.run_cache_mount(&capability.project_id),
                    tree: self.kept_tree(&capability.project_id),
                    has_docker: self.gives_docker_to_jobs(&capability.project_id),
                })
            }
        };
        let placed = match &run {
            None => pool
                .free_slot(&capability.project_id)
                .ok_or(NO_FREE_WORKSPACE),
            Some(_) => self.place_for_container(&capability.project_id),
        };
        let slot = match placed {
            Ok(slot) => slot,
            Err(reason) => {
                return self
                    .defer_playbook_evaluation(claim, reason)
                    .map(EvaluationWorkspaceStep::Answered);
            }
        };
        if !self.is_step_trial(run_id) {
            self.playbook_evaluation
                .waiting
                .remove(&(capability.tracker_id.clone(), task_id.clone()));
        }
        let Some(provider) = self.playbook_evaluation.workspaces.provider.clone() else {
            return Ok(EvaluationWorkspaceStep::Answered(
                self.record_evaluation_workspace_failure(
                    capability,
                    &task_id,
                    EvaluationWorkspaceFailure::StorageFailed,
                ),
            ));
        };
        let request = self.evaluation_workspace_request(
            run_id,
            &capability.project_id,
            &task_id,
            slot,
            self.evaluation_commit(capability, &task_id),
        )?;
        let used_for = LeaseUse::by_run(
            &capability.project_id,
            AgentRunKind::Check,
            run_id,
            self.title_of_task(&task_id),
            self.claimed_step_milestone(capability)
                .map(|milestone| milestone.title.clone()),
        );
        self.playbook_evaluation.workspaces.leases.insert(
            run_id.clone(),
            Lease {
                project_id: capability.project_id.clone(),
                slot,
                commit: request.commit.clone(),
                prepared: None,
                session_id: None,
                run: run.as_ref().map(|run| run.environment.clone()),
                kind: ContainerRunKind::Run,
                ended_as: None,
                cache: run
                    .as_ref()
                    .and_then(|run| run.cache.volume().map(str::to_owned)),
                container: None,
                ending: false,
                commands: PlaybookRunCommands::default(),
                used_for,
            },
        );
        if let Some(RunContainerPlan { environment, .. }) = &run {
            self.set_check_deadline(
                capability,
                now.saturating_add(RUN_PREPARATION_ALLOWANCE_MS)
                    .saturating_add(u64::from(environment.total_seconds) * 1_000),
            );
        }
        Ok(EvaluationWorkspaceStep::Prepare(Box::new(
            EvaluationWorkspacePlan {
                provider,
                ci_source: self.playbook_evaluation.workspaces.ci_source.clone(),
                facts_source: self.playbook_evaluation.workspaces.facts_source.clone(),
                feedback: self
                    .watched_feedback_plan(self.claimed_step_milestone(capability))
                    .filter(|_| change_comparison::pair_of(&claim.result).is_none()),
                request,
                run,
                gives_rules: true,
                own_pull_requests: self.own_pull_requests(&capability.project_id),
            },
        )))
    }

    /// Takes the outcome of preparing a leased workspace. `None` when the
    /// evaluator can now be planned in it; the caller plans it before letting
    /// go of the core lock. Otherwise the claim is answered and the lease
    /// over: the preparation failed, or what the step judges changed while it
    /// ran and the step is claimed again for the new commit.
    pub fn settle_evaluation_workspace(
        &mut self,
        claim: &StewardRoutineClaim,
        prepared: Result<PreparedEvaluation, EvaluationWorkspaceFailure>,
    ) -> Result<Option<Value>, CoreError> {
        let capability = claim
            .capability
            .as_ref()
            .ok_or(CoreError::TrackerReportStale)?;
        let run_id = &capability.check_id;
        let now = termloop_platform::current_epoch_ms();
        // From here on the lease answers for the container, whatever happens
        // to the claim.
        if let Ok(PreparedEvaluation { run: Some(run), .. }) = &prepared {
            let container = run.container.clone();
            match self.playbook_evaluation.workspaces.leases.get_mut(run_id) {
                Some(lease) => lease.container = Some(container),
                None => self
                    .playbook_evaluation
                    .workspaces
                    .ended_containers
                    .push(EndedRunContainer::new(run_id, container)),
            }
        }
        let task_id = self
            .validate_current_check(capability, now)
            .and_then(|_| self.tracker_check_task_id(capability))
            .ok()
            .flatten();
        let current = task_id.as_deref().is_some_and(|task_id| {
            let claimed_head = self.claimed_step_head_oid(capability);
            (claimed_head.is_none()
                || claimed_head.as_deref() == self.pull_request_task_head_oid(task_id))
                && self
                    .playbook_evaluation
                    .workspaces
                    .leases
                    .get(run_id)
                    .is_some_and(|lease| {
                        lease.commit == self.evaluation_commit(capability, task_id)
                            && lease.run
                                == self.run_requirement(&capability.project_id, &claim.result)
                    })
        });
        match (prepared, task_id) {
            (Ok(prepared), Some(task_id)) if current => {
                if let Some(read) = &prepared.watched_read
                    && !self.is_step_trial(run_id)
                    && let Some(milestone_id) = self
                        .claimed_step_milestone(capability)
                        .map(|milestone| milestone.id.clone())
                {
                    self.note_watched_run(
                        &task_id,
                        milestone_id,
                        run_id,
                        read,
                        &prepared.workspace.commit,
                    )?;
                }
                if let Some(run) = &prepared.run {
                    self.set_check_deadline(capability, run.container.ends_at_epoch_ms());
                }
                if let Some(lease) = self.playbook_evaluation.workspaces.leases.get_mut(run_id) {
                    lease.prepared = Some((prepared, now));
                }
                Ok(None)
            }
            (Err(EvaluationWorkspaceFailure::Run(failure)), Some(_)) if current => {
                self.end_evaluation_workspace_lease(run_id);
                self.defer_playbook_evaluation(claim, failure.reason())
                    .map(Some)
            }
            (Err(failure), Some(task_id)) if current => {
                let answered =
                    self.record_evaluation_workspace_failure(capability, &task_id, failure);
                self.end_evaluation_workspace_lease(run_id);
                Ok(Some(answered))
            }
            _ => {
                self.release_steward_routine_claim(capability);
                self.end_evaluation_workspace_lease(run_id);
                Ok(Some(json!({"status": "idle"})))
            }
        }
    }

    /// The prepared workspace of this run, and why it stands where it does.
    pub(crate) fn evaluation_workspace(
        &self,
        run_id: &str,
    ) -> Option<(
        &PreparedEvaluation,
        termloop_invocation::PlaybookEvaluatorCheckoutReason,
    )> {
        use termloop_invocation::PlaybookEvaluatorCheckoutReason as Reason;
        let lease = self.playbook_evaluation.workspaces.leases.get(run_id)?;
        let (prepared, _) = lease.prepared.as_ref()?;
        let reason = match &lease.commit {
            EvaluationCommit::PullRequestHead { .. } => Reason::PullRequestHead,
            EvaluationCommit::Comparison { .. } => Reason::ComparedPullRequest,
            EvaluationCommit::Landed {
                branch,
                commit: Some(_),
                ..
            } => Reason::LandedOnBranch {
                branch: branch.clone(),
            },
            EvaluationCommit::Landed {
                branch,
                commit: None,
                ..
            } => Reason::TrackedBranchTip {
                branch: branch.clone(),
            },
        };
        Some((prepared, reason))
    }

    /// Binds the evaluator Session to the workspace it starts in, and returns
    /// when that workspace was ready: the evaluator could not begin earlier.
    pub(crate) fn occupy_evaluation_workspace(
        &mut self,
        run_id: &str,
        session_id: &str,
    ) -> Option<u64> {
        let lease = self.playbook_evaluation.workspaces.leases.get_mut(run_id)?;
        lease.session_id = Some(session_id.to_owned());
        lease.prepared.as_ref().map(|(_, ready_at)| *ready_at)
    }

    /// Releases every workspace whose run is over and brings waiting steps
    /// forward. Returns whether any was released, so the caller wakes the
    /// step scheduler.
    pub fn release_ended_evaluation_workspaces(&mut self) -> bool {
        let ended = self
            .playbook_evaluation
            .workspaces
            .leases
            .iter()
            .filter(|(run_id, lease)| {
                // One still being prepared is settled by whoever prepares it,
                // and one that is ending by whoever removes its container.
                lease.prepared.is_some()
                    && !lease.ending
                    && !self
                        .playbook_evaluation
                        .evaluations
                        .contains_key(run_id.as_str())
                    && !self.playbook_fixer.runs.contains_key(run_id.as_str())
                    && !self.agent_work.runs.contains_key(run_id.as_str())
                    && !self.step_helpers.has_run(run_id)
                    && !self.outside_actions.uses_checkout(run_id)
                    && !lease
                        .session_id
                        .as_deref()
                        .is_some_and(|session_id| self.evaluator_process_may_run(session_id))
            })
            .map(|(run_id, _)| run_id.clone())
            .collect::<Vec<_>>();
        for run_id in &ended {
            self.end_evaluation_workspace_lease(run_id);
        }
        !ended.is_empty()
    }

    fn evaluator_process_may_run(&self, session_id: &str) -> bool {
        self.store.sessions().iter().any(|session| {
            session.id == session_id
                && session.runtime_epoch == self.runtime_epoch
                && session.lifecycle_state == "running"
        }) || self.terminal.contains_session(session_id).unwrap_or(true)
    }

    /// Ends the lease. One with a container lasts until that is removed:
    /// until then the checkout stays mounted and the container counts.
    pub(super) fn end_evaluation_workspace_lease(&mut self, run_id: &str) {
        let pool = &mut self.playbook_evaluation.workspaces;
        if let Some(lease) = pool.leases.get_mut(run_id)
            && let Some(container) = lease.container.take()
        {
            lease.ending = true;
            pool.ended_containers
                .push(EndedRunContainer::new(run_id, container));
            return;
        }
        let Some(lease) = pool.leases.remove(run_id) else {
            if let Some(containers) = &pool.containers {
                containers.take_measured(run_id);
            }
            return;
        };
        if let Some(provider) = &pool.provider {
            provider.release(run_id);
        }
        // Whoever waits for a workspace of this Project is asked again now, and
        // after a run with a container so is every Project's; those that find
        // none free simply wait for the next release.
        self.retry_waiting_evaluations(|reason, project_id| {
            reason == NO_FREE_WORKSPACE && (project_id == lease.project_id || lease.run.is_some())
        });
        self.retry_waiting_fixers(|request| request.waits_for(NO_FREE_WORKSPACE));
        if lease.run.is_some() {
            self.note_ended_container_run(run_id, &lease);
        }
    }

    /// Asks every waiting step whose reason and Project match again now.
    pub(crate) fn retry_waiting_evaluations(&mut self, matches: impl Fn(&str, &str) -> bool) {
        let waiting = self
            .playbook_evaluation
            .waiting
            .iter()
            .filter(|((_, task_id), wait)| {
                self.store
                    .tasks()
                    .iter()
                    .any(|task| task.id == *task_id && matches(&wait.reason, &task.project_id))
            })
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        let now = termloop_platform::current_epoch_ms();
        for (routine_id, task_id) in waiting {
            self.release_step_retry_floor(&routine_id, &task_id);
            self.nudge_steps_after(&[(routine_id, task_id)], now, 0);
        }
    }

    /// Leaves the step waiting with a reason a person can act on, through the
    /// path a reported verdict takes. It is retried on the step's own cadence.
    fn record_evaluation_workspace_failure(
        &mut self,
        capability: &TrackerCheckCapability,
        task_id: &str,
        failure: EvaluationWorkspaceFailure,
    ) -> Value {
        if self.stop_step_trial_without_workspace(&capability.check_id, failure) {
            return json!({"status": "idle"});
        }
        let now = termloop_platform::current_epoch_ms();
        let retry_delay_ms = self
            .claimed_step_milestone(capability)
            .map_or(0, |step| step.retry_delay_seconds.saturating_mul(1_000));
        let recorded = self.record_technical_error(
            capability,
            task_id,
            PlaybookStepVerdict::Waiting,
            failure.evidence(),
            None,
            now,
        );
        match recorded {
            Ok(result) => self
                .playbook_evaluation
                .unattended_verdicts
                .push((capability.project_id.clone(), result)),
            // Nothing could be recorded; the step still waits its delay.
            Err(_) => self.postpone_playbook_step(capability, now.saturating_add(retry_delay_ms)),
        }
        json!({"status": "idle"})
    }

    fn evaluation_workspace_request(
        &self,
        run_id: &str,
        project_id: &str,
        task_id: &str,
        slot: usize,
        commit: EvaluationCommit,
    ) -> Result<EvaluationWorkspaceRequest, CoreError> {
        let project_folder = self
            .store
            .projects()
            .iter()
            .find(|project| project.id == project_id)
            .map(|project| PathBuf::from(&project.folder_path))
            .ok_or(CoreError::NotFound)?;
        let link = self.store.issue_links().iter().find(|link| {
            link.task_id == task_id && link.provider == IssueLinkProvider::PullRequest
        });
        let pull_request_number =
            link.and_then(|link| link.external_id.as_deref()?.parse::<u64>().ok());
        Ok(EvaluationWorkspaceRequest {
            run_id: run_id.to_owned(),
            project_id: project_id.to_owned(),
            slot,
            project_folder,
            repository: link
                .and_then(|link| github_pull_request_repository(link.url.as_deref()?))
                .map(str::to_owned),
            pull_request_number,
            commit,
            tracked_branches: link
                .and_then(|link| link.source_id.as_deref())
                .and_then(|source_id| {
                    self.store
                        .task_source_configurations()
                        .iter()
                        .find(|source| source.id == source_id)
                })
                .map(|source| source.tracked_branches.clone())
                .unwrap_or_default(),
            target_branch: None,
            merged_as: self
                .store
                .task_landings()
                .iter()
                .find(|landing| {
                    landing.task_id == task_id
                        && landing.pull_request_number.is_some()
                        && landing.pull_request_number == pull_request_number
                })
                .map(|landing| landing.commit_oid.clone()),
            known_bases: Vec::new(),
        })
    }

    /// What the claimed step judges. A step after one that waited for the
    /// change to reach a branch is about the change as it landed there; every
    /// earlier step is about the pull request's head, merged or not.
    fn evaluation_commit(
        &self,
        capability: &TrackerCheckCapability,
        task_id: &str,
    ) -> EvaluationCommit {
        let head = self.claimed_step_head_oid(capability);
        if let Some(pair) = self.claimed_change_pair(capability) {
            return EvaluationCommit::Comparison {
                second_merged_as: self.change_pair_merged_as(task_id, &pair),
                pair,
            };
        }
        let commit = match (
            self.store.playbook_for_project(&capability.project_id),
            self.claimed_step_milestone_id(capability),
        ) {
            (Some(playbook), Some(step_id)) => Self::evaluation_commit_at(
                playbook,
                &step_id,
                |branch| {
                    let commit = self.landed_with_its_fixes(task_id, branch)?;
                    let change = self.change_in_direct_merge(task_id, branch, &commit);
                    Some((commit, change))
                },
                head.clone(),
            ),
            _ => EvaluationCommit::PullRequestHead { head: head.clone() },
        };
        match commit {
            // The branch does not have a change that is tried before it got
            // there, so its pull request is looked at.
            EvaluationCommit::Landed { commit: None, .. }
                if self.is_step_trial(&capability.check_id) =>
            {
                EvaluationCommit::PullRequestHead { head }
            }
            commit => commit,
        }
    }

    fn evaluation_commit_at(
        playbook: &PlaybookConfiguration,
        step_id: &str,
        landed_as: impl Fn(&str) -> Option<(String, Option<String>)>,
        head: Option<String>,
    ) -> EvaluationCommit {
        match playbook.last_awaited_branch_before(step_id) {
            Some(branch) => {
                let (commit, change) = landed_as(branch).unzip();
                EvaluationCommit::Landed {
                    branch: branch.to_owned(),
                    commit,
                    change: change.flatten(),
                }
            }
            None => EvaluationCommit::PullRequestHead { head },
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
