//! Deterministic Playbook step checks.
//!
//! A step whose completion is purely the Task branch's own pull request state
//! (open, checks passing, merged), or whether the branch has commits of its
//! own, is answered by TermLoop itself before the step's Routine is asked. The
//! read is fresh: it never consults the display-only Git-host Task projection,
//! the branch commit summary cache, or the provider row cache, because a
//! cached display affordance must never satisfy a delivery gate.
//!
//! The read follows the usual plan/observe/apply boundary. Core plans under its
//! lock, the Git and provider CLI work runs without it, and the outcome is
//! revalidated against the current claim before anything is recorded. A
//! decided answer is recorded through the same verdict path Routine reports
//! use; anything the read cannot decide falls back to the Routine.

use super::tracker_runtime::TrackerCheckCapability;
use super::{
    GitHostProjectionReason, LocalObservation, ProviderQuery, TaskSnapshot, map_git_error,
    normalize_candidate_sets, snapshot, worktree_branches,
};
use crate::companion_integrations::playbook_runtime::{RestartWatch, StewardStepVerdict};
use crate::task_worktree::TaskBranchCommitProbe;
use crate::{CoreError, CoreRuntime};
use serde_json::Value;
use std::time::Duration;
use termloop_domain::{
    PLAYBOOK_EVIDENCE_MAX_BYTES, PlaybookDeterministicCheck, PlaybookDeterministicCheckKind,
    PlaybookDeterministicFallback as Fallback, PlaybookGateKind, PlaybookMilestone,
    PlaybookStepEvaluator, PlaybookStepVerdict, RoutineActionHandling,
};
use termloop_gitio::{BranchCommitState, BranchCommitUnavailable, GitRunner};
use termloop_providers::{
    AzureDevOpsClient, CheckState, GitHostProvider, GitHubClient, ProviderFailure,
    PullRequestState, PullRequestSummary,
};

/// One read covers local Git facts and every provider query it needs.
const READ_DEADLINE: Duration = Duration::from_secs(10);

/// A claimed step check TermLoop will try to answer itself.
#[derive(Clone)]
pub struct DeterministicStepPlan {
    capability: TrackerCheckCapability,
    milestone_id: String,
    /// `None` when the claim is planned only for an earlier step's restart
    /// watch; the step itself is then left to its Routine.
    check: Option<PlaybookDeterministicCheck>,
    watch: Option<RestartWatch>,
    snapshot: TaskSnapshot,
    github: Option<GitHubClient>,
    azure: Option<AzureDevOpsClient>,
    /// Set only for a commit check, whose read is local Git alone.
    commits: Option<TaskBranchCommitProbe>,
    landing_only: bool, // Answered from the landings core holds.
}

/// What the fresh read observed, waiting to be revalidated and applied.
pub struct DeterministicStepObservation {
    capability: TrackerCheckCapability,
    milestone_id: String,
    check: Option<PlaybookDeterministicCheck>,
    watch: Option<RestartWatch>,
    snapshot: TaskSnapshot,
    read: StepRead,
}

/// What one fresh read established, by the kind of check that asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StepRead {
    PullRequests(PullRequestRead),
    Commits(CommitRead),
    /// Nothing was read from outside: the check is answered from the
    /// landings Core already holds.
    Landings,
}

/// The Task branch's own commits, as one fresh local Git read counted them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CommitRead {
    Unavailable(Fallback),
    Read {
        branch: String,
        /// The base the commits were counted from, such as
        /// `refs/remotes/origin/development`.
        base: String,
        count: u64,
    },
}

/// The pull requests one fresh read found for the Task branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PullRequestRead {
    /// The read could not establish the Task branch's pull requests.
    Unavailable(Fallback),
    Read {
        /// A secret-free repository label for evidence, such as
        /// `github.com/owner/repo`.
        repository: String,
        branch: String,
        pull_requests: Vec<PullRequestSummary>,
        /// The provider reported more, or incomplete, results than it returned.
        truncated: bool,
    },
}

/// What a restart watch concluded from one fresh pull request read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WatchDecision {
    /// The read cannot tell; the watch keeps what it had.
    Unknown,
    /// No pull request was recorded yet; this newest one becomes the one
    /// later steps follow.
    Adopt(u64),
    /// A newer pull request is open; the evidence names it.
    Restart(String),
    /// Nothing newer.
    Quiet,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DeterministicDecision {
    Passed(String),
    Waiting(String),
    /// The host reports a result that waiting does not change. A no at a step
    /// whose no exit leads somewhere, and a wait everywhere else.
    No(String),
    /// Recorded exactly like this, whatever the step's Routine may do while
    /// it waits. `answered` is false when a person has to decide.
    Settled {
        verdict: PlaybookStepVerdict,
        evidence: String,
        answered: bool,
    },
    Fallback(Fallback),
}

