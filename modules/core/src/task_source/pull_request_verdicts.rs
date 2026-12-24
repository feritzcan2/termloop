//! Publishing a pull-request Task's Playbook verdicts back to its pull request.
//!
//! A pull-request source with `publish_verdicts` on writes, for every Task it
//! imported, one commit status per Playbook step and one comment that is
//! updated in place. It is never a pull-request review: an automated verdict
//! must never be what satisfies a "requires approving review" rule.
//!
//! The writes never touch a verdict or the Playbook. A pass is planned under
//! the core lock from current state and the durable record of what was last
//! published, executed outside it, and applied by recording only what the
//! host confirmed. A verdict that changed meanwhile is simply published on
//! the next pass. A failed write is retried on a later pass with a backoff
//! and stops after a bound until what it would publish changes; its typed
//! failure shows on the source's view.
//!
//! Which commit a status goes on:
//! - an evaluator agent's verdict: the head it reviewed. Once the head moves,
//!   the verdict is released (`head_commit.rs`) and no longer records a
//!   head; an agent verdict without one is published `pending` on the
//!   current head, so a new head never inherits a pass;
//! - every other verdict: the Task's current known head;
//! - the step the Task stands at, not yet answered: `pending` on the head;
//! - a step whose status was published on the current head and that has no
//!   verdict any more (the Task was sent back): `pending` on the head;
//! - a Task that walks through a step's exits shows them as `exits.rs` says.
//!
//! No known full commit id means no status for that step.
//!
//! Who writes is decided once per Task and pass (`write_actor`): the server's
//! GitHub App where it is installed, else the personal login. A comment can
//! only be edited by its author, so an identity that finds none of its own
//! writes a new one when the comment next changes and keeps that one current;
//! the other identity's comment stays as it was. The record remembers both,
//! so switching back edits the old comment instead of adding a third.

mod attribution;
mod exits;

use std::collections::HashMap;

use attribution::agent_description;

use sha2::{Digest, Sha256};
use termloop_domain::{
    IssueLink, IssueLinkProvider, PlaybookPosition, PlaybookStepEvaluator, PlaybookStepVerdict,
    PublishedVerdictState, PublishedVerdictStatus, PullRequestVerdictPublication, TaskRecord,
    TaskSourceConfiguration, TaskSourceProvider, VerdictCommentAuthor,
    github_pull_request_repository, valid_commit_oid,
};
use termloop_providers::{
    CommitStatusState, CommitStatusWrite, GitHubActor, GitHubClient, GitHubRepository,
    GitHubWriteFailure, ProviderFailure, VerdictCommentEvaluator, VerdictCommentStep,
    VerdictCommentVerdict, plain_status_description, render_verdict_comment,
    verdict_status_context,
};

use crate::companion_integrations::playbook_runtime::LineProgress;
use crate::{CoreError, CoreRuntime, store_error};

/// Most host writes one pass sends, across every source and Task.
pub const VERDICT_PUBLICATION_WRITES_PER_PASS_MAX: usize = 16;
/// Consecutive failures of the same publication before it is not retried
/// until what it would publish changes.
pub const VERDICT_PUBLICATION_ATTEMPTS_MAX: u32 = 6;
const RETRY_BASE_MS: u64 = 60_000;
const RETRY_RATE_LIMITED_MS: u64 = 15 * 60_000;
const RETRY_MAX_MS: u64 = 30 * 60_000;

/// Why a publication was not completed, as a client sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerdictPublicationFailure {
    /// The account can read but not write statuses or comments.
    PermissionDenied,
    CredentialsInvalid,
    RateLimited,
    ProviderUnavailable,
    /// The pull request or repository is not visible to the account.
    NotFound,
    Rejected,
    MalformedResponse,
}

pub fn verdict_publication_failure_wire(failure: VerdictPublicationFailure) -> &'static str {
    match failure {
        VerdictPublicationFailure::PermissionDenied => "permissionDenied",
        VerdictPublicationFailure::CredentialsInvalid => "credentialsInvalid",
        VerdictPublicationFailure::RateLimited => "rateLimited",
        VerdictPublicationFailure::ProviderUnavailable => "providerUnavailable",
        VerdictPublicationFailure::NotFound => "notFound",
        VerdictPublicationFailure::Rejected => "rejected",
        VerdictPublicationFailure::MalformedResponse => "malformedResponse",
    }
}

