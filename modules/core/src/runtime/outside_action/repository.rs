//! The checkout an agent action works with when it is about the repository.
//!
//! It is planned under the core lock, prepared outside it (Git and GitHub),
//! and settled under it again; only then does the run say `running`. The
//! checkout is a place of the evaluation pool. Everything Git keeps about the
//! agent's work is in a private repository of the run, so the next user of
//! the place finds nothing of it and the Project's refs never move.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use termloop_domain::{PlaybookActionReason, PlaybookActionRun, TaskLanding};
use termloop_gitio::{AgentRepository, FetchSource, GitRunner, LandingMethod, ObjectId};
use termloop_invocation::{LandedChange, RepositoryActionFacts};
use termloop_providers::{
    AgentGitHubAnswer, AgentGitHubRequest, GitHubAppConnection, GitHubAppContentsAccess,
    GitHubAppFailure, GitHubRepository,
};

use super::{Ready, STARTS_MAX};
use crate::CoreRuntime;
use crate::runtime::agent_work::submission::WorkHost;
use crate::runtime::playbook_evaluation::workspace::{EvaluationWorkspacePlan, PreparedEvaluation};
use crate::runtime::playbook_fixer::submission::{GITHUB_TIMEOUT, PrivateFolder};
use crate::session_launch::AgentLaunchPlan;
use crate::task_source::pull_request_actions::{ActionSubject, Obstacle, given_up, waiting_for};

/// GitHub, as an agent that works with the repository needs it. All of it
/// acts as the App or with the owner's stored token.
pub(crate) trait RepositoryHost: WorkHost {
    fn fetch_source(&self, repository: &GitHubRepository) -> Result<FetchSource, GitHubAppFailure>;
    fn request(
        &self,
        repository: &GitHubRepository,
        request: &AgentGitHubRequest,
    ) -> Result<AgentGitHubAnswer, GitHubAppFailure>;
}

impl RepositoryHost for GitHubAppConnection {
    fn fetch_source(&self, repository: &GitHubRepository) -> Result<FetchSource, GitHubAppFailure> {
        let authorization = self
            .fetch_authorization(repository, GITHUB_TIMEOUT)?
            .ok_or(GitHubAppFailure::Refused)?;
        FetchSource::github(&repository.owner, &repository.name, authorization)
            .map_err(|_| GitHubAppFailure::Malformed)
    }

    fn request(
        &self,
        repository: &GitHubRepository,
        request: &AgentGitHubRequest,
    ) -> Result<AgentGitHubAnswer, GitHubAppFailure> {
        self.agent_request(repository, request, GITHUB_TIMEOUT)
    }
}

/// Where the change is on the branch its step stands on.
#[derive(Clone)]
struct Landing {
    branch: String,
    commit: String,
    /// The pull request that made `commit`.
    number: u64,
}

/// What a run that works with the repository needs, as Core knows it.
#[derive(Clone)]
pub(super) struct RepositoryNeed {
    host: Arc<dyn RepositoryHost>,
    repository: GitHubRepository,
    number: u64,
    head: String,
    /// Every branch the Project tracks or names in its configuration.
    followed: Vec<String>,
    step_branch: Option<String>,
    landing: Option<Landing>,
    protected_paths: Vec<String>,
    /// Its own agent wrote the change, so it never approves it.
    wrote_change: bool,
}

/// What a run needs from outside the core lock before its agent starts.
pub struct RepositoryActionPreparation {
    run_id: String,
    need: RepositoryNeed,
    state_directory: PathBuf,
    workspace: EvaluationWorkspacePlan,
}

pub struct PreparedRepositoryAction {
    run_id: String,
    outcome: Result<Prepared, PlaybookActionReason>,
}

struct Prepared {
    work: Arc<RepositoryWork>,
    facts: RepositoryActionFacts,
    workspace: PreparedEvaluation,
}