/// What happens to a claim after its deterministic read was applied.
#[derive(Debug)]
pub enum DeterministicStepOutcome {
    /// The verdict was recorded; the claim is finished.
    Recorded { project_id: String, result: Value },
    /// Route the claim to its Routine evaluator exactly as without a
    /// deterministic check. Any fallback reason is already on the claim.
    Routine,
}

impl CoreRuntime {
    /// The deterministic read for this fresh step claim, or `None` when its
    /// step has no deterministic check or the claim already has an evaluator.
    pub fn plan_deterministic_step_check(
        &self,
        capability: &TrackerCheckCapability,
    ) -> Option<DeterministicStepPlan> {
        if self
            .playbook_evaluation
            .evaluations
            .contains_key(&capability.check_id)
            || self.is_step_trial(&capability.check_id)
        {
            return None;
        }
        let milestone = self.claimed_step_milestone(capability)?;
        let check = planned_check(milestone);
        // Any step, a human gate included, watches for the newer pull request
        // an earlier step opted to restart on.
        let watch = self.restart_watch(capability);
        let task_id = self.claimed_step_task_id(capability)?;
        if !self.change_is_on(&task_id) {
            return None;
        }
        let passed_over = self.pull_request_past_step(&capability.project_id, &task_id, milestone);
        if check.is_none() && watch.is_none() && passed_over.is_none() {
            return None;
        }
        let milestone_id = milestone.id.clone();
        let task = self.store.tasks().iter().find(|task| task.id == task_id)?;
        let commit_check = check
            .as_ref()
            .is_some_and(|check| check.kind == PlaybookDeterministicCheckKind::BranchCommitted);
        // Reads nothing from the host, unless a restart watch needs it.
        let from_landings = landing_check(check.as_ref()) || passed_over.is_some();
        let landing_only = from_landings && watch.is_none();
        let host_read = !(commit_check || landing_only);
        Some(DeterministicStepPlan {
            capability: capability.clone(),
            milestone_id,
            commits: commit_check
                .then(|| self.task_branch_commit_probe(&task.id))
                .flatten(),
            check,
            watch,
            landing_only,
            snapshot: {
                let mut snapshot = snapshot(task);
                snapshot.recorded_branches = self.recorded_task_branches(task);
                snapshot
            },
            github: host_read.then(|| self.github_client.clone()).flatten(),
            azure: host_read
                .then(|| self.azure_devops_client.clone())
                .flatten(),
        })
    }

