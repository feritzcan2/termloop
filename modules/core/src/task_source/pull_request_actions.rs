//! Carrying out what a Playbook step does once it is answered.
//!
//! What an agent does outside TermLoop is `runtime/outside_action.rs`; its run
//! is recorded here with every other, and so is one that opens a pull request,
//! `runtime/workflow_pull_request.rs`. A comment an admin wrote is posted on the Task's own pull
//! request by the server's GitHub App or with the access token an admin
//! stored for the repository's owner, never by the server's own login. It asks
//! for the same source, repository, and pull request that publishing verdicts
//! does. An action never touches the answer or the Task's place.
//!
//! An answer is one that takes an exit (`playbook_runtime/exits.rs`): a yes,
//! or a no that is final for its commit, so not while the step's fixer still
//! has a turn. The intent is stored in the same commit as the answer, once per
//! Task, entry into the step, head commit, and answer.
//!
//! A comment is posted at most once. Before a call that could post it the
//! stored run says so (`unconfirmed`); the call's answer takes that back. When
//! no clear answer came, or the daemon stopped in between, the comment is
//! looked for by its hidden marker first and posted only when GitHub says that
//! it is not there.

use termloop_domain::{
    IssueLink, IssueLinkProvider, PlaybookActionReason, PlaybookActionRun, PlaybookActionState,
    PlaybookMilestone, PlaybookStepAction, PlaybookStepActionKind, PlaybookStepAnswer,
    PlaybookStepEvaluator, PlaybookStepProgress, TaskSourceProvider,
    github_pull_request_repository, playbook_action_comment, valid_commit_oid,
};
use termloop_providers::{
    GitHubActor, GitHubClient, GitHubRepository, GitHubWriteFailure, ProviderFailure,
    pull_request_action_marker,
};

use super::pull_request::TaskSourcePullRequestFacts;
use super::pull_request_verdicts::{
    VERDICT_PUBLICATION_ATTEMPTS_MAX, VerdictPublicationFailure, link_pull_request,
    publication_failure, retry_delay_ms,
};
use crate::{CoreRuntime, store_error};

/// Most actions one round of the server carries out.
pub const PLAYBOOK_ACTIONS_PER_ROUND_MAX: usize = 8;
/// How long an action waits for what a person must set up.
const WAIT_MAX_MS: u64 = 24 * 60 * 60_000;
/// The pause before asking again whether the App is installed.
const APP_MISSING_RETRY_MS: u64 = 5 * 60_000;
/// Runs a client is shown for one Project, the newest.
const PROJECTED_RUNS_MAX: usize = 200;
/// Trials of one action a client is shown, the newest.
const TRIALS_PER_ACTION: usize = 5;

/// What an action needs from the host. `GitHubClient` is the real one; tests
/// use a fake.
pub trait PlaybookActionHost {
    fn write_actor(&self, repository: &GitHubRepository)
    -> Result<GitHubActor, GitHubWriteFailure>;
    fn create_comment(
        &self,
        actor: GitHubActor,
        repository: &GitHubRepository,
        number: u64,
        body: &str,
    ) -> Result<u64, GitHubWriteFailure>;
    /// The comment `actor` wrote with this marker, `None` only when it
    /// surely is not there.
    fn find_comment(
        &self,
        actor: GitHubActor,
        repository: &GitHubRepository,
        number: u64,
        marker: &str,
        since_epoch_ms: u64,
    ) -> Result<Option<u64>, GitHubWriteFailure>;
}

impl PlaybookActionHost for GitHubClient {
    fn write_actor(
        &self,
        repository: &GitHubRepository,
    ) -> Result<GitHubActor, GitHubWriteFailure> {
        GitHubClient::write_actor(self, repository)
    }

    fn create_comment(
        &self,
        actor: GitHubActor,
        repository: &GitHubRepository,
        number: u64,
        body: &str,
    ) -> Result<u64, GitHubWriteFailure> {
        self.create_pull_request_comment(actor, repository, number, body)
    }