/// What one running agent has of the repository.
pub(super) struct RepositoryWork {
    pub(super) host: Arc<dyn RepositoryHost>,
    pub(super) repository: GitHubRepository,
    pub(super) checkout: AgentRepository,
    /// Holds what Git keeps about it, and goes with it.
    _folder: PrivateFolder,
    /// The branches it knows, the repository's default one included.
    pub(super) followed: Vec<String>,
    pub(super) number: u64,
    pub(super) head: String,
    /// Commits whose content already is in the repository for everyone.
    pub(super) known: Vec<ObjectId>,
    pub(super) protected_paths: Vec<String>,
    pub(super) wrote_change: bool,
    /// Who its commits and reviews are by, when the App acts.
    pub(super) author: String,
    pub(super) done: Mutex<WorkDone>,
    closed: AtomicBool,
}

/// What it did so far. Whoever holds it uses the checkout alone.
#[derive(Default)]
pub(super) struct WorkDone {
    pub(super) calls: u32,
    pub(super) requests: u32,
    pub(super) writes: u32,
    pub(super) pushed: Vec<PushedBranch>,
    pub(super) opened: Vec<u64>,
    pub(super) issues: Vec<u64>,
}

#[derive(Clone)]
pub(super) struct PushedBranch {
    pub(super) name: String,
    pub(super) head: String,
    pub(super) commits: Vec<String>,
}

impl RepositoryWork {
    /// The run is over: nothing more is written anywhere.
    pub(super) fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }

    pub(super) fn is_open(&self) -> bool {
        !self.closed.load(Ordering::SeqCst)
    }

    /// Whether a call of the agent still works with it.
    pub(super) fn is_used(work: &Arc<Self>) -> bool {
        Arc::strong_count(work) > 1
    }
}

impl RepositoryActionPreparation {
    /// What to settle when the preparation itself stops unexpectedly.
    pub fn unprepared(&self) -> PreparedRepositoryAction {
        PreparedRepositoryAction {
            run_id: self.run_id.clone(),
            outcome: Err(PlaybookActionReason::RepositoryUnavailable),
        }
    }

    /// Blocking: GitHub, Git, and disk. Never call it under the core lock.
    pub fn prepare(self) -> PreparedRepositoryAction {
        PreparedRepositoryAction {
            run_id: self.run_id.clone(),
            outcome: self.prepare_checkout(),
        }
    }

    fn prepare_checkout(self) -> Result<Prepared, PlaybookActionReason> {
        const UNAVAILABLE: PlaybookActionReason = PlaybookActionReason::RepositoryUnavailable;
        let need = self.need;
        // Nothing here is ever done with the server's personal login.
        match need.host.contents_access(&need.repository) {
            Ok(GitHubAppContentsAccess::Write | GitHubAppContentsAccess::ReadOnly) => {}
            Ok(_) => return Err(PlaybookActionReason::GithubNotConnected),
            // It may still read and review.
            Err(GitHubAppFailure::TokenRefused) => {}
            Err(failure) => return Err(github_reason(failure)),
        }
        let author = need.host.author(&need.repository).map_err(github_reason)?;
        let author_name = author.name.clone();
        let default = need
            .host
            .default_branch(&need.repository)
            .map_err(github_reason)?;
        let mut followed = need.followed;
        if !followed.contains(&default) {
            followed.push(default);
        }
        let workspace = self.workspace.prepare().map_err(|_| UNAVAILABLE)?;
        let commit = object_id(&workspace.workspace.commit).ok_or(UNAVAILABLE)?;
        let runner = GitRunner::discover().map_err(|_| UNAVAILABLE)?;
        let place = runner
            .inspect_repository(workspace.workspace.directory.as_ref())
            .map_err(|_| UNAVAILABLE)?;
        let folder = PrivateFolder::create(&self.state_directory).ok_or(UNAVAILABLE)?;
        let checkout = runner
            .agent_repository(
                folder.path(),
                &place.common_dir,
                place.worktree_root.as_deref().ok_or(UNAVAILABLE)?,
                &commit,
                author,
            )
            .map_err(|_| UNAVAILABLE)?;
        let source = need
            .host
            .fetch_source(&need.repository)
            .map_err(github_reason)?;
        let mut numbers = vec![need.number];
        numbers.extend(need.landing.as_ref().map(|landing| landing.number));
        numbers.dedup();
        let followed = checkout
            .fetch(&source, &followed, &numbers)
            .map_err(|_| UNAVAILABLE)?;
        let tip = |branch: &str| checkout.followed_tip(branch).ok().flatten();
        let step_branch = need.step_branch.filter(|branch| followed.contains(branch));
        let start = step_branch
            .as_deref()
            .or(followed.first().map(String::as_str))
            .and_then(tip)
            .unwrap_or_else(|| commit.clone());
        checkout.start_at(&start).map_err(|_| UNAVAILABLE)?;
        // What cannot be told stays unknown; the agent can look itself.
        let landed = need.landing.and_then(|landing| {
            let head = checkout.pull_request_head(landing.number).ok()??;
            let found = checkout
                .landing(&object_id(&landing.commit)?, &head)
                .ok()??;
            Some((landing.branch, found))
        });
        let mut known = followed
            .iter()
            .filter_map(|branch| tip(branch))
            .collect::<Vec<_>>();
        known.push(commit);
        known.extend(landed.iter().flat_map(|(_, found)| found.commits.clone()));
        let facts = RepositoryActionFacts {
            repository: format!("{}/{}", need.repository.owner, need.repository.name),
            followed_branches: followed.clone(),
            step_branch,
            landed: landed.map(|(branch, found)| LandedChange {
                branch,
                how: match found.method {
                    LandingMethod::Merge => "merge",
                    LandingMethod::Squash => "squash",
                    LandingMethod::Rebase => "rebase",
                },
                commits: found
                    .commits
                    .iter()
                    .map(|commit| commit.as_hex().to_owned())
                    .collect(),
            }),
        };
        Ok(Prepared {
            work: Arc::new(RepositoryWork {
                host: need.host,
                repository: need.repository,
                checkout,
                _folder: folder,
                followed,
                number: need.number,
                head: need.head,
                known,
                protected_paths: need.protected_paths,
                wrote_change: need.wrote_change,
                author: author_name,
                done: Mutex::default(),
                closed: AtomicBool::new(false),
            }),
            facts,
            workspace,
        })
    }
}