    /// Revalidates a fresh read against the current claim and records its
    /// answer through the Routine verdict path, or hands the claim back to
    /// the Routine.
    pub fn apply_deterministic_step_check(
        &mut self,
        observation: DeterministicStepObservation,
        now_epoch_ms: u64,
    ) -> Result<DeterministicStepOutcome, CoreError> {
        let capability = observation.capability;
        let configuration = self.validate_current_check(&capability, now_epoch_ms)?;
        let current_step = self.claimed_step_milestone(&capability).cloned();
        let task_id = self.claimed_step_task_id(&capability);
        let still_asked = current_step.as_ref().is_some_and(|milestone| {
            milestone.id == observation.milestone_id
                && planned_check(milestone) == observation.check
        }) && self.restart_watch(&capability) == observation.watch;
        let same_binding = task_id.as_deref() == Some(observation.snapshot.task_id.as_str())
            && self.store.tasks().iter().any(|task| {
                let current = snapshot(task);
                current.task_id == observation.snapshot.task_id
                    && current.branch_name == observation.snapshot.branch_name
                    && current.repository_root == observation.snapshot.repository_root
            });
        // The board or the Task's branch moved while the read ran. The read
        // proves nothing about the current question; the Routine asks it.
        if !still_asked || !same_binding {
            return Ok(DeterministicStepOutcome::Routine);
        }
        let task_id = observation.snapshot.task_id;
        let mut focus = None;
        if let (Some(watch), StepRead::PullRequests(read)) = (&observation.watch, &observation.read)
        {
            focus = watch.pull_request_number;
            match watch_decision(watch, read) {
                WatchDecision::Restart(evidence) => {
                    let result = self.restart_for_new_pull_request(
                        &capability,
                        configuration,
                        &watch.milestone_id,
                        &task_id,
                        &evidence,
                        now_epoch_ms,
                    )?;
                    return Ok(DeterministicStepOutcome::Recorded {
                        project_id: capability.project_id,
                        result,
                    });
                }
                WatchDecision::Adopt(number) => {
                    self.adopt_restart_pull_request(
                        &capability.project_id,
                        &task_id,
                        &watch.milestone_id,
                        number,
                    )?;
                    focus = Some(number);
                }
                WatchDecision::Quiet | WatchDecision::Unknown => {}
            }
        }
        let passed_over = current_step
            .as_ref()
            .and_then(|step| self.passed_over_decision(&capability.project_id, &task_id, step));
        let decision = match (passed_over, observation.check) {
            (Some(decision), _) => decision,
            (None, None) => return Ok(DeterministicStepOutcome::Routine),
            (None, Some(check)) if landing_check(Some(&check)) => {
                self.change_reached_decision(&task_id, check.base_branch.as_deref())
            }
            (None, Some(check)) => decide_step(&check, &observation.read, focus),
        };
        let decision = match decision {
            DeterministicDecision::No(evidence)
                if current_step.is_none_or(|step| step.on_no.is_default()) =>
            {
                DeterministicDecision::Waiting(evidence)
            }
            decision => decision,
        };
        let mut is_answer = true;
        let (verdict, evidence) = match decision {
            DeterministicDecision::Settled {
                verdict,
                evidence,
                answered,
            } => {
                is_answer = answered;
                (verdict, evidence)
            }
            DeterministicDecision::Fallback(reason) => {
                self.mark_step_evaluation(
                    &capability,
                    PlaybookStepEvaluator::Routine,
                    Some(reason),
                );
                return Ok(DeterministicStepOutcome::Routine);
            }
            // Waiting actions belong to the Routine's run; let it observe
            // and propose them exactly as it does without this check.
            DeterministicDecision::Waiting(_)
                if configuration.action_handling != RoutineActionHandling::Off =>
            {
                return Ok(DeterministicStepOutcome::Routine);
            }
            DeterministicDecision::Waiting(evidence) => (PlaybookStepVerdict::Waiting, evidence),
            DeterministicDecision::Passed(evidence) => (PlaybookStepVerdict::Passed, evidence),
            DeterministicDecision::No(evidence) => (PlaybookStepVerdict::Blocked, evidence),
        };
        self.mark_step_evaluation(&capability, PlaybookStepEvaluator::Deterministic, None);
        let recorded = self.record_decided_step(
            &capability,
            StewardStepVerdict {
                task_id,
                verdict,
                evidence,
                due_in_seconds: None,
                waiting_on: None,
            },
            is_answer,
            now_epoch_ms,
        );
        match recorded {
            Ok(result) => Ok(DeterministicStepOutcome::Recorded {
                project_id: capability.project_id,
                result,
            }),
            Err(error) => {
                // A claim that survives must not carry a deterministic mark
                // into a later Routine answer.
                self.mark_step_evaluation(&capability, PlaybookStepEvaluator::Routine, None);
                Err(error)
            }
        }
    }

    fn record_decided_step(
        &mut self,
        capability: &TrackerCheckCapability,
        verdict: StewardStepVerdict,
        answered: bool,
        now_epoch_ms: u64,
    ) -> Result<Value, CoreError> {
        let report_id = termloop_platform::generate_opaque_id();
        if answered {
            self.apply_playbook_step_verdicts(capability, vec![verdict], report_id, now_epoch_ms)
        } else {
            self.block_unanswered_playbook_step(capability, verdict, report_id, now_epoch_ms)
        }
    }
}

impl DeterministicStepPlan {
    /// The bounded read the claim would make if it ran now.
    pub fn timeout(&self) -> Duration {
        READ_DEADLINE
    }

    /// Runs the fresh Git and provider read. Blocking; call without the core
    /// lock.
    pub fn observe(self) -> DeterministicStepObservation {
        if self.landing_only {
            return self.observed(StepRead::Landings);
        }
        let read = if self.is_commit_check() {
            StepRead::Commits(read_task_branch_commits(
                &self.snapshot,
                self.commits.as_ref(),
            ))
        } else {
            StepRead::PullRequests(read_task_branch_pull_requests(
                &self.snapshot,
                &self.github,
                &self.azure,
                self.check.as_ref().is_some_and(|check| {
                    check.kind == PlaybookDeterministicCheckKind::PullRequestChecksPassing
                }),
            ))
        };
        self.observed(read)
    }

