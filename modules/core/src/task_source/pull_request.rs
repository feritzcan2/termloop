//! GitHub pull requests on tracked branches as a Task Source.
//!
//! A pull-request source names base branches; each refresh lists the open pull
//! requests of the Project's GitHub repository (resolved from its remotes,
//! `origin` first) whose base is one of them. Only a pull request whose head
//! branch lives in that same repository and whose author is an owner, member,
//! or collaborator, or that this server opened itself, becomes a candidate;
//! the import policy then turns candidates into Open Tasks bound to the head
//! branch, with no worktree.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use termloop_domain::{
    GITHUB_PULL_REQUEST_SITE_BASE_URL, IssueLink, IssueLinkProvider, PlaybookActionPullRequest,
    PlaybookChangePath, TaskBranchBinding, TaskRecord, TaskSourceBranchNaming, TaskSourceProvider,
    TaskSourceScope, github_pull_request_repository,
};
use termloop_gitio::{GitRefName, GitRunner};
use termloop_providers::{
    GitHubClient, GitHubRepository, JiraSearchRequest, ProviderFailure, PullRequestOpener,
    PullRequestState, TrackedBranchPullRequestList,
};

use super::change_pull_requests::{
    ChangeMatchPlan, ChangePullRequestObservation, ChangeReadCache, ListedPullRequest,
    ListedRelease, Matching, ReleasePullRequestObservation, observe_releases,
};
use super::direct_merge_landing::DirectMergePlan;
use super::pull_request_landing::{
    FollowedTaskChange, PullRequestLandingObservation, is_carrier_branch, observe_landings,
    observe_opened,
};
use super::pull_request_watch::{PullRequestWatchObservation, observe_watched};
use super::{
    TaskSourceCandidateSnapshot, TaskSourceConfiguration, TaskSourceFailure, TaskSourceMutation,
    TaskSourceRefreshOutcome, next_updated_at, normalized_name, refresh_request, same_jira_site,
    source_import_policy,
};
use crate::companion_integrations::GitHostProjectionReason;
use crate::companion_integrations::repository_pull_requests::observe_project_github_repository;
use crate::{CoreError, CoreRuntime, store_error};

const GIT_DEADLINE: Duration = Duration::from_millis(2_500);
const PROVIDER_DEADLINE: Duration = Duration::from_secs(8);

/// What one refresh asks its provider for.
#[derive(Debug, Clone)]
pub enum TaskSourceRefreshRequest {
    Jira(JiraSearchRequest),
    PullRequests(Box<TaskSourcePullRequestRefresh>),
}

/// Everything a pull-request refresh needs outside the core lock.
#[derive(Clone)]
pub struct TaskSourcePullRequestRefresh {
    project_folder: PathBuf,
    tracked_branches: Vec<String>,
    github: Option<GitHubClient>,
    /// The Tasks this source imported, followed across tracked branches.
    followed: Vec<FollowedTaskChange>,
    /// Set when tracked branches are merged into the next directly.
    direct_merges: Option<DirectMergePlan>,
    /// Those of them standing at or past a watched Playbook step.
    pub(super) watched: Vec<FollowedTaskChange>,
    /// The pull requests this server itself opened.
    own: Vec<OwnPullRequest>,
    /// Those a workflow opened that had not merged yet.
    opened: Vec<PlaybookActionPullRequest>,
    /// Set when each change has a pull request of its own per branch.
    changes: Option<ChangeMatchPlan>,
    /// Set when release pull requests carry the changes.
    releases: Option<ChangeReadCache>,
}

/// A pull request the server's App opened for a recorded request, and every
/// commit the server itself pushed to its branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OwnPullRequest {
    pub(crate) repository: String,
    pub(crate) number: u64,
    pub(crate) branch: String,
    pub(crate) commits: Vec<String>,
}

impl OwnPullRequest {
    /// Its number, its branch, and a head commit of the server's own. The
    /// number alone would trust a later push of somebody else, and branch
    /// and commit alone a second pull request a stranger opened from them.
    fn is(
        &self,
        repository: &GitHubRepository,
        pull_request: &termloop_providers::TrackedBranchPullRequest,
    ) -> bool {
        self.is_at(
            repository,
            pull_request.summary.number,
            &pull_request.summary.head_branch,
            pull_request.head_oid.as_deref(),
        )
    }

    pub(crate) fn is_at(
        &self,
        repository: &GitHubRepository,
        number: u64,
        branch: &str,
        head: Option<&str>,
    ) -> bool {
        self.repository
            .eq_ignore_ascii_case(&format!("{}/{}", repository.owner, repository.name))
            && self.number == number
            && self.branch == branch
            && head.is_some_and(|head| self.commits.iter().any(|commit| commit == head))
    }
}

impl std::fmt::Debug for TaskSourcePullRequestRefresh {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TaskSourcePullRequestRefresh")
            .field("tracked_branches", &self.tracked_branches)
            .field("github", &self.github.is_some())
            .field("followed", &self.followed.len())
            .finish_non_exhaustive()
    }
}

/// Provider-neutral result of a successful refresh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskSourceObservation {
    pub candidates: Vec<TaskSourceCandidateSnapshot>,
    pub truncated: bool,
    /// Where the source's Tasks' changes landed; `None` when nothing was
    /// asked (no followed Tasks, or a Jira source).
    pub landings: Option<PullRequestLandingObservation>,
    /// What was read about its watched Tasks' pull requests; `None` when
    /// nothing was asked.
    pub watched: Option<PullRequestWatchObservation>,
    /// Which later pull requests are which change; `None` when the Project
    /// does not work that way.
    pub changes: Option<ChangePullRequestObservation>,
    /// The open release pull requests; `None` when the Project has none by
    /// its own word.
    pub releases: Option<ReleasePullRequestObservation>,
    /// The pull requests a workflow opened that stand differently now.
    pub opened: Vec<PlaybookActionPullRequest>,
    /// Why some of them were not looked at. Asked again on the next refresh.
    pub opened_failure: Option<TaskSourceFailure>,
}