    fn find_comment(
        &self,
        actor: GitHubActor,
        repository: &GitHubRepository,
        number: u64,
        marker: &str,
        since_epoch_ms: u64,
    ) -> Result<Option<u64>, GitHubWriteFailure> {
        self.find_pull_request_action_comment(actor, repository, number, marker, since_epoch_ms)
    }
}

/// One comment to post, planned under the core lock.
pub struct PlaybookActionPlan {
    /// The run as it was before this attempt was recorded.
    before: PlaybookActionRun,
    repository: GitHubRepository,
    number: u64,
    marker: String,
    body: String,
    github: Option<GitHubClient>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybookActionOutcome {
    Posted(u64),
    /// Nothing was sent, and nothing can be until the App is installed or an
    /// access token is stored.
    AppMissing,
    Failed {
        reason: PlaybookActionReason,
        /// The comment may be there all the same.
        may_exist: bool,
    },
}

impl PlaybookActionPlan {
    /// What to settle when the execution itself stops unexpectedly.
    pub fn abandoned(&self) -> PlaybookActionOutcome {
        PlaybookActionOutcome::Failed {
            reason: PlaybookActionReason::ProviderUnavailable,
            may_exist: true,
        }
    }

    /// Blocking: asks GitHub. Never call it under the core lock.
    pub fn execute(&self) -> PlaybookActionOutcome {
        match &self.github {
            Some(github) => self.execute_with(github),
            None => PlaybookActionOutcome::AppMissing,
        }
    }