    /// The observation for a read that could not complete in time.
    pub fn timed_out(self) -> DeterministicStepObservation {
        self.unavailable(Fallback::Timeout)
    }

    /// The observation for a read whose worker failed before answering.
    pub fn failed(self) -> DeterministicStepObservation {
        let reason = if self.is_commit_check() {
            Fallback::CommitsUnavailable
        } else {
            Fallback::ProviderFailure
        };
        self.unavailable(reason)
    }

    fn is_commit_check(&self) -> bool {
        self.check
            .as_ref()
            .is_some_and(|check| check.kind == PlaybookDeterministicCheckKind::BranchCommitted)
    }

    fn unavailable(self, reason: Fallback) -> DeterministicStepObservation {
        if self.landing_only {
            return self.observed(StepRead::Landings);
        }
        let read = if self.is_commit_check() {
            StepRead::Commits(CommitRead::Unavailable(reason))
        } else {
            StepRead::PullRequests(PullRequestRead::Unavailable(reason))
        };
        self.observed(read)
    }

    fn observed(self, read: StepRead) -> DeterministicStepObservation {
        DeterministicStepObservation {
            capability: self.capability,
            milestone_id: self.milestone_id,
            check: self.check,
            watch: self.watch,
            snapshot: self.snapshot,
            read,
        }
    }
}

fn read_task_branch_commits(
    task: &TaskSnapshot,
    probe: Option<&TaskBranchCommitProbe>,
) -> CommitRead {
    let (Some(probe), true) = (probe, task.branch_name.is_some()) else {
        return CommitRead::Unavailable(Fallback::NoTaskBranch);
    };
    match probe.observe() {
        Ok(states) => commit_read(states),
        Err(CoreError::GitObservationTimedOut) => CommitRead::Unavailable(Fallback::Timeout),
        Err(_) => CommitRead::Unavailable(Fallback::CommitsUnavailable),
    }
}

/// The Task branch's read, unless it has no commits of its own and a branch
/// the Task was continued on has some. Pure.
pub(crate) fn commit_read(states: Vec<(String, BranchCommitState)>) -> CommitRead {
    let read = |(branch, state): (String, BranchCommitState)| match state {
        BranchCommitState::Available { base_ref, count } => CommitRead::Read {
            branch,
            base: short_ref(&String::from_utf8_lossy(base_ref.as_bytes())),
            count,
        },
        BranchCommitState::Unavailable {
            reason: BranchCommitUnavailable::BranchMissing,
            ..
        } => CommitRead::Unavailable(Fallback::NoTaskBranch),
        BranchCommitState::Unavailable { .. } => {
            CommitRead::Unavailable(Fallback::CommitsUnavailable)
        }
    };
    let mut reads = states.into_iter().map(read);
    let Some(primary) = reads.next() else {
        return CommitRead::Unavailable(Fallback::CommitsUnavailable);
    };
    if matches!(primary, CommitRead::Read { count, .. } if count > 0) {
        return primary;
    }
    reads
        .find(|read| matches!(read, CommitRead::Read { count, .. } if *count > 0))
        .unwrap_or(primary)
}

/// `refs/remotes/origin/main` reads as `origin/main` in evidence.
fn short_ref(reference: &str) -> String {
    reference
        .strip_prefix("refs/remotes/")
        .or_else(|| reference.strip_prefix("refs/heads/"))
        .unwrap_or(reference)
        .to_owned()
}