pub(super) fn object_id(commit: &str) -> Option<ObjectId> {
    ObjectId::from_hex(commit.as_bytes().to_vec()).ok()
}

fn github_reason(failure: GitHubAppFailure) -> PlaybookActionReason {
    match failure {
        GitHubAppFailure::Unauthorized | GitHubAppFailure::TokenRejected => {
            PlaybookActionReason::CredentialsInvalid
        }
        GitHubAppFailure::Refused | GitHubAppFailure::TokenRefused => {
            PlaybookActionReason::PermissionDenied
        }
        GitHubAppFailure::RateLimited => PlaybookActionReason::RateLimited,
        GitHubAppFailure::Malformed => PlaybookActionReason::MalformedResponse,
        GitHubAppFailure::Timeout | GitHubAppFailure::Offline | GitHubAppFailure::Failed => {
            PlaybookActionReason::ProviderUnavailable
        }
    }
}

impl CoreRuntime {
    pub(super) fn repository_need(
        &self,
        run: &PlaybookActionRun,
        subject: &ActionSubject<'_>,
    ) -> Result<RepositoryNeed, Obstacle> {
        let host = match &self.outside_actions.host {
            Some(host) => host.clone(),
            None => self
                .github_client
                .as_ref()
                .map(|github| github.app().clone())
                .filter(GitHubAppConnection::may_act)
                .map(|github| Arc::new(github) as Arc<dyn RepositoryHost>)
                .ok_or(Obstacle::Wait(PlaybookActionReason::GithubNotConnected))?,
        };
        let step_branch = self.pull_request_base(subject, run);
        // After a direct merge the commits are the ones a pull request made on
        // an earlier branch; the very same are on this one.
        let landing = step_branch.as_ref().and_then(|branch| {
            let landings = self
                .store
                .task_landings()
                .iter()
                .filter(|landing| landing.task_id == run.task_id);
            let landing = TaskLanding::with_commits_of(landings, branch)?;
            Some(Landing {
                branch: branch.clone(),
                commit: landing.commit_oid.clone(),
                number: landing.pull_request_number?,
            })
        });
        let wrote_change = match subject.action {
            termloop_domain::PlaybookStepAction::Agent(action) => action
                .team_agent_id
                .as_deref()
                .is_some_and(|agent| self.wrote_pull_request_of(agent, &run.task_id)),
            _ => false,
        };
        Ok(RepositoryNeed {
            host,
            repository: subject.repository.clone(),
            number: subject.number,
            head: run.head_commit.clone(),
            followed: self.kept_branches(&run.project_id),
            step_branch,
            landing,
            protected_paths: self
                .effective_run_environment(&run.project_id)
                .effective_protected_paths(),
            wrote_change,
        })
    }