    pub fn execute_with(&self, host: &dyn PlaybookActionHost) -> PlaybookActionOutcome {
        let failed = |failure, may_exist| PlaybookActionOutcome::Failed {
            reason: action_reason(publication_failure(failure)),
            may_exist,
        };
        let actor = match host.write_actor(&self.repository) {
            Ok(GitHubActor::Personal) => return PlaybookActionOutcome::AppMissing,
            Ok(actor) => actor,
            Err(failure) => return failed(failure, self.before.unconfirmed),
        };
        if self.before.unconfirmed {
            match host.find_comment(
                actor,
                &self.repository,
                self.number,
                &self.marker,
                self.before.created_at_epoch_ms,
            ) {
                Ok(Some(comment_id)) => return PlaybookActionOutcome::Posted(comment_id),
                Ok(None) => {}
                Err(failure) => return failed(failure, true),
            }
        }
        match host.create_comment(actor, &self.repository, self.number, &self.body) {
            Ok(comment_id) => PlaybookActionOutcome::Posted(comment_id),
            Err(failure) => failed(failure, may_have_posted(failure)),
        }
    }
}

/// Whether a failed call could have reached GitHub and been carried out.
fn may_have_posted(failure: GitHubWriteFailure) -> bool {
    match failure {
        GitHubWriteFailure::PermissionDenied
        | GitHubWriteFailure::NotFound
        | GitHubWriteFailure::Rejected
        | GitHubWriteFailure::InvalidRequest
        | GitHubWriteFailure::Provider(
            ProviderFailure::RateLimited | ProviderFailure::Unauthorized,
        ) => false,
        GitHubWriteFailure::Provider(_) => true,
    }
}

fn action_reason(failure: VerdictPublicationFailure) -> PlaybookActionReason {
    match failure {
        VerdictPublicationFailure::PermissionDenied => PlaybookActionReason::PermissionDenied,
        VerdictPublicationFailure::CredentialsInvalid => PlaybookActionReason::CredentialsInvalid,
        VerdictPublicationFailure::RateLimited => PlaybookActionReason::RateLimited,
        VerdictPublicationFailure::ProviderUnavailable => PlaybookActionReason::ProviderUnavailable,
        VerdictPublicationFailure::NotFound => PlaybookActionReason::NotFound,
        VerdictPublicationFailure::Rejected => PlaybookActionReason::Rejected,
        VerdictPublicationFailure::MalformedResponse => PlaybookActionReason::MalformedResponse,
    }
}

/// When a waiting run is tried next. Its record alone decides, so a restart
/// neither hurries nor forgets it.
pub(crate) fn due_at_epoch_ms(run: &PlaybookActionRun) -> u64 {
    let Some(last) = run.last_attempt_at_epoch_ms else {
        return 0;
    };
    last.saturating_add(match run.reason {
        Some(
            PlaybookActionReason::GithubAppNotInstalled | PlaybookActionReason::GithubNotConnected,
        ) => APP_MISSING_RETRY_MS,
        Some(PlaybookActionReason::RateLimited) => {
            retry_delay_ms(VerdictPublicationFailure::RateLimited, run.attempts)
        }
        _ => retry_delay_ms(VerdictPublicationFailure::ProviderUnavailable, run.attempts),
    })
}

/// The intent to carry out `action` for one change, before anything is known
/// of the answer it follows.
pub(crate) fn asked_run(
    project_id: &str,
    task_id: &str,
    step: &PlaybookMilestone,
    answer: PlaybookStepAnswer,
    action: &PlaybookStepAction,
    head_commit: &str,
) -> PlaybookActionRun {
    PlaybookActionRun {
        id: termloop_platform::generate_uuid_v4(),
        project_id: project_id.to_owned(),
        task_id: task_id.to_owned(),
        milestone_id: step.id.clone(),
        milestone_title: step.title.clone(),
        entry: 0,
        head_commit: head_commit.to_owned(),
        answer,
        kind: action.kind(),
        created_at_epoch_ms: 0,
        state: PlaybookActionState::Waiting,
        reason: None,
        attempts: 0,
        last_attempt_at_epoch_ms: None,
        unconfirmed: false,
        comment_id: None,
        finished_at_epoch_ms: None,
        name: match action {
            PlaybookStepAction::Comment { .. } => None,
            PlaybookStepAction::Agent(action) => Some(action.name.clone()),
            PlaybookStepAction::PullRequest(action) => Some(action.name.clone()),
        },
        message: None,
        waits: action.pull_request().is_some_and(|action| action.waits),
        work: None,
        pull_request: None,
        sent_to: None,
        opened: Vec::new(),
        answered_by_agent: false,
        note: None,
        trial: false,
    }
}

/// The run once nothing more is tried for it.
pub(crate) fn given_up(
    run: PlaybookActionRun,
    reason: PlaybookActionReason,
    now: u64,
) -> PlaybookActionRun {
    PlaybookActionRun {
        state: PlaybookActionState::Failed,
        reason: Some(if run.unconfirmed {
            PlaybookActionReason::OutcomeUnknown
        } else {
            reason
        }),
        finished_at_epoch_ms: Some(now),
        ..run
    }
}

/// The run after its developer was turned off before anything started for it.
/// A change that would have waited for its pull request does not.
pub(crate) fn dropped(run: PlaybookActionRun, now: u64) -> PlaybookActionRun {
    if run.kind == PlaybookStepActionKind::PullRequest {
        PlaybookActionRun {
            state: PlaybookActionState::Done,
            reason: Some(PlaybookActionReason::NoLongerNeeded),
            unconfirmed: false,
            finished_at_epoch_ms: Some(now),
            ..run
        }
    } else {
        given_up(run, PlaybookActionReason::NoLongerNeeded, now)
    }
}

/// The run while it waits for something a person must set up.
pub(crate) fn waiting_for(
    run: PlaybookActionRun,
    reason: PlaybookActionReason,
    now: u64,
) -> PlaybookActionRun {
    if now.saturating_sub(run.created_at_epoch_ms) >= WAIT_MAX_MS {
        return given_up(run, reason, now);
    }
    PlaybookActionRun {
        reason: Some(reason),
        ..run
    }
}

/// Tickets an agent is told at most, and the letters one may have: more would
/// be room for words.
const TICKETS_MAX: usize = 5;
const TICKET_LETTERS_MAX: usize = 10;

/// The tickets that names somebody chose mention, in their strict form only.
pub(crate) fn outside_action_tickets(names: &[&str]) -> Vec<String> {
    let mut tickets = names
        .iter()
        .flat_map(|name| super::change_pull_requests::tickets_in(name))
        .filter(|ticket| {
            ticket
                .split_once('-')
                .is_some_and(|(project, _)| project.len() <= TICKET_LETTERS_MAX)
        })
        .collect::<Vec<_>>();
    tickets.sort();
    tickets.dedup();
    tickets.truncate(TICKETS_MAX);
    tickets
}

/// Why a run cannot be tried now, or ever.
pub(crate) enum Obstacle {
    Wait(PlaybookActionReason),
    Final(PlaybookActionReason),
}

fn step_agent_works_with_the_repository(actions: &[PlaybookStepAction]) -> bool {
    actions
        .iter()
        .any(|action| matches!(action, PlaybookStepAction::Agent(action) if action.repository))
}

/// What a run is about, as it stands now.
pub(crate) struct ActionSubject<'a> {
    pub(crate) link: &'a IssueLink,
    pub(crate) repository: GitHubRepository,
    pub(crate) number: u64,
    pub(crate) step: &'a PlaybookMilestone,
    pub(crate) action: &'a PlaybookStepAction,
}