pub(super) fn read_task_branch_pull_requests(
    task: &TaskSnapshot,
    github: &Option<GitHubClient>,
    azure: &Option<AzureDevOpsClient>,
    include_checks: bool,
) -> PullRequestRead {
    let (Some(branch), Some(repository_root)) = (&task.branch_name, &task.repository_root) else {
        return PullRequestRead::Unavailable(Fallback::NoTaskBranch);
    };
    let Ok(deadline) = termloop_platform::MonotonicDeadline::after(READ_DEADLINE) else {
        return PullRequestRead::Unavailable(Fallback::Timeout);
    };
    let remaining = || deadline.remaining().ok_or(Fallback::Timeout);
    let local = remaining()
        .and_then(|remaining| {
            GitRunner::discover_with_timeout(remaining.min(Duration::from_millis(2_500)))
                .map_err(|error| local_fallback(map_git_error(&error)))
        })
        .and_then(|runner| gate_candidates(task, branch, repository_root, &runner, &remaining));
    let local: LocalObservation = match local {
        Ok(local) => local,
        Err(reason) => return PullRequestRead::Unavailable(reason),
    };
    if let Some(reason) = local.local_reason.filter(|_| local.candidates.is_empty()) {
        return PullRequestRead::Unavailable(local_fallback(reason));
    }
    // Remotes the read could not fully resolve might hold another pull
    // request, so "exactly one" could not be proven.
    if local.candidates.is_empty() || local.candidate_truncated {
        return PullRequestRead::Unavailable(Fallback::UnsupportedRepository);
    }
    let repository = repository_label(&local.candidates[0]);
    let mut pull_requests = Vec::new();
    let mut truncated = false;
    let github_queries = local
        .candidates
        .iter()
        .filter_map(|candidate| match candidate {
            ProviderQuery::Github(query) => Some(query.clone()),
            ProviderQuery::Azure(_) => None,
        })
        .collect::<Vec<_>>();
    if !github_queries.is_empty() {
        let Some(client) = github else {
            return PullRequestRead::Unavailable(Fallback::ProviderUnavailable);
        };
        let results = match remaining().and_then(|remaining| {
            client
                .query_with_timeout(&github_queries, remaining)
                .map_err(provider_fallback)
        }) {
            Ok(results) => results,
            Err(reason) => return PullRequestRead::Unavailable(reason),
        };
        for result in results {
            if let Some(failure) = result.failure {
                return PullRequestRead::Unavailable(provider_fallback(failure));
            }
            truncated |= result.truncated || !result.parent_resolved;
            pull_requests.extend(result.matches);
        }
    }
    for candidate in &local.candidates {
        let ProviderQuery::Azure(query) = candidate else {
            continue;
        };
        let Some(client) = azure else {
            return PullRequestRead::Unavailable(Fallback::ProviderUnavailable);
        };
        let scan = match remaining().and_then(|remaining| {
            client
                .query_pull_requests_with_timeout(query, None, include_checks, remaining)
                .map_err(provider_fallback)
        }) {
            Ok(scan) => scan,
            Err(reason) => return PullRequestRead::Unavailable(reason),
        };
        truncated |= scan.truncated || scan.incomplete || !scan.parent_resolved;
        pull_requests.extend(scan.pull_requests);
    }
    pull_requests.sort_by_cached_key(identity);
    pull_requests.dedup_by(|left, right| identity(left) == identity(right));
    PullRequestRead::Read {
        repository,
        branch: task_branch_names(task).collect::<Vec<_>>().join(" or "),
        pull_requests,
        truncated,
    }
}

/// The pull request candidates a gate reads: the durable Task branch, the
/// branches the Task's worktree opened for the same work (even after their
/// remote branch was deleted on merge), and the remote branches holding
/// commits the Task worktree made. Base branches the worktree only checked
/// out, and branches another Task holds, are not the work this gate is about.
fn gate_candidates(
    task: &TaskSnapshot,
    branch: &str,
    repository_root: &std::path::Path,
    runner: &GitRunner,
    remaining: &dyn Fn() -> Result<Duration, Fallback>,
) -> Result<LocalObservation, Fallback> {
    let mut names = vec![branch.as_bytes().to_vec()];
    for name in task_branch_names(task).skip(1) {
        let name = name.as_bytes().to_vec();
        if !names.contains(&name) {
            names.push(name);
        }
    }
    let branches = runner
        .observe_branch_remotes_including_missing_with_timeout(
            repository_root,
            &names,
            remaining()?,
        )
        .map_err(|error| local_fallback(map_git_error(&error)))?;
    let pushed = match &task.worktree_path {
        Some(worktree_path) => {
            let pushed = runner
                .observe_worktree_pushed_remote_refs_with_timeout(
                    repository_root,
                    worktree_path,
                    remaining()?,
                )
                .map_err(|error| local_fallback(map_git_error(&error)))?;
            // A partial list could hide another pull request.
            if pushed.truncated {
                return Err(Fallback::UnsupportedRepository);
            }
            pushed.references
        }
        None => Vec::new(),
    };
    Ok(normalize_candidate_sets(
        task,
        &worktree_branches::ObservedBranchFacts {
            branches,
            pushed,
            pushed_state: worktree_branches::PushedRefsState::Observed,
            candidate_truncated: false,
        },
    ))
}