/// Pull-request facts a candidate carries beyond the provider-neutral shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskSourcePullRequestFacts {
    pub number: u64,
    pub repository_owner: String,
    pub repository_name: String,
    pub base_branch: String,
    /// The head branch in the Project's main checkout. The Task imported from
    /// this candidate is bound to it.
    pub head: TaskBranchBinding,
    pub draft: bool,
    pub opened_by: Option<PullRequestOpener>,
    /// The pull request's head commit, when the provider reported one.
    pub head_oid: Option<String>,
}

impl TaskSourceRefreshOutcome {
    pub(super) fn into_observation(
        self,
    ) -> Result<TaskSourceObservation, (TaskSourceFailure, Option<u64>)> {
        match self {
            Self::Success(result) => Ok(TaskSourceObservation {
                truncated: result.truncated,
                candidates: result.issues.into_iter().map(Into::into).collect(),
                landings: None,
                watched: None,
                changes: None,
                releases: None,
                opened: Vec::new(),
                opened_failure: None,
            }),
            Self::Observed(observation) => Ok(*observation),
            Self::Failure {
                reason,
                retry_after_seconds,
            } => Err((reason, retry_after_seconds)),
        }
    }
}

impl TaskSourcePullRequestRefresh {
    /// Blocking: runs Git and `gh`. Never call under the core lock.
    pub fn observe(&self) -> TaskSourceRefreshOutcome {
        match self.observe_candidates() {
            Ok(observation) => TaskSourceRefreshOutcome::Observed(Box::new(observation)),
            Err((reason, retry_after_seconds)) => TaskSourceRefreshOutcome::Failure {
                reason,
                retry_after_seconds,
            },
        }
    }

    fn observe_candidates(
        &self,
    ) -> Result<TaskSourceObservation, (TaskSourceFailure, Option<u64>)> {
        let scope_invalid = (TaskSourceFailure::ScopeInvalid, None);
        let repository = observe_project_github_repository(&self.project_folder).map_err(
            |reason| match reason {
                GitHostProjectionReason::GitUnavailable
                | GitHostProjectionReason::UnsupportedGit
                | GitHostProjectionReason::Timeout => {
                    (TaskSourceFailure::ProviderUnavailable, None)
                }
                _ => scope_invalid,
            },
        )?;
        let runner = GitRunner::discover_with_timeout(GIT_DEADLINE)
            .map_err(|_| (TaskSourceFailure::ProviderUnavailable, None))?;
        let (_, main_root) = crate::task_worktree::resolve_main_worktree_root(
            &runner,
            &self.project_folder,
            &self.project_folder,
        )
        .map_err(|_| scope_invalid)?;
        let repository_root = main_root
            .into_os_string()
            .into_string()
            .map_err(|_| scope_invalid)?;
        let github = self
            .github
            .as_ref()
            .ok_or((TaskSourceFailure::ProviderUnavailable, None))?;
        let list = github
            .list_tracked_branch_pull_requests(
                &repository,
                &self.tracked_branches,
                PROVIDER_DEADLINE,
            )
            .map_err(|failure| (provider_failure(failure), retry_after(failure)))?;
        let open_numbers = list
            .pull_requests
            .iter()
            .map(|pull_request| pull_request.summary.number)
            .collect::<HashSet<_>>();
        let releases = self
            .releases
            .as_ref()
            .map(|_| listed_releases(&repository, &self.tracked_branches, &self.own, &list));
        let mut observation = pull_request_candidates(
            &repository,
            &repository_root,
            &self.tracked_branches,
            &self.own,
            list,
        );
        let now = termloop_platform::current_epoch_ms();
        let rotation = (now / 60_000) as usize;
        // Where a branch stands is read before the first change is on it.
        if !self.followed.is_empty() || self.direct_merges.is_some() {
            observation.landings = Some(observe_landings(
                github,
                &repository,
                &self.tracked_branches,
                &self.followed,
                &open_numbers,
                rotation,
                self.direct_merges.as_ref().map(|plan| (plan, now)),
            ));
        }
        match observe_opened(
            github,
            &repository,
            &self.tracked_branches,
            &self.opened,
            &open_numbers,
            rotation,
        ) {
            Ok(opened) => observation.opened = opened,
            Err(failure) => observation.opened_failure = Some(provider_failure(failure)),
        }
        let listed_all = !observation.truncated;
        observation.watched = observe_watched(
            github,
            &repository,
            &self.watched,
            |number| !listed_all || open_numbers.contains(&number),
            rotation,
        );
        if let Some(plan) = &self.changes {
            let runner = runner.without_absolute_deadline();
            let patch_id = |diff| {
                runner
                    .stable_patch_id(&self.project_folder, diff)
                    .map_err(|_| ProviderFailure::ProviderUnavailable)
            };
            observation.changes = Some(
                Matching {
                    host: github,
                    repository: &repository,
                    tracked_branches: &self.tracked_branches,
                    patch_id: &patch_id,
                    rotation,
                }
                .observe(plan, &listed_pull_requests(&observation.candidates)),
            );
        }
        if let (Some(cache), Some(listed)) = (&self.releases, releases) {
            observation.releases = Some(observe_releases(
                github,
                &repository,
                cache,
                listed,
                &self.followed,
            ));
        }
        Ok(observation)
    }
}

pub(super) fn provider_failure(failure: ProviderFailure) -> TaskSourceFailure {
    match failure {
        ProviderFailure::Unauthorized => TaskSourceFailure::CredentialsInvalid,
        ProviderFailure::RateLimited => TaskSourceFailure::RateLimited,
        ProviderFailure::OutputLimit => TaskSourceFailure::ResponseTooLarge,
        ProviderFailure::MalformedResponse => TaskSourceFailure::MalformedResponse,
        ProviderFailure::ProviderUnavailable
        | ProviderFailure::Offline
        | ProviderFailure::Timeout
        | ProviderFailure::ProviderFailure => TaskSourceFailure::ProviderUnavailable,
    }
}

fn retry_after(failure: ProviderFailure) -> Option<u64> {
    (failure == ProviderFailure::RateLimited).then_some(60)
}