impl CoreRuntime {
    /// What the step of `answer`, about to be stored, does about it. Nothing
    /// for a Task without a pull request: every action is about one.
    pub(crate) fn planned_actions(
        &self,
        project_id: &str,
        answer: &PlaybookStepProgress,
        for_fixer: bool,
        now_epoch_ms: u64,
    ) -> Vec<PlaybookActionRun> {
        if !self.is_teams() || !self.change_is_on(&answer.task_id) {
            return Vec::new();
        }
        let Some((index, given)) = self.given_answer(project_id, answer, for_fixer, now_epoch_ms)
        else {
            return Vec::new();
        };
        let Some(step) = self
            .store
            .playbook_for_project(project_id)
            .and_then(|playbook| playbook.milestones.get(index))
        else {
            return Vec::new();
        };
        // Passed over, not reached: nothing happened that it could tell about.
        let passed_over = answer.hand_decision.is_none()
            && self
                .pull_request_past_step(project_id, &answer.task_id, step)
                .is_some();
        if passed_over {
            return Vec::new();
        }
        let actions = match given {
            PlaybookStepAnswer::Yes => &step.on_yes_actions,
            PlaybookStepAnswer::No => &step.on_no_actions,
        };
        let Some(head) = answer
            .reviewed_head_oid
            .as_deref()
            .or_else(|| self.pull_request_task_head_oid(&answer.task_id))
            .filter(|head| valid_commit_oid(head))
        else {
            return Vec::new();
        };
        let entry = self.step_entry(project_id, &answer.task_id, &step.id);
        let answered_by_agent = trials::given_by_agent(answer);
        actions
            .iter()
            .map(|action| PlaybookActionRun {
                entry,
                created_at_epoch_ms: now_epoch_ms,
                answered_by_agent,
                ..asked_run(project_id, &answer.task_id, step, given, action, head)
            })
            .filter(|run| match run.kind {
                PlaybookStepActionKind::Comment => true,
                PlaybookStepActionKind::Agent => {
                    !step_agent_works_with_the_repository(actions)
                        || !self.is_pull_request_of_an_agent_action(&answer.task_id)
                }
                PlaybookStepActionKind::PullRequest => self.may_open_pull_request_for(run, step),
            })
            .collect()
    }

    /// How often exits had brought the Task into the step.
    pub(crate) fn step_entry(&self, project_id: &str, task_id: &str, step_id: &str) -> u32 {
        self.store
            .playbook_for_project(project_id)
            .and_then(|playbook| {
                let line = playbook.line_of(step_id)?;
                self.store
                    .playbook_line_route(task_id, line.key(&playbook.milestones))
            })
            .map_or(0, |route| route.entries_of(step_id))
    }