/// The Task branch, then its associated branches, as short names.
fn task_branch_names(task: &TaskSnapshot) -> impl Iterator<Item = &str> {
    task.branch_name.as_deref().into_iter().chain(
        task.recorded_branches
            .iter()
            .filter_map(|reference| reference.strip_prefix("refs/heads/"))
            .filter(|name| !name.is_empty()),
    )
}

fn identity(summary: &PullRequestSummary) -> (String, String, String, Option<String>, String, u64) {
    (
        match summary.provider {
            GitHostProvider::Github => "github".into(),
            GitHostProvider::AzureDevOps => "azureDevOps".into(),
        },
        summary.host.to_ascii_lowercase(),
        summary.repository_owner.to_ascii_lowercase(),
        summary
            .repository_project
            .as_ref()
            .map(|project| project.to_ascii_lowercase()),
        summary.repository_name.to_ascii_lowercase(),
        summary.number,
    )
}

fn local_fallback(reason: GitHostProjectionReason) -> Fallback {
    match reason {
        GitHostProjectionReason::NoBranch => Fallback::NoTaskBranch,
        GitHostProjectionReason::Timeout => Fallback::Timeout,
        _ => Fallback::UnsupportedRepository,
    }
}

fn provider_fallback(failure: ProviderFailure) -> Fallback {
    match failure {
        ProviderFailure::ProviderUnavailable => Fallback::ProviderUnavailable,
        ProviderFailure::Unauthorized => Fallback::Unauthorized,
        ProviderFailure::Offline => Fallback::Offline,
        ProviderFailure::RateLimited => Fallback::RateLimited,
        ProviderFailure::Timeout => Fallback::Timeout,
        ProviderFailure::OutputLimit
        | ProviderFailure::MalformedResponse
        | ProviderFailure::ProviderFailure => Fallback::ProviderFailure,
    }
}

fn repository_label(candidate: &ProviderQuery) -> String {
    match candidate {
        ProviderQuery::Github(query) => format!(
            "github.com/{}/{}",
            query.repository.owner, query.repository.name
        ),
        ProviderQuery::Azure(query) => format!(
            "dev.azure.com/{}/{}/{}",
            query.repository.organization, query.repository.project, query.repository.name
        ),
    }
}

fn summary_repository(summary: &PullRequestSummary) -> String {
    match &summary.repository_project {
        Some(project) => format!(
            "{}/{}/{}/{}",
            summary.host, summary.repository_owner, project, summary.repository_name
        ),
        None => format!(
            "{}/{}/{}",
            summary.host, summary.repository_owner, summary.repository_name
        ),
    }
}

/// The check a claim at `milestone` would answer itself. Domain validation
/// already keeps a check off human gates; a named person's approval is never
/// inferred from a pull request.
fn planned_check(milestone: &PlaybookMilestone) -> Option<PlaybookDeterministicCheck> {
    (milestone.gate == PlaybookGateKind::Automatic)
        .then(|| milestone.deterministic_check.clone())
        .flatten()
}

/// Whether a newer pull request than the one the watched step recorded is
/// open on the Task's branches. Pure.
pub(crate) fn watch_decision(watch: &RestartWatch, read: &PullRequestRead) -> WatchDecision {
    // A partial read can neither prove a newer pull request nor the newest.
    let PullRequestRead::Read {
        pull_requests,
        truncated: false,
        ..
    } = read
    else {
        return WatchDecision::Unknown;
    };
    let targeted = pull_requests.iter().filter(|summary| {
        watch
            .base_branch
            .as_deref()
            .is_none_or(|base| summary.base_branch == base)
    });
    match watch.pull_request_number {
        None => targeted
            .filter(|summary| summary.state != PullRequestState::Closed)
            .map(|summary| summary.number)
            .max()
            .map_or(WatchDecision::Quiet, WatchDecision::Adopt),
        Some(recorded) => targeted
            .filter(|summary| {
                matches!(
                    summary.state,
                    PullRequestState::Open | PullRequestState::Draft
                ) && summary.number > recorded
            })
            .max_by_key(|summary| summary.number)
            .map_or(WatchDecision::Quiet, |newer| {
                WatchDecision::Restart(bounded_evidence(format!(
                    "PR #{} from {} on {} was opened after PR #{recorded}.",
                    newer.number,
                    newer.head_branch,
                    summary_repository(newer)
                )))
            }),
    }
}