/// Whether a listed pull request may start work: its head branch is in the
/// source's own repository (no fork, no deleted head repository) and its
/// author is trusted by that repository, or it is this server's own. GitHub
/// never calls an App's bot a member, so its author says nothing here.
pub(super) fn trusted_pull_request(
    repository: &GitHubRepository,
    own: &[OwnPullRequest],
    pull_request: &termloop_providers::TrackedBranchPullRequest,
) -> bool {
    let summary = &pull_request.summary;
    let same_repository = summary
        .head_repository_owner
        .eq_ignore_ascii_case(&repository.owner)
        && summary
            .head_repository_name
            .eq_ignore_ascii_case(&repository.name);
    !pull_request.cross_repository
        && same_repository
        && (pull_request.author_association.is_trusted()
            || own.iter().any(|own| own.is(repository, pull_request)))
        && matches!(
            summary.state,
            PullRequestState::Open | PullRequestState::Draft
        )
}

pub(super) fn pull_request_candidates(
    repository: &GitHubRepository,
    repository_root: &str,
    tracked_branches: &[String],
    own: &[OwnPullRequest],
    list: TrackedBranchPullRequestList,
) -> TaskSourceObservation {
    let candidates = list
        .pull_requests
        .into_iter()
        .filter(|pull_request| trusted_pull_request(repository, own, pull_request))
        // A promotion between tracked branches carries changes; it is never
        // a change of its own.
        .filter(|pull_request| {
            !is_carrier_branch(&pull_request.summary.head_branch, tracked_branches)
        })
        .filter_map(|pull_request| {
            let summary = pull_request.summary;
            let mut full_ref = b"refs/heads/".to_vec();
            full_ref.extend_from_slice(summary.head_branch.as_bytes());
            GitRefName::from_bytes(full_ref).ok()?;
            let draft = summary.state == PullRequestState::Draft;
            Some(TaskSourceCandidateSnapshot {
                external_id: summary.number.to_string(),
                external_ref: format!(
                    "{}/{}#{}",
                    summary.repository_owner, summary.repository_name, summary.number
                ),
                url: summary.url,
                title: summary.title,
                description: None,
                status_name: if draft { "Draft" } else { "Open" }.into(),
                assignee_display: pull_request
                    .opened_by
                    .as_ref()
                    .map(|opener| opener.login.clone()),
                updated_at: summary.updated_at_epoch_ms.to_string(),
                issue_type_name: None,
                epic_key: None,
                epic_summary: None,
                pull_request: Some(TaskSourcePullRequestFacts {
                    number: summary.number,
                    repository_owner: summary.repository_owner,
                    repository_name: summary.repository_name,
                    base_branch: summary.base_branch,
                    head: TaskBranchBinding {
                        repository_root: repository_root.to_owned(),
                        name: summary.head_branch,
                    },
                    draft,
                    opened_by: pull_request.opened_by,
                    head_oid: pull_request
                        .head_oid
                        .filter(|oid| termloop_domain::valid_commit_oid(oid)),
                }),
            })
        })
        .collect();
    TaskSourceObservation {
        candidates,
        truncated: list.truncated,
        landings: None,
        watched: None,
        changes: None,
        releases: None,
        opened: Vec::new(),
        opened_failure: None,
    }
}

/// The trusted, open pull requests recognising changes may use.
pub(super) fn listed_pull_requests(
    candidates: &[TaskSourceCandidateSnapshot],
) -> Vec<ListedPullRequest> {
    candidates
        .iter()
        .filter_map(|candidate| candidate.pull_request.as_ref())
        .filter_map(|facts| {
            Some(ListedPullRequest {
                number: facts.number,
                base_branch: facts.base_branch.clone(),
                head_oid: facts.head_oid.clone()?,
            })
        })
        .collect()
}

/// The trusted, open pull requests from one tracked branch to another.
pub(super) fn listed_releases(
    repository: &GitHubRepository,
    tracked_branches: &[String],
    own: &[OwnPullRequest],
    list: &TrackedBranchPullRequestList,
) -> Vec<ListedRelease> {
    list.pull_requests
        .iter()
        .filter(|pull_request| trusted_pull_request(repository, own, pull_request))
        .filter(|pull_request| {
            let summary = &pull_request.summary;
            summary.head_branch != summary.base_branch
                && is_carrier_branch(&summary.head_branch, tracked_branches)
        })
        .filter_map(|pull_request| {
            let summary = &pull_request.summary;
            Some(ListedRelease {
                number: summary.number,
                title: summary.title.clone(),
                url: summary.url.clone(),
                from_branch: summary.head_branch.clone(),
                to_branch: summary.base_branch.clone(),
                head_oid: pull_request
                    .head_oid
                    .clone()
                    .filter(|oid| termloop_domain::valid_commit_oid(oid))?,
                draft: summary.state == PullRequestState::Draft,
            })
        })
        .collect()
}

/// `owner/repository` of an exact GitHub pull-request URL, lowercased.
pub(super) fn issue_link_provider(provider: TaskSourceProvider) -> IssueLinkProvider {
    match provider {
        TaskSourceProvider::Jira => IssueLinkProvider::Jira,
        TaskSourceProvider::GithubPullRequests => IssueLinkProvider::PullRequest,
    }
}

/// The head commit a candidate reports; always `None` for a Jira issue.
pub(super) fn candidate_head_oid(candidate: &TaskSourceCandidateSnapshot) -> Option<String> {
    candidate
        .pull_request
        .as_ref()
        .and_then(|facts| facts.head_oid.clone())
}

/// A refresh may only retitle a pull-request Task; its brief stays the user's.
pub(super) fn remote_brief(
    source: &TaskSourceConfiguration,
    candidate: &TaskSourceCandidateSnapshot,
    task: &TaskRecord,
) -> Option<String> {
    match source.provider {
        TaskSourceProvider::Jira => super::imported_brief(candidate),
        TaskSourceProvider::GithubPullRequests => task.brief.clone(),
    }
}