    /// The next comment to post, its attempt recorded. Actions that can
    /// no longer be carried out are given up, those that lack something say
    /// what.
    pub fn plan_next_playbook_action(&mut self, now_epoch_ms: u64) -> Option<PlaybookActionPlan> {
        let mut due = self
            .store
            .playbook_action_runs()
            .iter()
            .filter(|run| {
                run.kind == PlaybookStepActionKind::Comment
                    && run.state == PlaybookActionState::Waiting
                    && due_at_epoch_ms(run) <= now_epoch_ms
            })
            .cloned()
            .collect::<Vec<_>>();
        due.sort_by_key(|run| run.created_at_epoch_ms);
        for run in due {
            if !self.action_may_start(&run) {
                self.keep_action_run(dropped(run, now_epoch_ms));
                continue;
            }
            let planned = if run.attempts >= VERDICT_PUBLICATION_ATTEMPTS_MAX {
                Err(Obstacle::Final(PlaybookActionReason::OutcomeUnknown))
            } else {
                self.action_target(&run)
            };
            let (repository, number, comment) = match planned {
                Ok(target) => target,
                Err(obstacle) => {
                    let next = match obstacle {
                        Obstacle::Wait(reason) => waiting_for(run, reason, now_epoch_ms),
                        Obstacle::Final(reason) => given_up(run, reason, now_epoch_ms),
                    };
                    self.keep_action_run(next);
                    continue;
                }
            };
            let Some(marker) = pull_request_action_marker(&run.id) else {
                self.keep_action_run(given_up(run, PlaybookActionReason::Rejected, now_epoch_ms));
                continue;
            };
            let attempt = PlaybookActionRun {
                attempts: run.attempts + 1,
                last_attempt_at_epoch_ms: Some(now_epoch_ms),
                unconfirmed: true,
                ..run.clone()
            };
            // Without the record of it the call is not made.
            if !self.keep_action_run(attempt) {
                continue;
            }
            return Some(PlaybookActionPlan {
                before: run,
                repository,
                number,
                body: format!("{marker}\n{comment}"),
                marker,
                github: self.github_client.clone(),
            });
        }
        None
    }