pub(super) fn publication_failure(failure: GitHubWriteFailure) -> VerdictPublicationFailure {
    match failure {
        GitHubWriteFailure::PermissionDenied => VerdictPublicationFailure::PermissionDenied,
        GitHubWriteFailure::NotFound => VerdictPublicationFailure::NotFound,
        GitHubWriteFailure::Rejected | GitHubWriteFailure::InvalidRequest => {
            VerdictPublicationFailure::Rejected
        }
        GitHubWriteFailure::Provider(ProviderFailure::Unauthorized) => {
            VerdictPublicationFailure::CredentialsInvalid
        }
        GitHubWriteFailure::Provider(ProviderFailure::RateLimited) => {
            VerdictPublicationFailure::RateLimited
        }
        GitHubWriteFailure::Provider(
            ProviderFailure::MalformedResponse | ProviderFailure::OutputLimit,
        ) => VerdictPublicationFailure::MalformedResponse,
        GitHubWriteFailure::Provider(_) => VerdictPublicationFailure::ProviderUnavailable,
    }
}

/// A failure that every later write of the same pass would meet too.
fn stops_the_pass(failure: VerdictPublicationFailure) -> bool {
    matches!(
        failure,
        VerdictPublicationFailure::RateLimited
            | VerdictPublicationFailure::CredentialsInvalid
            | VerdictPublicationFailure::ProviderUnavailable
    )
}

/// The host writes a pass needs. `GitHubClient` is the real one; tests use
/// a fake.
pub trait PullRequestVerdictHost {
    /// Who the writes to `repository` are made as. Each write names it: one
    /// that is the App's never falls back to a person.
    fn write_actor(&self, repository: &GitHubRepository)
    -> Result<GitHubActor, GitHubWriteFailure>;
    fn set_commit_status(
        &self,
        actor: GitHubActor,
        repository: &GitHubRepository,
        commit_oid: &str,
        status: &CommitStatusWrite,
    ) -> Result<(), GitHubWriteFailure>;
    fn create_pull_request_comment(
        &self,
        actor: GitHubActor,
        repository: &GitHubRepository,
        number: u64,
        body: &str,
    ) -> Result<u64, GitHubWriteFailure>;
    fn update_pull_request_comment(
        &self,
        actor: GitHubActor,
        repository: &GitHubRepository,
        comment_id: u64,
        body: &str,
    ) -> Result<(), GitHubWriteFailure>;
}

impl PullRequestVerdictHost for GitHubClient {
    fn write_actor(
        &self,
        repository: &GitHubRepository,
    ) -> Result<GitHubActor, GitHubWriteFailure> {
        GitHubClient::write_actor(self, repository)
    }

    fn set_commit_status(
        &self,
        actor: GitHubActor,
        repository: &GitHubRepository,
        commit_oid: &str,
        status: &CommitStatusWrite,
    ) -> Result<(), GitHubWriteFailure> {
        GitHubClient::set_commit_status(self, actor, repository, commit_oid, status)
    }

    fn create_pull_request_comment(
        &self,
        actor: GitHubActor,
        repository: &GitHubRepository,
        number: u64,
        body: &str,
    ) -> Result<u64, GitHubWriteFailure> {
        GitHubClient::create_pull_request_comment(self, actor, repository, number, body)
    }

    fn update_pull_request_comment(
        &self,
        actor: GitHubActor,
        repository: &GitHubRepository,
        comment_id: u64,
        body: &str,
    ) -> Result<(), GitHubWriteFailure> {
        GitHubClient::update_pull_request_comment(self, actor, repository, comment_id, body)
    }
}

/// Per-Task retry state. In memory: a restart retries once more, which the
/// durable record keeps idempotent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct VerdictPublicationRuntime {
    source_id: String,
    in_flight: bool,
    failure: Option<VerdictPublicationFailure>,
    failed_attempts: u32,
    /// What the failing publication would have published.
    failed_digest: Option<String>,
    next_attempt_at_epoch_ms: Option<u64>,
    last_published_at_epoch_ms: Option<u64>,
}