fn decide_step(
    check: &PlaybookDeterministicCheck,
    read: &StepRead,
    focus: Option<u64>,
) -> DeterministicDecision {
    match read {
        StepRead::PullRequests(read) => decide_focused(check, read, focus),
        StepRead::Commits(read) => decide_commits(read),
        // A landing check is decided from Core's landings, never a read.
        StepRead::Landings => DeterministicDecision::Fallback(Fallback::ProviderFailure),
    }
}

fn landing_check(check: Option<&PlaybookDeterministicCheck>) -> bool {
    check.is_some_and(|check| check.kind == PlaybookDeterministicCheckKind::ChangeReachedBranch)
}

/// A commit check passes on the first commit of the Task branch's own. Pure.
pub(crate) fn decide_commits(read: &CommitRead) -> DeterministicDecision {
    match read {
        CommitRead::Unavailable(reason) => DeterministicDecision::Fallback(*reason),
        CommitRead::Read {
            branch,
            base,
            count: 0,
        } => DeterministicDecision::Waiting(bounded_evidence(format!(
            "{branch} has no commits of its own since {base}."
        ))),
        CommitRead::Read {
            branch,
            base,
            count,
        } => {
            let commits = if *count == 1 { "commit" } else { "commits" };
            DeterministicDecision::Passed(bounded_evidence(format!(
                "{branch} has {count} {commits} of its own since {base}."
            )))
        }
    }
}

/// Decides one deterministic pull request check from one fresh read. Pure, so
/// the whole decision table is testable without a Git host.
///
/// "Exactly one" is literal: more than one pull request that could satisfy the
/// check is never narrowed to one without explicit policy.
#[cfg(test)]
pub(crate) fn decide(
    check: &PlaybookDeterministicCheck,
    read: &PullRequestRead,
) -> DeterministicDecision {
    decide_focused(check, read, None)
}