    /// The pull request and the action of a run, checked against current
    /// state: an admin may have changed or removed it since the answer.
    pub(crate) fn action_subject(
        &self,
        run: &PlaybookActionRun,
    ) -> Result<ActionSubject<'_>, Obstacle> {
        let gone = || Obstacle::Final(PlaybookActionReason::PullRequestUnavailable);
        self.store
            .tasks()
            .iter()
            .find(|task| {
                task.id == run.task_id
                    && task.project_id == run.project_id
                    && task.archived_at_epoch_ms.is_none()
            })
            .ok_or_else(gone)?;
        let link = self
            .store
            .issue_links()
            .iter()
            .find(|link| {
                link.task_id == run.task_id && link.provider == IssueLinkProvider::PullRequest
            })
            .ok_or_else(gone)?;
        let (repository, number) = link_pull_request(link).ok_or_else(gone)?;
        if link
            .head_oid
            .as_deref()
            .is_some_and(|head| head != run.head_commit)
        {
            return Err(Obstacle::Final(PlaybookActionReason::HeadMoved));
        }
        let step = self
            .store
            .playbook_for_project(&run.project_id)
            .and_then(|playbook| {
                playbook
                    .milestones
                    .iter()
                    .find(|step| step.id == run.milestone_id)
            });
        let action = step.and_then(|step| {
            match run.answer {
                PlaybookStepAnswer::Yes => &step.on_yes_actions,
                PlaybookStepAnswer::No => &step.on_no_actions,
            }
            .iter()
            .find(|action| action.kind() == run.kind)
            .map(|action| (step, action))
        });
        let (step, action) = action.ok_or(Obstacle::Final(PlaybookActionReason::ActionRemoved))?;
        Ok(ActionSubject {
            link,
            repository,
            number,
            step,
            action,
        })
    }

    /// Where the comment goes and what it says now.
    fn action_target(
        &self,
        run: &PlaybookActionRun,
    ) -> Result<(GitHubRepository, u64, String), Obstacle> {
        let unavailable = PlaybookActionReason::PullRequestUnavailable;
        let ActionSubject {
            link,
            repository,
            number,
            step,
            action,
        } = self.action_subject(run)?;
        let PlaybookStepAction::Comment { text } = action else {
            return Err(Obstacle::Final(PlaybookActionReason::ActionRemoved));
        };
        let source = self
            .store
            .task_source_configurations()
            .iter()
            .find(|source| {
                link.source_id.as_deref() == Some(source.id.as_str())
                    && source.project_id == run.project_id
                    && source.provider == TaskSourceProvider::GithubPullRequests
                    && source.enabled
                    && source.publish_verdicts
            })
            .ok_or(Obstacle::Wait(PlaybookActionReason::PublishingOff))?;
        if !self.source_observes(&source.id, &repository) {
            return Err(Obstacle::Wait(unavailable));
        }
        Ok((
            repository,
            number,
            playbook_action_comment(text, &step.title, run.answer),
        ))
    }

    /// What the source of `link` last saw of its pull request. A merged one is
    /// no longer listed after a restart, and then nothing is known.
    pub(crate) fn pull_request_facts(
        &self,
        link: &IssueLink,
        repository: &GitHubRepository,
        number: u64,
    ) -> Option<&TaskSourcePullRequestFacts> {
        self.task_source_runtime
            .entries
            .get(link.source_id.as_deref()?)?
            .candidates
            .iter()
            .filter_map(|observation| observation.candidate.pull_request.as_ref())
            .find(|facts| {
                facts.number == number
                    && facts
                        .repository_owner
                        .eq_ignore_ascii_case(&repository.owner)
                    && facts.repository_name.eq_ignore_ascii_case(&repository.name)
            })
    }

    /// Whether `repository` is the one this source reads its pull requests
    /// from now. A merged pull request is no longer listed after a restart,
    /// so any pull request of the source tells.
    fn source_observes(&self, source_id: &str, repository: &GitHubRepository) -> bool {
        let slug = format!("{}/{}", repository.owner, repository.name);
        self.task_source_runtime
            .entries
            .get(source_id)
            .is_some_and(|entry| {
                entry.candidates.iter().any(|observation| {
                    github_pull_request_repository(&observation.candidate.url)
                        .is_some_and(|observed| observed.eq_ignore_ascii_case(&slug))
                })
            })
    }

    /// Records what GitHub answered. Never changes an answer or a route.
    pub fn settle_playbook_action(
        &mut self,
        plan: &PlaybookActionPlan,
        outcome: PlaybookActionOutcome,
        now_epoch_ms: u64,
    ) {
        // Its Task or Project may be gone, and its record with it.
        let Some(run) = self
            .store
            .playbook_action_runs()
            .iter()
            .find(|run| run.id == plan.before.id && run.state == PlaybookActionState::Waiting)
            .cloned()
        else {
            return;
        };
        let next = match outcome {
            PlaybookActionOutcome::Posted(comment_id) => PlaybookActionRun {
                state: PlaybookActionState::Done,
                reason: None,
                unconfirmed: false,
                comment_id: Some(comment_id),
                finished_at_epoch_ms: Some(now_epoch_ms),
                ..run
            },
            // Nothing was sent: the attempt is given back.
            PlaybookActionOutcome::AppMissing => waiting_for(
                PlaybookActionRun {
                    attempts: plan.before.attempts,
                    unconfirmed: plan.before.unconfirmed,
                    ..run
                },
                PlaybookActionReason::GithubAppNotInstalled,
                now_epoch_ms,
            ),
            PlaybookActionOutcome::Failed { reason, may_exist } => {
                let run = PlaybookActionRun {
                    unconfirmed: may_exist,
                    reason: Some(reason),
                    ..run
                };
                if run.attempts >= VERDICT_PUBLICATION_ATTEMPTS_MAX {
                    given_up(run, reason, now_epoch_ms)
                } else {
                    run
                }
            }
        };
        self.keep_action_run(next);
    }

    pub(crate) fn keep_action_run(&mut self, run: PlaybookActionRun) -> bool {
        self.store
            .update_playbook_action_run(&self.write_authority, run)
            .map_err(store_error)
            .is_ok()
    }

    fn action_run_row(&self, run: &PlaybookActionRun) -> serde_json::Value {
        let mut row = serde_json::json!({
            "taskId": run.task_id,
            "milestoneId": run.milestone_id,
            "milestoneTitle": run.milestone_title,
            "kind": run.kind,
            "answer": run.answer,
            "headCommit": run.head_commit,
            "state": run.state,
            "createdAtEpochMs": run.created_at_epoch_ms,
        });
        if let Some(reason) = run.reason {
            row["reason"] = serde_json::json!(reason);
        }
        if let Some(at) = run.finished_at_epoch_ms {
            row["finishedAtEpochMs"] = serde_json::json!(at);
        }
        if let Some(id) = run.comment_id {
            row["commentId"] = serde_json::json!(id);
        }
        if run.kind != PlaybookStepActionKind::Comment {
            row["id"] = serde_json::json!(run.id);
            row["name"] = serde_json::json!(run.name);
        }
        if let Some(note) = &run.note {
            row["note"] = serde_json::json!(note);
        }
        if let Some(message) = &run.message {
            row["message"] = serde_json::json!(message);
        }
        if let Some(sent_to) = &run.sent_to {
            row["sentTo"] = serde_json::json!(sent_to);
        }
        if run.kind == PlaybookStepActionKind::PullRequest {
            self.project_pull_request_run(run, &mut row);
        }
        if !run.opened.is_empty() {
            row["pullRequests"] = run
                .opened
                .iter()
                .map(|opened| serde_json::json!({ "number": opened.number, "url": opened.url() }))
                .collect();
        }
        row
    }

    /// The Project's actions, for clients.
    pub(crate) fn project_playbook_actions(
        &self,
        project_id: &str,
        result: &mut serde_json::Value,
    ) {
        let runs = || {
            self.store
                .playbook_action_runs()
                .iter()
                .rev()
                .filter(|run| run.project_id == project_id)
        };
        let asked = runs()
            .filter(|run| !run.trial)
            .take(PROJECTED_RUNS_MAX)
            .map(|run| self.action_run_row(run))
            .collect::<Vec<_>>();
        if !asked.is_empty() {
            result["actionRuns"] = serde_json::json!(asked);
        }
        let mut shown = std::collections::HashMap::<_, usize>::new();
        let trials = runs()
            .map(|run| (run, self.is_first_action(run)))
            .filter(|(run, is_first)| run.trial || *is_first)
            .filter(|(run, _)| {
                let of_action = shown
                    .entry((
                        &run.milestone_id,
                        run.answer == PlaybookStepAnswer::Yes,
                        run.kind as u8,
                    ))
                    .or_default();
                *of_action += 1;
                *of_action <= TRIALS_PER_ACTION
            })
            .take(PROJECTED_RUNS_MAX)
            .map(|(run, is_first)| {
                let mut row = self.action_run_row(run);
                if is_first {
                    row["first"] = serde_json::json!(true);
                }
                row
            })
            .collect::<Vec<_>>();
        if !trials.is_empty() {
            result["actionTrials"] = serde_json::json!(trials);
        }
        let opens_one = self
            .store
            .playbook_for_project(project_id)
            .is_some_and(|playbook| {
                playbook.milestones.iter().any(|step| {
                    step.on_yes_actions
                        .iter()
                        .chain(&step.on_no_actions)
                        .any(|action| action.pull_request().is_some())
                })
            });
        if opens_one {
            let needs = self.pull_request_needs(project_id);
            if !needs.is_empty() {
                result["pullRequestNeeds"] = serde_json::json!(needs);
            }
        }
    }
}

mod trials;

#[cfg(test)]
mod tests;