/// A source's publication health, for its view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerdictPublicationView {
    pub failure: Option<VerdictPublicationFailure>,
    pub failed_task_count: usize,
    pub retry_after_epoch_ms: Option<u64>,
    pub last_published_at_epoch_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PlannedStatus {
    published: PublishedVerdictStatus,
    write: CommitStatusWrite,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PlannedComment {
    /// The comments on record, by who can edit them.
    record: PullRequestVerdictPublication,
    body: String,
    digest: String,
}

/// The writes one Task needs, computed under the lock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerdictPublicationPlan {
    task_id: String,
    source_id: String,
    repository: GitHubRepository,
    number: u64,
    statuses: Vec<PlannedStatus>,
    comment: Option<PlannedComment>,
    /// Identity of everything this Task should show, to recognise a retry
    /// of the same failing publication.
    desired_digest: String,
}

/// One pass of planned writes, executed outside the core lock.
#[derive(Clone)]
pub struct VerdictPublicationPass {
    plans: Vec<VerdictPublicationPlan>,
    github: Option<GitHubClient>,
}

impl std::fmt::Debug for VerdictPublicationPass {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("VerdictPublicationPass")
            .field("plans", &self.plans.len())
            .field("github", &self.github.is_some())
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WrittenComment {
    comment_id: u64,
    author: VerdictCommentAuthor,
    digest: String,
}

/// What the host confirmed for one plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerdictPublicationOutcome {
    task_id: String,
    source_id: String,
    desired_digest: String,
    statuses: Vec<PublishedVerdictStatus>,
    comment: Option<WrittenComment>,
    /// This comment no longer exists; the next pass creates one.
    comment_gone: Option<u64>,
    failure: Option<VerdictPublicationFailure>,
    /// Not attempted because an earlier write of the pass stopped it.
    skipped: bool,
}

impl VerdictPublicationPass {
    pub fn is_empty(&self) -> bool {
        self.plans.is_empty()
    }

    /// Outcomes for a pass whose execution never reported back: nothing is
    /// recorded or counted as a failure, and every Task is planned again.
    pub fn abandoned(&self) -> Vec<VerdictPublicationOutcome> {
        self.plans
            .iter()
            .map(|plan| VerdictPublicationOutcome {
                skipped: true,
                ..failed(plan, VerdictPublicationFailure::ProviderUnavailable, vec![])
            })
            .collect()
    }

    pub fn write_count(&self) -> usize {
        self.plans
            .iter()
            .map(|plan| plan.statuses.len() + usize::from(plan.comment.is_some()))
            .sum()
    }

    /// Blocking: runs `gh`. Never call under the core lock.
    pub fn execute(&self) -> Vec<VerdictPublicationOutcome> {
        match &self.github {
            Some(github) => self.execute_with(github),
            None => self
                .plans
                .iter()
                .map(|plan| {
                    failed(
                        plan,
                        VerdictPublicationFailure::ProviderUnavailable,
                        Vec::new(),
                    )
                })
                .collect(),
        }
    }

    pub fn execute_with(
        &self,
        host: &dyn PullRequestVerdictHost,
    ) -> Vec<VerdictPublicationOutcome> {
        let mut outcomes = Vec::with_capacity(self.plans.len());
        let mut stopped = false;
        for plan in &self.plans {
            if stopped {
                outcomes.push(VerdictPublicationOutcome {
                    skipped: true,
                    ..failed(plan, VerdictPublicationFailure::ProviderUnavailable, vec![])
                });
                continue;
            }
            let outcome = execute_plan(host, plan);
            stopped = outcome.failure.is_some_and(stops_the_pass);
            outcomes.push(outcome);
        }
        outcomes
    }
}

fn failed(
    plan: &VerdictPublicationPlan,
    failure: VerdictPublicationFailure,
    statuses: Vec<PublishedVerdictStatus>,
) -> VerdictPublicationOutcome {
    VerdictPublicationOutcome {
        task_id: plan.task_id.clone(),
        source_id: plan.source_id.clone(),
        desired_digest: plan.desired_digest.clone(),
        statuses,
        comment: None,
        comment_gone: None,
        failure: Some(failure),
        skipped: false,
    }
}