    /// Leases a checkout and leaves its preparation to the server. Without a
    /// free one the run simply waits for the next pass.
    pub(super) fn prepare_repository_action(
        &mut self,
        run: &PlaybookActionRun,
        need: &RepositoryNeed,
    ) {
        let Ok(workspace) = self.lease_repository_workspace(
            &run.id,
            &run.project_id,
            &run.task_id,
            &run.head_commit,
        ) else {
            return;
        };
        self.outside_actions.preparing.insert(run.id.clone());
        self.outside_actions
            .preparations
            .push(RepositoryActionPreparation {
                run_id: run.id.clone(),
                need: need.clone(),
                state_directory: self.store.state_directory().to_owned(),
                workspace,
            });
    }

    /// What `plan_due_outside_actions` found to be prepared. Each is settled
    /// with `settle_repository_action`.
    pub fn take_repository_action_preparations(&mut self) -> Vec<RepositoryActionPreparation> {
        std::mem::take(&mut self.outside_actions.preparations)
    }

    /// Starts the agent of a prepared run when everything still is as it was.
    /// Otherwise the run says why it does not start.
    pub fn settle_repository_action(
        &mut self,
        prepared: PreparedRepositoryAction,
        now: u64,
    ) -> Option<(String, Box<AgentLaunchPlan>)> {
        let PreparedRepositoryAction { run_id, outcome } = prepared;
        self.outside_actions.preparing.remove(&run_id);
        let started = self.start_repository_action(&run_id, outcome, now);
        if started.is_none() {
            self.end_fixer_workspace(&run_id);
        }
        started.map(|plan| (run_id, plan))
    }

    fn start_repository_action(
        &mut self,
        run_id: &str,
        outcome: Result<Prepared, PlaybookActionReason>,
        now: u64,
    ) -> Option<Box<AgentLaunchPlan>> {
        let run = self
            .store
            .playbook_action_runs()
            .iter()
            .find(|run| {
                run.id == run_id && run.state == termloop_domain::PlaybookActionState::Waiting
            })?
            .clone();
        let prepared = match outcome {
            Ok(prepared) => prepared,
            Err(reason) => {
                let tried = PlaybookActionRun {
                    last_attempt_at_epoch_ms: Some(now),
                    ..run
                };
                // A person has to connect GitHub first; anything else is
                // tried a few times and then said to have failed.
                let next = if reason == PlaybookActionReason::GithubNotConnected {
                    waiting_for(tried, reason, now)
                } else {
                    let tried = PlaybookActionRun {
                        attempts: tried.attempts + 1,
                        ..tried
                    };
                    if tried.attempts >= STARTS_MAX {
                        given_up(tried, reason, now)
                    } else {
                        waiting_for(tried, reason, now)
                    }
                };
                self.keep_action_run(next);
                return None;
            }
        };
        if !self.action_may_start(&run) {
            return None;
        }
        // An admin may have changed the action, or somebody the change; the
        // next pass says so.
        let tools = self.tools_of_outside_action(&run, now)?.ok()?;
        let ready = self.ready_outside_action(&run, tools).ok()?;
        ready.repository.as_ref()?;
        let ready = self.with_recipient(&run, ready).ok()?;
        let ready = Ready {
            context: termloop_invocation::OutsideActionContext {
                repository: Some(prepared.facts),
                ..ready.context
            },
            ..ready
        };
        self.settle_fixer_workspace(run_id, &prepared.workspace);
        let plan = self.start_outside_action(run, ready, Some(prepared.work), now);
        match &plan {
            Some(plan) => {
                self.occupy_evaluation_workspace(run_id, &plan.session_identity().0);
            }
            None => self.take_back_outside_action(run_id, now),
        }
        plan
    }
}