impl CoreRuntime {
    #[allow(clippy::too_many_arguments)]
    pub fn create_pull_request_task_source(
        &mut self,
        source_id: String,
        project_id: &str,
        name: String,
        tracked_branches: Vec<String>,
        import_policy: &str,
        auto_import_active_task_limit: u64,
        refresh_interval_seconds: u64,
        expected_revision: u64,
        now_epoch_ms: u64,
        publish_verdicts: bool,
        only_enabled_developers: bool,
    ) -> Result<TaskSourceMutation, CoreError> {
        if expected_revision != self.store.revision() {
            return Err(CoreError::RevisionConflict);
        }
        if !self.project_exists(project_id) {
            return Err(CoreError::NotFound);
        }
        let source = TaskSourceConfiguration {
            id: source_id,
            project_id: project_id.to_owned(),
            provider: TaskSourceProvider::GithubPullRequests,
            name: normalized_name(name, None)?,
            enabled: true,
            generation: 1,
            site_base_url: GITHUB_PULL_REQUEST_SITE_BASE_URL.to_owned(),
            scope: TaskSourceScope::All,
            boards: vec![],
            statuses: vec![],
            import_policy: source_import_policy(import_policy)?,
            auto_import_active_task_limit,
            refresh_interval_seconds,
            ignored_external_ids: vec![],
            branch_naming: TaskSourceBranchNaming::Title,
            tracked_branches: tracked_branch_list(tracked_branches)?,
            publish_verdicts,
            only_enabled_developers,
            created_at_epoch_ms: now_epoch_ms,
            updated_at_epoch_ms: now_epoch_ms,
        };
        if !source.is_valid() {
            return Err(CoreError::InvalidParams("taskSource".into()));
        }
        self.store
            .insert_task_source_configuration(&self.write_authority, source.clone())
            .map_err(store_error)?;
        Ok(TaskSourceMutation {
            source,
            state_revision: self.store.revision(),
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_pull_request_task_source(
        &mut self,
        source_id: &str,
        name: String,
        enabled: bool,
        tracked_branches: Vec<String>,
        import_policy: &str,
        auto_import_active_task_limit: u64,
        refresh_interval_seconds: u64,
        expected_generation: u64,
        expected_revision: u64,
        now_epoch_ms: u64,
        publish_verdicts: Option<bool>,
        only_enabled_developers: Option<bool>,
    ) -> Result<TaskSourceMutation, CoreError> {
        if expected_revision != self.store.revision() {
            return Err(CoreError::RevisionConflict);
        }
        let mut source = self
            .store
            .task_source_configurations()
            .iter()
            .find(|source| source.id == source_id)
            .cloned()
            .ok_or(CoreError::NotFound)?;
        if !self.project_exists(&source.project_id) {
            return Err(CoreError::NotFound);
        }
        if source.provider != TaskSourceProvider::GithubPullRequests {
            return Err(CoreError::InvalidParams("sourceId".into()));
        }
        if source.generation != expected_generation {
            return Err(CoreError::RevisionConflict);
        }
        let next_name = normalized_name(name, Some(&source.name))?;
        let next_branches = tracked_branch_list(tracked_branches)?;
        let next_import_policy = source_import_policy(import_policy)?;
        // A client that does not know the setting leaves it as it is.
        let next_publish_verdicts = publish_verdicts.unwrap_or(source.publish_verdicts);
        let next_only_enabled = only_enabled_developers.unwrap_or(source.only_enabled_developers);
        if source.name == next_name
            && source.enabled == enabled
            && source.tracked_branches == next_branches
            && source.import_policy == next_import_policy
            && source.auto_import_active_task_limit == auto_import_active_task_limit
            && source.refresh_interval_seconds == refresh_interval_seconds
            && source.publish_verdicts == next_publish_verdicts
            && source.only_enabled_developers == next_only_enabled
        {
            return Ok(TaskSourceMutation {
                source,
                state_revision: self.store.revision(),
            });
        }
        let query_changed = source.tracked_branches != next_branches;
        let observation_sequence = query_changed
            .then(|| self.next_observation_sequence())
            .transpose()?;
        source.name = next_name;
        source.enabled = enabled;
        source.tracked_branches = next_branches;
        source.import_policy = next_import_policy;
        source.auto_import_active_task_limit = auto_import_active_task_limit;
        source.refresh_interval_seconds = refresh_interval_seconds;
        source.publish_verdicts = next_publish_verdicts;
        source.only_enabled_developers = next_only_enabled;
        source.generation = source
            .generation
            .checked_add(1)
            .ok_or_else(|| CoreError::Store("Task Source generation overflow".into()))?;
        source.updated_at_epoch_ms = next_updated_at(source.updated_at_epoch_ms, now_epoch_ms)?;
        if !source.is_valid() {
            return Err(CoreError::InvalidParams("taskSource".into()));
        }
        self.store
            .replace_task_source_configuration(&self.write_authority, source.clone())
            .map_err(store_error)?;
        let runtime = self.task_source_runtime.entries.get_mut(source_id);
        if let Some(runtime) = runtime {
            if let Some(sequence) = observation_sequence {
                *runtime = super::TaskSourceRuntimeEntry {
                    observation_sequence: sequence,
                    ..Default::default()
                };
            }
            if !source.enabled {
                runtime.refreshing = false;
                runtime.refresh_started_at_epoch_ms = None;
            }
        }
        Ok(TaskSourceMutation {
            source,
            state_revision: self.store.revision(),
        })
    }

    /// Whether `source` is a pull-request source; such sources have no Jira
    /// credential, board, or status, and their candidates have no Jira shape.
    pub fn task_source_is_pull_request(&self, source_id: &str) -> Result<bool, CoreError> {
        self.store
            .task_source_configurations()
            .iter()
            .find(|source| source.id == source_id && self.project_exists(&source.project_id))
            .map(|source| source.provider == TaskSourceProvider::GithubPullRequests)
            .ok_or(CoreError::NotFound)
    }

    /// The ids among `source_ids` whose secure-store credential must be
    /// escrowed before the source is deleted. A pull-request source never
    /// stores a credential, so it is left out and its deletion never needs
    /// the secure store. Any other id, including one no longer found, is
    /// kept: a credential that cannot be ruled out is never skipped.
    pub fn task_sources_with_possible_credentials(&self, source_ids: &[String]) -> Vec<String> {
        source_ids
            .iter()
            .filter(|source_id| {
                !self
                    .store
                    .task_source_configurations()
                    .iter()
                    .any(|source| {
                        &source.id == *source_id
                            && source.provider == TaskSourceProvider::GithubPullRequests
                    })
            })
            .cloned()
            .collect()
    }

    pub(super) fn task_source_refresh_request(
        &self,
        source: &TaskSourceConfiguration,
    ) -> Result<TaskSourceRefreshRequest, CoreError> {
        Ok(match source.provider {
            TaskSourceProvider::Jira => TaskSourceRefreshRequest::Jira(refresh_request(source)),
            TaskSourceProvider::GithubPullRequests => {
                let followed = self.followed_task_changes(source);
                TaskSourceRefreshRequest::PullRequests(Box::new(TaskSourcePullRequestRefresh {
                    project_folder: self.task_source_project_folder(&source.project_id)?,
                    tracked_branches: source.tracked_branches.clone(),
                    github: self.github_client.clone(),
                    watched: self.watched_task_changes(&followed),
                    followed,
                    direct_merges: self.direct_merge_plan(source),
                    own: self.own_pull_requests(&source.project_id),
                    opened: self.followed_workflow_pull_requests(&source.project_id),
                    changes: self.change_match_plan(source),
                    releases: (self.change_path_of(&source.project_id)
                        == Some(PlaybookChangePath::ReleasePullRequest))
                    .then(|| self.task_source_runtime.change_reads.clone()),
                }))
            }
        })
    }

    fn task_source_project_folder(&self, project_id: &str) -> Result<PathBuf, CoreError> {
        self.store
            .projects()
            .iter()
            .find(|project| project.id == project_id)
            .map(|project| Path::new(&project.folder_path).to_path_buf())
            .ok_or(CoreError::NotFound)
    }

    /// Whether `link` records the source's item `external_id`. A Jira item is
    /// identified by its site; a pull request by its repository, which is
    /// read from the current candidate because the source follows whatever
    /// repository its Project's remote names.
    pub(super) fn link_matches_source(
        &self,
        source: &TaskSourceConfiguration,
        link: &IssueLink,
        external_id: &str,
    ) -> bool {
        if link.external_id.as_deref() != Some(external_id) {
            return false;
        }
        match source.provider {
            TaskSourceProvider::Jira => {
                link.provider == IssueLinkProvider::Jira
                    && link
                        .url
                        .as_deref()
                        .is_some_and(|url| same_jira_site(url, &source.site_base_url))
            }
            TaskSourceProvider::GithubPullRequests => {
                let candidate_repository = self
                    .current_candidate_observation(&source.id, external_id)
                    .ok()
                    .and_then(|observation| {
                        github_pull_request_repository(&observation.candidate.url)
                    });
                link.provider == IssueLinkProvider::PullRequest
                    && link
                        .url
                        .as_deref()
                        .and_then(github_pull_request_repository)
                        .zip(candidate_repository)
                        .is_some_and(|(linked, current)| linked.eq_ignore_ascii_case(current))
            }
        }
    }

    /// After a refresh: a verdict given for a head commit one of this
    /// source's pull requests has moved past no longer counts, so its step
    /// is checked again. A Jira source has no head commits.
    pub(super) fn release_superseded_pull_request_verdicts(
        &mut self,
        source: &TaskSourceConfiguration,
        now_epoch_ms: u64,
    ) -> Result<(), CoreError> {
        if source.provider != TaskSourceProvider::GithubPullRequests {
            return Ok(());
        }
        let task_ids = self
            .store
            .issue_links()
            .iter()
            .filter(|link| {
                link.provider == IssueLinkProvider::PullRequest
                    && link.source_id.as_deref() == Some(source.id.as_str())
                    && link.head_oid.is_some()
            })
            .map(|link| link.task_id.clone())
            .collect::<Vec<_>>();
        self.release_superseded_head_verdicts(&task_ids, now_epoch_ms)
    }

    /// A Task of the source's Project that already holds the candidate's head
    /// branch. The candidate cannot become a second Task on that branch.
    pub(super) fn pull_request_branch_holder<'a>(
        &'a self,
        source: &TaskSourceConfiguration,
        candidate: &TaskSourceCandidateSnapshot,
    ) -> Option<&'a TaskRecord> {
        let head = &candidate.pull_request.as_ref()?.head;
        self.store
            .tasks()
            .iter()
            .find(|task| task.project_id == source.project_id && task.branch.as_ref() == Some(head))
    }
}

fn tracked_branch_list(branches: Vec<String>) -> Result<Vec<String>, CoreError> {
    let branches = branches
        .into_iter()
        .map(|branch| branch.trim().to_owned())
        .collect::<Vec<_>>();
    let valid = !branches.is_empty()
        && branches.len() <= termloop_domain::TASK_SOURCE_TRACKED_BRANCHES_MAX
        && branches.iter().enumerate().all(|(index, branch)| {
            termloop_domain::valid_tracked_branch_name(branch)
                && !branches[index + 1..].contains(branch)
        });
    if !valid {
        return Err(CoreError::InvalidParams("trackedBranches".into()));
    }
    Ok(branches)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use serde_json::json;
    use termloop_domain::TaskStatus;
    use termloop_providers::PullRequestAuthorAssociation;
    use termloop_providers::{
        CheckState, GitHostProvider, Mergeability, PullRequestSummary, ReviewState,
        TrackedBranchPullRequest,
    };
    use termloop_terminal::TerminalService;

    const ROOT: &str = "/repository";

    fn repository() -> GitHubRepository {
        GitHubRepository {
            owner: "acme".into(),
            name: "widgets".into(),
        }
    }

    fn opened_by(login: &str) -> Option<PullRequestOpener> {
        Some(PullRequestOpener {
            login: login.into(),
            bot: false,
            opened_at_epoch_ms: Some(1),
        })
    }

    pub(crate) fn tracked(
        number: u64,
        association: PullRequestAuthorAssociation,
        head_owner: &str,
        cross_repository: bool,
    ) -> TrackedBranchPullRequest {
        TrackedBranchPullRequest {
            summary: PullRequestSummary {
                provider: GitHostProvider::Github,
                host: "github.com".into(),
                repository_owner: "acme".into(),
                repository_project: None,
                repository_name: "widgets".into(),
                number,
                title: format!("PR {number}"),
                url: format!("https://github.com/acme/widgets/pull/{number}"),
                state: PullRequestState::Open,
                merge_commit_oid: None,
                base_branch: "main".into(),
                head_branch: format!("feature/{number}"),
                head_repository_owner: head_owner.into(),
                head_repository_project: None,
                head_repository_name: if head_owner.is_empty() {
                    String::new()
                } else {
                    "widgets".into()
                },
                checks: CheckState::Passing,
                review: ReviewState::NotReported,
                mergeability: Mergeability::Mergeable,
                updated_at_epoch_ms: 1_000 + number,
            },
            cross_repository,
            author_association: association,
            opened_by: opened_by("octo-cat"),
            head_oid: None,
        }
    }

    fn observation(
        pull_requests: Vec<TrackedBranchPullRequest>,
        root: &str,
    ) -> TaskSourceObservation {
        pull_request_candidates(
            &repository(),
            root,
            &["main".to_string(), "develop".to_string()],
            &[],
            TrackedBranchPullRequestList {
                pull_requests,
                truncated: false,
            },
        )
    }

    #[test]
    fn a_pull_request_of_the_servers_own_bot_is_accepted_only_exactly_as_pushed() {
        use PullRequestAuthorAssociation as A;
        let pushed = "a".repeat(40);
        let fixed = "b".repeat(40);
        let own = [OwnPullRequest {
            repository: "Acme/widgets".into(),
            number: 3,
            branch: "termloop/1-page".into(),
            commits: vec![pushed.clone(), fixed.clone()],
        }];
        let bot = |change: &dyn Fn(&mut TrackedBranchPullRequest)| {
            let mut pull_request = tracked(3, A::None, "acme", false);
            pull_request.summary.head_branch = "termloop/1-page".into();
            pull_request.head_oid = Some(pushed.clone());
            change(&mut pull_request);
            pull_request
        };
        let accepted = |own: &[OwnPullRequest], pull_request| {
            let list = TrackedBranchPullRequestList {
                pull_requests: vec![pull_request],
                truncated: false,
            };
            !pull_request_candidates(&repository(), ROOT, &["main".into()], own, list)
                .candidates
                .is_empty()
        };
        // GitHub calls the App's bot no member: without a record it is a
        // stranger like any other.
        assert!(!accepted(&[], bot(&|_| {})));
        assert!(accepted(&own, bot(&|_| {})));
        assert!(accepted(
            &own,
            bot(&|found| found.head_oid = Some(fixed.clone()))
        ));
        // A stranger's pull request from the same branch, one from a fork,
        // another branch, and a commit the server did not push.
        assert!(!accepted(&own, bot(&|found| found.summary.number = 4)));
        assert!(!accepted(&own, bot(&|found| found.cross_repository = true)));
        assert!(!accepted(
            &own,
            bot(&|found| found.summary.head_repository_owner = "stranger".into())
        ));
        assert!(!accepted(
            &own,
            bot(&|found| found.summary.head_branch = "termloop/2-other".into())
        ));
        for head in [Some("c".repeat(40)), None] {
            assert!(!accepted(&own, bot(&|found| found.head_oid = head.clone())));
        }
        assert!(!accepted(
            &own,
            bot(&|found| found.summary.state = PullRequestState::Merged)
        ));
        let mut elsewhere = own.clone();
        elsewhere[0].repository = "acme/other".into();
        assert!(!accepted(&elsewhere, bot(&|_| {})));
        assert!(!accepted(&own, tracked(5, A::None, "acme", false)));
    }

    #[test]
    fn only_same_repository_pull_requests_by_trusted_authors_become_candidates() {
        use PullRequestAuthorAssociation as A;
        let mut draft = tracked(7, A::Owner, "acme", false);
        draft.summary.state = PullRequestState::Draft;
        let mut bad_branch = tracked(9, A::Member, "acme", false);
        bad_branch.summary.head_branch = "bad..name".into();
        let observed = observation(
            vec![
                tracked(1, A::Member, "acme", false),
                tracked(2, A::Collaborator, "ACME", false),
                tracked(3, A::None, "acme", false),
                tracked(4, A::Contributor, "acme", false),
                tracked(5, A::Member, "stranger", true),
                tracked(6, A::Member, "", false),
                draft,
                tracked(8, A::Unknown, "acme", false),
                bad_branch,
                tracked(10, A::FirstTimeContributor, "acme", false),
                // A fork flag alone is enough to refuse, whatever the owner.
                tracked(11, A::Owner, "acme", true),
            ],
            ROOT,
        );
        let numbers = observed
            .candidates
            .iter()
            .map(|candidate| candidate.external_id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(numbers, vec!["1", "2", "7"]);
        let first = &observed.candidates[0];
        assert_eq!(first.external_ref, "acme/widgets#1");
        assert_eq!(first.url, "https://github.com/acme/widgets/pull/1");
        assert_eq!(first.status_name, "Open");
        assert_eq!(first.description, None);
        let facts = first.pull_request.as_ref().unwrap();
        assert_eq!(facts.head.repository_root, ROOT);
        assert_eq!(facts.head.name, "feature/1");
        assert_eq!(facts.base_branch, "main");
        assert_eq!(observed.candidates[2].status_name, "Draft");
    }

    #[test]
    fn provider_failures_stay_typed() {
        assert_eq!(
            provider_failure(ProviderFailure::Unauthorized),
            TaskSourceFailure::CredentialsInvalid
        );
        assert_eq!(
            provider_failure(ProviderFailure::RateLimited),
            TaskSourceFailure::RateLimited
        );
        assert_eq!(retry_after(ProviderFailure::RateLimited), Some(60));
        assert_eq!(
            provider_failure(ProviderFailure::Offline),
            TaskSourceFailure::ProviderUnavailable
        );
        assert_eq!(
            provider_failure(ProviderFailure::OutputLimit),
            TaskSourceFailure::ResponseTooLarge
        );
        assert_eq!(
            provider_failure(ProviderFailure::MalformedResponse),
            TaskSourceFailure::MalformedResponse
        );
    }

    pub(crate) struct Fixture {
        pub(crate) runtime: CoreRuntime,
        pub(crate) root: PathBuf,
        pub(crate) project_id: String,
    }

    impl Fixture {
        pub(crate) fn new(project_folder: Option<&Path>) -> Self {
            let root = std::env::temp_dir().join(format!(
                "termloop-core-pull-request-source-{}-{}",
                std::process::id(),
                uuid::Uuid::new_v4()
            ));
            let project_root =
                project_folder.map_or_else(|| root.join("project"), Path::to_path_buf);
            std::fs::create_dir_all(&project_root).unwrap();
            let mut runtime =
                CoreRuntime::open(root.join("state.json"), TerminalService::default(), 1).unwrap();
            let project = runtime
                .create_project(json!({"name":"Project","folderPath":project_root}))
                .unwrap();
            Self {
                runtime,
                root,
                project_id: project["id"].as_str().unwrap().into(),
            }
        }

        pub(crate) fn create_source(&mut self, id: &str, policy: &str) -> TaskSourceMutation {
            let revision = self.runtime.state_revision();
            self.runtime
                .create_pull_request_task_source(
                    id.into(),
                    &self.project_id,
                    "Team pull requests".into(),
                    vec![" main ".into(), "develop".into()],
                    policy,
                    5,
                    300,
                    revision,
                    10,
                    false,
                    false,
                )
                .unwrap()
        }

        pub(crate) fn refresh(
            &mut self,
            source_id: &str,
            observed: TaskSourceObservation,
            now: u64,
        ) {
            let generation = self
                .runtime
                .task_source_view_by_id(source_id)
                .unwrap()
                .configuration
                .generation;
            let plan = self
                .runtime
                .prepare_task_source_refresh(source_id, generation, now)
                .unwrap();
            assert!(matches!(
                plan.request,
                TaskSourceRefreshRequest::PullRequests(_)
            ));
            self.runtime
                .apply_task_source_refresh(
                    plan,
                    TaskSourceRefreshOutcome::Observed(Box::new(observed)),
                    now,
                )
                .unwrap();
        }

        pub(crate) fn import(
            &mut self,
            source_id: &str,
            external_id: &str,
            task_id: &str,
        ) -> Value {
            let candidate = self
                .runtime
                .task_source_candidates(source_id)
                .unwrap()
                .into_iter()
                .find(|candidate| candidate.candidate.external_id == external_id)
                .unwrap();
            let revision = self.runtime.state_revision();
            self.runtime
                .import_task_source_candidate(
                    source_id,
                    external_id,
                    candidate.observed_generation,
                    candidate.observation_sequence,
                    revision,
                    task_id.into(),
                    50,
                )
                .unwrap()
                .task
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    use serde_json::Value;

    fn candidate_state(fixture: &Fixture, source_id: &str, external_id: &str) -> &'static str {
        fixture
            .runtime
            .task_source_candidates(source_id)
            .unwrap()
            .into_iter()
            .find(|candidate| candidate.candidate.external_id == external_id)
            .unwrap()
            .state
    }

    #[test]
    fn create_validates_tracked_branches_and_update_rejects_jira_commands() {
        let mut fixture = Fixture::new(None);
        let created = fixture.create_source("pr-source", "review");
        assert_eq!(
            created.source.tracked_branches,
            vec!["main".to_string(), "develop".to_string()]
        );
        assert_eq!(
            created.source.site_base_url,
            GITHUB_PULL_REQUEST_SITE_BASE_URL
        );
        let revision = fixture.runtime.state_revision();
        for bad in [
            vec![],
            vec!["main".into(), "main".into()],
            vec!["-x".into()],
        ] {
            assert!(matches!(
                fixture.runtime.create_pull_request_task_source(
                    "other".into(),
                    &fixture.project_id.clone(),
                    "PRs".into(),
                    bad,
                    "review",
                    5,
                    300,
                    revision,
                    10,
                    false, false),
                Err(CoreError::InvalidParams(field)) if field == "trackedBranches"
            ));
        }
        // The Jira update command never edits a pull-request source.
        assert!(matches!(
            fixture.runtime.update_task_source(
                "pr-source",
                "Renamed".into(),
                true,
                "https://acme.atlassian.net".into(),
                "all",
                vec![],
                vec![],
                None,
                "review",
                5,
                300,
                None,
                1,
                revision,
                20,
            ),
            Err(CoreError::InvalidParams(field)) if field == "sourceId"
        ));
        assert!(
            fixture
                .runtime
                .task_source_is_pull_request("pr-source")
                .unwrap()
        );
        let updated = fixture
            .runtime
            .update_pull_request_task_source(
                "pr-source",
                "Renamed".into(),
                true,
                vec!["release".into()],
                "autoAdd",
                3,
                600,
                1,
                revision,
                20,
                None,
                None,
            )
            .unwrap();
        assert_eq!(updated.source.generation, 2);
        assert_eq!(updated.source.tracked_branches, vec!["release".to_string()]);
        assert!(matches!(
            fixture.runtime.update_pull_request_task_source(
                "pr-source",
                "Renamed".into(),
                true,
                vec!["release".into()],
                "autoAdd",
                3,
                600,
                1,
                fixture.runtime.state_revision(),
                30,
                None,
                None
            ),
            Err(CoreError::RevisionConflict)
        ));
    }

    #[test]
    fn only_non_pull_request_sources_may_hold_credentials() {
        let mut fixture = Fixture::new(None);
        fixture.create_source("pr-source", "review");
        let revision = fixture.runtime.state_revision();
        let project_id = fixture.project_id.clone();
        fixture
            .runtime
            .create_task_source(
                "jira-source".into(),
                &project_id,
                "Jira".into(),
                "https://acme.atlassian.net".into(),
                "assignedToMe",
                vec![],
                vec![],
                None,
                "review",
                5,
                300,
                None,
                revision,
                20,
            )
            .unwrap();
        assert_eq!(
            fixture.runtime.task_sources_with_possible_credentials(&[
                "pr-source".into(),
                "jira-source".into(),
                "unknown".into(),
            ]),
            vec!["jira-source".to_string(), "unknown".to_string()]
        );
    }

    #[test]
    fn import_binds_the_head_branch_once_and_refresh_only_retitles() {
        use PullRequestAuthorAssociation as A;
        let mut fixture = Fixture::new(None);
        fixture.create_source("pr-source", "review");
        fixture.refresh(
            "pr-source",
            observation(vec![tracked(1, A::Member, "acme", false)], ROOT),
            20,
        );
        assert_eq!(candidate_state(&fixture, "pr-source", "1"), "new");
        let task = fixture.import("pr-source", "1", "task-pr");
        assert_eq!(task["id"], "task-pr");
        assert_eq!(task["status"], "open");
        let record = fixture
            .runtime
            .store
            .tasks()
            .iter()
            .find(|task| task.id == "task-pr")
            .unwrap()
            .clone();
        assert_eq!(
            record.branch,
            Some(TaskBranchBinding {
                repository_root: ROOT.into(),
                name: "feature/1".into(),
            })
        );
        assert!(record.worktree.is_none());
        assert_eq!(record.brief, None);
        let link = fixture.runtime.store.issue_links()[0].clone();
        assert_eq!(link.provider, IssueLinkProvider::PullRequest);
        assert_eq!(link.external_ref, "acme/widgets#1");
        assert_eq!(link.source_id.as_deref(), Some("pr-source"));
        assert_eq!(
            link.url.as_deref(),
            Some("https://github.com/acme/widgets/pull/1")
        );
        assert_eq!(candidate_state(&fixture, "pr-source", "1"), "added");

        // Importing the same pull request again returns the same Task.
        let tasks_before = fixture.runtime.store.tasks().len();
        let again = fixture.import("pr-source", "1", "task-pr-2");
        assert_eq!(again["id"], "task-pr");
        assert_eq!(fixture.runtime.store.tasks().len(), tasks_before);

        // A second source of the same Project and repository sees the Task.
        fixture.create_source("pr-source-2", "review");
        fixture.refresh(
            "pr-source-2",
            observation(vec![tracked(1, A::Member, "acme", false)], ROOT),
            25,
        );
        assert_eq!(candidate_state(&fixture, "pr-source-2", "1"), "added");
        assert_eq!(
            fixture.import("pr-source-2", "1", "task-pr-3")["id"],
            "task-pr"
        );

        // The user's brief and a closed status survive a retitling refresh.
        fixture
            .runtime
            .handle(
                "task.updateBrief",
                json!({"taskId":"task-pr","brief":"My notes"}),
            )
            .unwrap();
        let brief_before = fixture
            .runtime
            .store
            .tasks()
            .iter()
            .find(|task| task.id == "task-pr")
            .unwrap()
            .brief
            .clone();
        fixture
            .runtime
            .handle("task.close", json!({"taskId":"task-pr"}))
            .unwrap();
        let mut retitled = tracked(1, A::Member, "acme", false);
        retitled.summary.title = "Renamed upstream".into();
        retitled.summary.updated_at_epoch_ms = 9_999;
        fixture.refresh("pr-source", observation(vec![retitled], ROOT), 40);
        let record = fixture
            .runtime
            .store
            .tasks()
            .iter()
            .find(|task| task.id == "task-pr")
            .unwrap()
            .clone();
        assert_eq!(record.title, "Renamed upstream");
        assert_eq!(brief_before.as_deref(), Some("My notes"));
        assert_eq!(record.brief, brief_before);
        assert_eq!(record.status, TaskStatus::Closed);
        assert_eq!(
            fixture.runtime.store.issue_links()[0]
                .external_updated_at
                .as_deref(),
            Some("9999")
        );
    }

    #[test]
    fn a_head_branch_already_held_by_another_task_is_a_possible_duplicate() {
        use PullRequestAuthorAssociation as A;
        let mut fixture = Fixture::new(None);
        fixture.create_source("pr-source", "review");
        fixture.refresh(
            "pr-source",
            observation(vec![tracked(1, A::Member, "acme", false)], ROOT),
            20,
        );
        fixture.import("pr-source", "1", "task-pr");
        // Another pull request from the same head branch (e.g. retargeted).
        let mut same_head = tracked(2, A::Member, "acme", false);
        same_head.summary.head_branch = "feature/1".into();
        fixture.refresh(
            "pr-source",
            observation(vec![tracked(1, A::Member, "acme", false), same_head], ROOT),
            30,
        );
        assert_eq!(
            candidate_state(&fixture, "pr-source", "2"),
            "possibleDuplicate"
        );
        let candidate = fixture
            .runtime
            .task_source_candidates("pr-source")
            .unwrap()
            .into_iter()
            .find(|candidate| candidate.candidate.external_id == "2")
            .unwrap();
        let revision = fixture.runtime.state_revision();
        assert!(matches!(
            fixture.runtime.import_task_source_candidate(
                "pr-source",
                "2",
                candidate.observed_generation,
                candidate.observation_sequence,
                revision,
                "task-dup".into(),
                60,
            ),
            Err(CoreError::InvalidParams(_))
        ));
    }

    #[test]
    fn pull_request_projection_keeps_the_jira_shape_out() {
        use PullRequestAuthorAssociation as A;
        let mut fixture = Fixture::new(None);
        fixture.create_source("pr-source", "review");
        fixture.refresh(
            "pr-source",
            observation(vec![tracked(3, A::Owner, "acme", false)], ROOT),
            20,
        );
        let view = fixture.runtime.task_source_view_by_id("pr-source").unwrap();
        let source = crate::task_source_pull_request_view_json(&view);
        assert_eq!(source["provider"], "githubPullRequests");
        assert_eq!(source["trackedBranches"], json!(["main", "develop"]));
        assert!(source.get("siteBaseUrl").is_none());
        let candidates = fixture.runtime.task_source_candidates("pr-source").unwrap();
        let candidate = crate::task_source_pull_request_candidate_json(&candidates[0]).unwrap();
        assert_eq!(candidate["number"], 3);
        assert_eq!(candidate["headBranch"], "feature/3");
        assert_eq!(candidate["updatedAtEpochMs"], 1_003);
        assert_eq!(candidate["state"], "new");
        assert!(candidate.get("key").is_none());
    }
}