fn execute_plan(
    host: &dyn PullRequestVerdictHost,
    plan: &VerdictPublicationPlan,
) -> VerdictPublicationOutcome {
    let actor = match host.write_actor(&plan.repository) {
        Ok(actor) => actor,
        Err(failure) => return failed(plan, publication_failure(failure), Vec::new()),
    };
    let mut written = Vec::with_capacity(plan.statuses.len());
    for status in &plan.statuses {
        if let Err(failure) = host.set_commit_status(
            actor,
            &plan.repository,
            &status.published.commit_oid,
            &status.write,
        ) {
            return failed(plan, publication_failure(failure), written);
        }
        written.push(status.published.clone());
    }
    let mut outcome = VerdictPublicationOutcome {
        statuses: written,
        failure: None,
        ..failed(plan, VerdictPublicationFailure::ProviderUnavailable, vec![])
    };
    let Some(comment) = &plan.comment else {
        return outcome;
    };
    let author = match actor {
        GitHubActor::Personal => VerdictCommentAuthor::Personal,
        GitHubActor::App(app_id) => VerdictCommentAuthor::App(app_id),
        GitHubActor::Token(account_id) => VerdictCommentAuthor::Account(account_id),
    };
    let own_comment = comment.record.comment_of(author);
    let result = match own_comment {
        Some(comment_id) => host
            .update_pull_request_comment(actor, &plan.repository, comment_id, &comment.body)
            .map(|()| comment_id),
        None => {
            host.create_pull_request_comment(actor, &plan.repository, plan.number, &comment.body)
        }
    };
    match result {
        Ok(comment_id) => {
            outcome.comment = Some(WrittenComment {
                comment_id,
                author,
                digest: comment.digest.clone(),
            });
        }
        // Someone deleted the comment: forget it, so the next pass creates
        // one. That is a retry, not a failure.
        Err(GitHubWriteFailure::NotFound) if own_comment.is_some() => {
            outcome.comment_gone = own_comment;
        }
        Err(failure) => outcome.failure = Some(publication_failure(failure)),
    }
    outcome
}

/// One step of what a Task should show.
struct DesiredStep {
    milestone_id: String,
    status: Option<(PublishedVerdictState, String, String)>,
    /// `None` for a step the comment does not list.
    comment: Option<VerdictCommentStep>,
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

fn published_state(verdict: PlaybookStepVerdict) -> PublishedVerdictState {
    match verdict {
        PlaybookStepVerdict::Passed => PublishedVerdictState::Success,
        PlaybookStepVerdict::Blocked => PublishedVerdictState::Failure,
        PlaybookStepVerdict::Waiting => PublishedVerdictState::Pending,
    }
}

fn status_state(state: PublishedVerdictState) -> CommitStatusState {
    match state {
        PublishedVerdictState::Pending => CommitStatusState::Pending,
        PublishedVerdictState::Success => CommitStatusState::Success,
        PublishedVerdictState::Failure => CommitStatusState::Failure,
    }
}

fn comment_verdict(verdict: PlaybookStepVerdict) -> VerdictCommentVerdict {
    match verdict {
        PlaybookStepVerdict::Passed => VerdictCommentVerdict::Passed,
        PlaybookStepVerdict::Blocked => VerdictCommentVerdict::Blocked,
        PlaybookStepVerdict::Waiting => VerdictCommentVerdict::Waiting,
    }
}

fn comment_evaluator(evaluator: PlaybookStepEvaluator) -> VerdictCommentEvaluator {
    match evaluator {
        PlaybookStepEvaluator::Routine => VerdictCommentEvaluator::Agent,
        PlaybookStepEvaluator::Deterministic => VerdictCommentEvaluator::Check,
        PlaybookStepEvaluator::Agent => VerdictCommentEvaluator::TaskAgent,
        PlaybookStepEvaluator::User => VerdictCommentEvaluator::Person,
    }
}

/// `(owner/name, number)` of a pull-request link whose URL, external id, and
/// source all agree.
pub(crate) fn link_pull_request(link: &IssueLink) -> Option<(GitHubRepository, u64)> {
    let url = link.url.as_deref()?;
    let repository = GitHubRepository::from_slug(github_pull_request_repository(url)?)?;
    let external_id = link.external_id.as_deref()?;
    let number = external_id
        .bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| external_id.parse::<u64>().ok())??;
    (number > 0 && url.ends_with(&format!("/pull/{number}"))).then_some((repository, number))
}