/// `focus` is the pull request an earlier restart step recorded. When the
/// read still holds it, the check answers about it alone, so an older merged
/// pull request never makes the answer ambiguous.
pub(crate) fn decide_focused(
    check: &PlaybookDeterministicCheck,
    read: &PullRequestRead,
    focus: Option<u64>,
) -> DeterministicDecision {
    let (repository, branch, pull_requests, truncated) = match read {
        PullRequestRead::Unavailable(reason) => return DeterministicDecision::Fallback(*reason),
        PullRequestRead::Read {
            repository,
            branch,
            pull_requests,
            truncated,
        } => (repository, branch, pull_requests, *truncated),
    };
    let targeted = pull_requests
        .iter()
        .filter(|summary| {
            check
                .base_branch
                .as_deref()
                .is_none_or(|base| summary.base_branch == base)
        })
        .collect::<Vec<_>>();
    let targeted = match focus {
        Some(number) if targeted.iter().any(|summary| summary.number == number) => targeted
            .into_iter()
            .filter(|summary| summary.number == number)
            .collect(),
        _ => targeted,
    };
    let in_state = |state: PullRequestState| {
        targeted
            .iter()
            .copied()
            .filter(|summary| summary.state == state)
            .collect::<Vec<_>>()
    };
    let wanted = match check.kind {
        PlaybookDeterministicCheckKind::PullRequestOpen
        | PlaybookDeterministicCheckKind::PullRequestChecksPassing => PullRequestState::Open,
        PlaybookDeterministicCheckKind::PullRequestMerged => PullRequestState::Merged,
        // Never planned as a pull request read.
        PlaybookDeterministicCheckKind::BranchCommitted => {
            return DeterministicDecision::Fallback(Fallback::CommitsUnavailable);
        }
        // Decided from Core's landings, never from a pull request read.
        PlaybookDeterministicCheckKind::ChangeReachedBranch => {
            return DeterministicDecision::Fallback(Fallback::ProviderFailure);
        }
    };
    let matching = in_state(wanted);
    if matching.len() > 1 {
        return DeterministicDecision::Fallback(Fallback::MultipleMatches);
    }
    // An earlier merged pull request is history once a newer one from the
    // same branch is open: the step is about the newer work.
    if wanted == PullRequestState::Merged
        && let [merged] = matching[..]
        && let Some(newer) = targeted
            .iter()
            .filter(|summary| {
                matches!(
                    summary.state,
                    PullRequestState::Open | PullRequestState::Draft
                ) && summary.number > merged.number
            })
            .max_by_key(|summary| summary.number)
    {
        return DeterministicDecision::Waiting(bounded_evidence(format!(
            "PR #{} from {} on {} is {}{} and not merged yet; PR #{} merged earlier.",
            newer.number,
            newer.head_branch,
            summary_repository(newer),
            if newer.state == PullRequestState::Draft {
                "a draft"
            } else {
                "open"
            },
            check
                .base_branch
                .as_deref()
                .map(|base| format!(" targeting {base}"))
                .unwrap_or_default(),
            merged.number,
        )));
    }
    // A partial read cannot prove that this is the only match, or that there
    // is none.
    if truncated {
        return DeterministicDecision::Fallback(Fallback::ProviderFailure);
    }
    let target = check
        .base_branch
        .as_deref()
        .map(|base| format!(" targeting {base}"))
        .unwrap_or_default();
    let Some(found) = matching.first() else {
        // A merged pull request was opened first. Its CI is no longer read,
        // so a checks step leaves that question to the Routine.
        if wanted == PullRequestState::Open
            && let [merged] = in_state(PullRequestState::Merged)[..]
        {
            return match check.kind {
                PlaybookDeterministicCheckKind::PullRequestOpen => {
                    DeterministicDecision::Passed(bounded_evidence(format!(
                        "PR #{} from {} on {} was opened and has merged into {}.",
                        merged.number,
                        merged.head_branch,
                        summary_repository(merged),
                        merged.base_branch
                    )))
                }
                _ => DeterministicDecision::Fallback(Fallback::ChecksUnsupported),
            };
        }
        let drafts = in_state(PullRequestState::Draft);
        let open = in_state(PullRequestState::Open);
        let merged_check = check.kind == PlaybookDeterministicCheckKind::PullRequestMerged;
        let evidence = if merged_check && open.len() == 1 {
            format!(
                "PR #{} from {} on {} is open{target} and not merged yet.",
                open[0].number,
                open[0].head_branch,
                summary_repository(open[0])
            )
        } else if drafts.len() == 1 {
            format!(
                "PR #{} from {} on {} is still a draft{target}.",
                drafts[0].number,
                drafts[0].head_branch,
                summary_repository(drafts[0])
            )
        } else if merged_check {
            format!("No merged pull request from {branch}{target} on {repository}.")
        } else {
            format!("No open pull request from {branch}{target} on {repository}.")
        };
        return DeterministicDecision::Waiting(bounded_evidence(evidence));
    };
    let described = format!(
        "PR #{} {} on {} targeting {}",
        found.number,
        match wanted {
            PullRequestState::Merged => "merged",
            _ => "open",
        },
        summary_repository(found),
        found.base_branch
    );
    match check.kind {
        PlaybookDeterministicCheckKind::PullRequestOpen
        | PlaybookDeterministicCheckKind::PullRequestMerged => {
            DeterministicDecision::Passed(bounded_evidence(format!("{described}.")))
        }
        PlaybookDeterministicCheckKind::BranchCommitted => {
            DeterministicDecision::Fallback(Fallback::CommitsUnavailable)
        }
        PlaybookDeterministicCheckKind::ChangeReachedBranch => {
            DeterministicDecision::Fallback(Fallback::ProviderFailure)
        }
        PlaybookDeterministicCheckKind::PullRequestChecksPassing => match found.checks {
            CheckState::Passing => DeterministicDecision::Passed(bounded_evidence(format!(
                "{described}, checks passing."
            ))),
            CheckState::Failing => {
                DeterministicDecision::No(bounded_evidence(format!("{described}, checks failing.")))
            }
            CheckState::Pending => DeterministicDecision::Waiting(bounded_evidence(format!(
                "{described}, checks pending."
            ))),
            CheckState::NotReported | CheckState::Unsupported | CheckState::Unknown => {
                DeterministicDecision::Fallback(Fallback::ChecksUnsupported)
            }
        },
    }
}

/// Evidence is one short factual sentence within the stored bound. Branch and
/// repository names are the only variable parts, so truncation stays on a
/// character boundary and never splits a multi-byte name.
fn bounded_evidence(mut evidence: String) -> String {
    if evidence.len() > PLAYBOOK_EVIDENCE_MAX_BYTES {
        let mut end = PLAYBOOK_EVIDENCE_MAX_BYTES - '…'.len_utf8();
        while !evidence.is_char_boundary(end) {
            end -= 1;
        }
        evidence.truncate(end);
        evidence.push('…');
    }
    evidence
}

mod change_reached;
#[cfg(test)]
mod tests;