pub(super) fn retry_delay_ms(failure: VerdictPublicationFailure, attempts: u32) -> u64 {
    let base = RETRY_BASE_MS.saturating_mul(1 << attempts.saturating_sub(1).min(10));
    let base = if failure == VerdictPublicationFailure::RateLimited {
        base.max(RETRY_RATE_LIMITED_MS)
    } else {
        base
    };
    base.min(RETRY_MAX_MS)
}

impl CoreRuntime {
    /// Plans the next pass. Marks each planned Task in flight, so passes
    /// never overlap on a Task. With no publishing source the pass is empty
    /// and nothing changes.
    pub fn prepare_verdict_publication_pass(
        &mut self,
        now_epoch_ms: u64,
    ) -> VerdictPublicationPass {
        let task_ids = self
            .store
            .tasks()
            .iter()
            .map(|task| task.id.as_str())
            .collect::<std::collections::HashSet<_>>();
        self.task_source_runtime
            .verdict_publications
            .retain(|task_id, _| task_ids.contains(task_id.as_str()));
        let sources = self
            .store
            .task_source_configurations()
            .iter()
            .filter(|source| {
                source.provider == TaskSourceProvider::GithubPullRequests
                    && source.enabled
                    && source.publish_verdicts
                    && self.project_exists(&source.project_id)
            })
            .cloned()
            .collect::<Vec<_>>();
        let mut budget = VERDICT_PUBLICATION_WRITES_PER_PASS_MAX;
        let mut plans = Vec::new();
        'sources: for source in &sources {
            let links = self
                .store
                .issue_links()
                .iter()
                .filter(|link| {
                    link.provider == IssueLinkProvider::PullRequest
                        && link.source_id.as_deref() == Some(source.id.as_str())
                })
                .cloned()
                .collect::<Vec<_>>();
            for link in links {
                if budget == 0 {
                    break 'sources;
                }
                let Some(mut plan) = self.verdict_publication_plan(source, &link, now_epoch_ms)
                else {
                    continue;
                };
                plan.statuses.truncate(budget);
                budget -= plan.statuses.len();
                if budget == 0 {
                    plan.comment = None;
                } else if plan.comment.is_some() {
                    budget -= 1;
                }
                if plan.statuses.is_empty() && plan.comment.is_none() {
                    continue;
                }
                let runtime = self
                    .task_source_runtime
                    .verdict_publications
                    .entry(plan.task_id.clone())
                    .or_default();
                runtime.source_id = plan.source_id.clone();
                runtime.in_flight = true;
                plans.push(plan);
            }
        }
        VerdictPublicationPass {
            plans,
            github: self.github_client.clone(),
        }
    }

    /// Whether anything may be published about this change: not while its
    /// developer is off, and nothing late about a pull request that was over
    /// before they were turned on.
    fn verdicts_are_due(&self, task: &TaskRecord) -> bool {
        match self.task_on_since(task) {
            None => false,
            Some(0) => true,
            Some(since) => {
                !self.pull_request_is_over(&task.id)
                    || self.store.playbook_step_progress().iter().any(|answer| {
                        answer.task_id == task.id && answer.decided_at_epoch_ms > since
                    })
            }
        }
    }

    fn verdict_publication_plan(
        &self,
        source: &TaskSourceConfiguration,
        link: &IssueLink,
        now_epoch_ms: u64,
    ) -> Option<VerdictPublicationPlan> {
        let task = self
            .store
            .tasks()
            .iter()
            .find(|task| task.id == link.task_id && task.project_id == source.project_id)?;
        if task.archived_at_epoch_ms.is_some() {
            return None;
        }
        let runtime = self.task_source_runtime.verdict_publications.get(&task.id);
        if runtime.is_some_and(|runtime| {
            runtime.in_flight
                || runtime
                    .next_attempt_at_epoch_ms
                    .is_some_and(|next| next > now_epoch_ms)
        }) {
            return None;
        }
        if !self.verdicts_are_due(task) {
            return None;
        }
        // The repository must be the one this source currently observes.
        let external_id = link.external_id.as_deref()?;
        if !self.link_matches_source(source, link, external_id) {
            return None;
        }
        let (repository, number) = link_pull_request(link)?;
        let desired = self.desired_verdict_steps(&task.id, &task.project_id, link)?;
        let comment_body = render_verdict_comment(
            &desired
                .iter()
                .filter_map(|step| step.comment.clone())
                .collect::<Vec<_>>(),
        );
        let comment_digest = sha256_hex(comment_body.as_bytes());
        let mut identity = comment_digest.clone();
        for step in &desired {
            if let Some((state, commit, _)) = &step.status {
                identity.push_str(&format!("|{}:{commit}:{state:?}", step.milestone_id));
            }
        }
        let desired_digest = sha256_hex(identity.as_bytes());
        if runtime.is_some_and(|runtime| {
            runtime.failed_attempts >= VERDICT_PUBLICATION_ATTEMPTS_MAX
                && runtime.failed_digest.as_deref() == Some(desired_digest.as_str())
        }) {
            return None;
        }
        let record = self
            .store
            .pull_request_verdict_publication(&task.id)
            .cloned()
            .unwrap_or_else(|| PullRequestVerdictPublication::new(task.id.clone()));
        let statuses = desired
            .iter()
            .filter_map(|step| {
                let (state, commit, description) = step.status.clone()?;
                let published = PublishedVerdictStatus {
                    milestone_id: step.milestone_id.clone(),
                    commit_oid: commit,
                    state,
                };
                if record.status(&step.milestone_id) == Some(&published) {
                    return None;
                }
                Some(PlannedStatus {
                    write: CommitStatusWrite {
                        context: verdict_status_context(&step.milestone_id)?,
                        state: status_state(state),
                        description: plain_status_description(&description),
                    },
                    published,
                })
            })
            .collect::<Vec<_>>();
        let comment = (record.comment_id.is_none()
            || record.comment_digest.as_deref() != Some(comment_digest.as_str()))
        .then_some(PlannedComment {
            record: record.clone(),
            body: comment_body,
            digest: comment_digest,
        });
        if statuses.is_empty() && comment.is_none() {
            return None;
        }
        Some(VerdictPublicationPlan {
            task_id: task.id.clone(),
            source_id: source.id.clone(),
            repository,
            number,
            statuses,
            comment,
            desired_digest,
        })
    }

    /// What every step of the Task's Playbook should show now. `None` when
    /// the Project has no Playbook to walk.
    fn desired_verdict_steps(
        &self,
        task_id: &str,
        project_id: &str,
        link: &IssueLink,
    ) -> Option<Vec<DesiredStep>> {
        let playbook = self.store.playbook_for_project(project_id)?;
        if playbook.milestones.is_empty() {
            return None;
        }
        let standings = self.task_line_standings(task_id);
        let answers = &standings.first()?.answers;
        let stands_at = |index| {
            standings.iter().any(|standing| {
                standing.progress == LineProgress::Started
                    && standing.position == PlaybookPosition::At(index)
            })
        };
        let current_head = link
            .head_oid
            .as_deref()
            .filter(|oid| valid_commit_oid(oid))
            .map(str::to_owned);
        let record = self.store.pull_request_verdict_publication(task_id);
        let mut steps = Vec::with_capacity(playbook.milestones.len());
        for (index, milestone) in playbook.milestones.iter().enumerate() {
            let answer = answers.iter().find(|answer| {
                answer.milestone_id == milestone.id && answer.routine_id == milestone.routine_id
            });
            let fix = self.published_fix(task_id, &milestone.id, current_head.as_deref());
            let step = match answer {
                Some(answer) => {
                    let team_agent = (answer.evaluator == PlaybookStepEvaluator::Routine)
                        .then(|| self.deciding_team_agent_name(milestone))
                        .flatten();
                    let bound = answer
                        .reviewed_head_oid
                        .as_deref()
                        .filter(|oid| valid_commit_oid(oid))
                        .map(str::to_owned);
                    let (status, comment_commit) = match answer.evaluator {
                        // An agent's verdict holds for the head it reviewed.
                        PlaybookStepEvaluator::Routine => match bound {
                            Some(reviewed) => (
                                Some((
                                    published_state(answer.verdict),
                                    reviewed.clone(),
                                    agent_description(answer.verdict, team_agent.as_deref()),
                                )),
                                Some(reviewed),
                            ),
                            // Released, or given for an unknown head: never
                            // a pass for whatever the head is now.
                            None => (
                                current_head.clone().map(|head| {
                                    (
                                        PublishedVerdictState::Pending,
                                        head,
                                        "Waiting to be checked for this commit".to_owned(),
                                    )
                                }),
                                None,
                            ),
                        },
                        _ => (
                            current_head.clone().map(|head| {
                                (
                                    published_state(answer.verdict),
                                    head,
                                    description(answer.verdict).to_owned(),
                                )
                            }),
                            current_head.clone(),
                        ),
                    };
                    DesiredStep {
                        milestone_id: milestone.id.clone(),
                        status,
                        comment: Some(VerdictCommentStep {
                            title: milestone.title.clone(),
                            verdict: comment_verdict(answer.verdict),
                            evaluator: Some(match team_agent {
                                Some(name) => VerdictCommentEvaluator::TeamAgent(name),
                                None => comment_evaluator(answer.evaluator),
                            }),
                            commit_oid: comment_commit,
                            evidence: answer.evidence.clone(),
                            fix,
                        }),
                    }
                }
                None if stands_at(index) => DesiredStep {
                    milestone_id: milestone.id.clone(),
                    status: current_head.clone().map(|head| {
                        (
                            PublishedVerdictState::Pending,
                            head,
                            "Not checked yet".to_owned(),
                        )
                    }),
                    comment: Some(VerdictCommentStep {
                        title: milestone.title.clone(),
                        verdict: VerdictCommentVerdict::NotCheckedYet,
                        evaluator: None,
                        commit_oid: current_head.clone(),
                        evidence: String::new(),
                        fix,
                    }),
                },
                None => {
                    // Not reached. A status this step showed on the current
                    // head no longer holds once the Task was sent back.
                    let stale = record
                        .and_then(|record| record.status(&milestone.id))
                        .filter(|published| {
                            Some(&published.commit_oid) == current_head.as_ref()
                                && published.state != PublishedVerdictState::Pending
                        });
                    if let Some(published) = stale {
                        steps.push(DesiredStep {
                            milestone_id: milestone.id.clone(),
                            status: Some((
                                PublishedVerdictState::Pending,
                                published.commit_oid.clone(),
                                "Not reached yet".to_owned(),
                            )),
                            comment: None,
                        });
                    }
                    continue;
                }
            };
            steps.push(step);
        }
        for standing in &standings {
            self.show_exits(
                playbook,
                standing,
                current_head.as_deref(),
                record,
                &mut steps,
            );
        }
        Some(steps)
    }

    /// Records what the host confirmed and schedules retries. Never changes
    /// a verdict or the Playbook. Returns whether clients should be told:
    /// durable state or a source's publication health changed.
    pub fn apply_verdict_publication_pass(
        &mut self,
        outcomes: Vec<VerdictPublicationOutcome>,
        now_epoch_ms: u64,
    ) -> Result<bool, CoreError> {
        let mut changed = false;
        let mut visible = false;
        let mut first_error = None;
        for outcome in outcomes {
            visible |= !outcome.skipped;
            let wrote = !outcome.statuses.is_empty() || outcome.comment.is_some();
            // Every in-flight mark is released even if one record fails.
            match self.record_verdict_publication(&outcome) {
                Ok(recorded) => changed |= recorded,
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
            let Some(runtime) = self
                .task_source_runtime
                .verdict_publications
                .get_mut(&outcome.task_id)
            else {
                continue;
            };
            runtime.in_flight = false;
            if outcome.skipped {
                continue;
            }
            if wrote {
                runtime.last_published_at_epoch_ms = Some(now_epoch_ms);
            }
            match outcome.failure {
                None => {
                    runtime.failure = None;
                    runtime.failed_attempts = 0;
                    runtime.failed_digest = None;
                    runtime.next_attempt_at_epoch_ms = None;
                }
                Some(failure) => {
                    if runtime.failed_digest.as_deref() != Some(outcome.desired_digest.as_str()) {
                        runtime.failed_attempts = 0;
                    }
                    runtime.failed_attempts = runtime.failed_attempts.saturating_add(1);
                    runtime.failed_digest = Some(outcome.desired_digest.clone());
                    runtime.failure = Some(failure);
                    runtime.next_attempt_at_epoch_ms = Some(
                        now_epoch_ms
                            .saturating_add(retry_delay_ms(failure, runtime.failed_attempts)),
                    );
                }
            }
        }
        if visible && !changed {
            self.next_observation_sequence()?;
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(changed || visible),
        }
    }

    fn record_verdict_publication(
        &mut self,
        outcome: &VerdictPublicationOutcome,
    ) -> Result<bool, CoreError> {
        // A Task deleted meanwhile, or one that lost its pull-request link,
        // keeps no record.
        let Some(task) = self
            .store
            .tasks()
            .iter()
            .find(|task| task.id == outcome.task_id)
        else {
            return Ok(false);
        };
        if !self.store.issue_links().iter().any(|link| {
            link.task_id == outcome.task_id && link.provider == IssueLinkProvider::PullRequest
        }) {
            return Ok(false);
        }
        let mut record = self
            .store
            .pull_request_verdict_publication(&outcome.task_id)
            .cloned()
            .unwrap_or_else(|| PullRequestVerdictPublication::new(outcome.task_id.clone()));
        let before = record.clone();
        for status in &outcome.statuses {
            record.record_status(status.clone());
        }
        if let Some(comment) = &outcome.comment {
            record.record_comment(comment.author, comment.comment_id, comment.digest.clone());
        }
        if let Some(comment_id) = outcome.comment_gone {
            record.forget_comment(comment_id);
        }
        // Steps that left the Playbook are forgotten, which also bounds the
        // record by the Playbook's own step limit.
        if let Some(playbook) = self.store.playbook_for_project(&task.project_id) {
            record.statuses.retain(|status| {
                playbook
                    .milestones
                    .iter()
                    .any(|milestone| milestone.id == status.milestone_id)
            });
        }
        if record == before {
            return Ok(false);
        }
        self.store
            .record_pull_request_verdict_publication(&self.write_authority, record)
            .map_err(store_error)?;
        Ok(true)
    }

    /// The publication health of `source`, when it publishes.
    pub(super) fn verdict_publication_view(
        &self,
        source: &TaskSourceConfiguration,
    ) -> Option<VerdictPublicationView> {
        if !source.publish_verdicts {
            return None;
        }
        let entries = self
            .task_source_runtime
            .verdict_publications
            .values()
            .filter(|runtime| runtime.source_id == source.id)
            .collect::<Vec<_>>();
        let failing = entries
            .iter()
            .filter(|runtime| runtime.failure.is_some())
            .collect::<Vec<_>>();
        Some(VerdictPublicationView {
            failure: failing
                .iter()
                .max_by_key(|runtime| runtime.next_attempt_at_epoch_ms)
                .and_then(|runtime| runtime.failure),
            failed_task_count: failing.len(),
            retry_after_epoch_ms: failing
                .iter()
                .filter(|runtime| runtime.failed_attempts < VERDICT_PUBLICATION_ATTEMPTS_MAX)
                .filter_map(|runtime| runtime.next_attempt_at_epoch_ms)
                .min(),
            last_published_at_epoch_ms: entries
                .iter()
                .filter_map(|runtime| runtime.last_published_at_epoch_ms)
                .max(),
        })
    }
}

fn description(verdict: PlaybookStepVerdict) -> &'static str {
    match verdict {
        PlaybookStepVerdict::Passed => "Passed",
        PlaybookStepVerdict::Blocked => "Blocked: needs attention",
        PlaybookStepVerdict::Waiting => "Waiting: not proven yet",
    }
}

pub(super) type VerdictPublicationRuntimes = HashMap<String, VerdictPublicationRuntime>;

#[cfg(test)]
mod tests;
