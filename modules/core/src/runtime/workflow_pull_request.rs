//! Carrying out what opens a pull request once a step is answered.
//!
//! The intent is recorded with the answer like every other action
//! (`task_source/pull_request_actions.rs`), and the work itself is that of
//! `agent_work.rs`: the same queue, container, new branch, and pull request.
//! Here is only what lies between the two: when it may start, what became of
//! it, whether the change waits for it, and which commit counts once it
//! landed. Nothing here knows what the step is about.
//!
//! It happens at most once per answer. The run and the request for work are
//! stored in one commit, so a daemon that stops never starts it twice; one
//! whose end nobody knows is `unclear`, and only a person starts it again.
//!
//! A run that waits after a no fixes what its change broke. Whether two
//! changes that both fail on one branch of one repository fail for one reason
//! is not known, so they never get two pull requests at the same time: the
//! later one waits while an agent looks for the cause, then for the pull
//! request that agent opened, and has a turn of its own only when there was
//! none. Its step is asked again once that pull request landed.

use termloop_domain::{
    AGENT_WORK_EVIDENCE_MAX_BYTES, AgentWorkFailure, AgentWorkFinding, AgentWorkOrigin,
    AgentWorkRecord, AgentWorkSource, AgentWorkState, IssueLinkProvider,
    PULL_REQUEST_ACTIONS_PER_PERIOD, PULL_REQUEST_ACTIONS_PER_PROJECT_AT_ONCE,
    PULL_REQUEST_ACTIONS_PER_SERVER_AT_ONCE, PULL_REQUEST_ACTIONS_PERIOD_MS,
    PlaybookActionPullRequest, PlaybookActionPullRequestState, PlaybookActionReason,
    PlaybookActionRun, PlaybookActionState, PlaybookActionWork, PlaybookDecisionActor,
    PlaybookDeterministicCheckKind, PlaybookMilestone, PlaybookPullRequestAction,
    PlaybookStepAction, PlaybookStepActionKind, PlaybookStepAnswer, TeamAgentPermission,
    github_pull_request_repository, is_workflow_branch, outside_action_message,
    valid_agent_work_title,
};

use crate::CoreRuntime;
use crate::companion_integrations::playbook_watch_admission::bounded;
use crate::task_source::pull_request_actions::{
    ActionSubject, Obstacle, dropped, given_up, waiting_for,
};
use crate::team_agents::TEAM_AGENT_MISSING;

mod following;

/// How long work waits in the queue for what a person must set up.
const QUEUED_MAX_MS: u64 = 24 * 60 * 60_000;

/// What another change's run on the same branch means for this one.
enum Ahead {
    Nothing,
    /// An agent looks for the cause there already.
    Works,
    /// Nobody knows how that one ended, or its change lies on a branch without
    /// a pull request, so a person looks at it first.
    Unclear,
    Opened(PlaybookActionPullRequest),
}

/// A run that may start now.
struct Ready {
    repository: String,
    base_branch: String,
    team_agent_name: String,
    action: PlaybookPullRequestAction,
    origin: AgentWorkOrigin,
}

impl CoreRuntime {
    /// One pass over every run that opens a pull request: takes over how its
    /// work ended, stops what nobody asks for any more, and starts what is
    /// due. Returns whether anything a client shows changed.
    pub fn advance_workflow_pull_requests(&mut self, now: u64) -> bool {
        let mut open = self
            .store
            .playbook_action_runs()
            .iter()
            .filter(|run| run.kind == PlaybookStepActionKind::PullRequest && !run.state.is_over())
            .cloned()
            .collect::<Vec<_>>();
        open.sort_by_key(|run| run.created_at_epoch_ms);
        let mut changed = false;
        // First what ended, so that it makes room for what waits.
        let (running, waiting): (Vec<_>, Vec<_>) = open
            .into_iter()
            .partition(|run| run.state == PlaybookActionState::Running);
        for run in running {
            if let Some(next) = self.run_after_its_work(&run, now) {
                changed |= self.settle_pull_request_run(next, now);
            }
        }
        for run in waiting {
            if !self.action_may_start(&run) {
                changed |= self.settle_pull_request_run(dropped(run, now), now);
                continue;
            }
            let next = match self.ready_pull_request(&run, now) {
                Ok(Ok(ready)) => {
                    changed |= self.start_pull_request(run, ready, now);
                    continue;
                }
                Ok(Err(opened)) => PlaybookActionRun {
                    state: PlaybookActionState::Done,
                    reason: None,
                    finished_at_epoch_ms: Some(now),
                    pull_request: Some(PlaybookActionPullRequest {
                        shared: true,
                        ..opened
                    }),
                    ..run.clone()
                },
                Err(Obstacle::Final(reason)) => given_up(run.clone(), reason, now),
                // Neither is something a person has to set up.
                Err(Obstacle::Wait(
                    reason @ (PlaybookActionReason::BehindAnother
                    | PlaybookActionReason::TooManyAtOnce),
                )) => PlaybookActionRun {
                    reason: Some(reason),
                    ..run.clone()
                },
                Err(Obstacle::Wait(reason)) => waiting_for(run.clone(), reason, now),
            };
            if next != run {
                changed |= self.settle_pull_request_run(next, now);
            }
        }
        changed
    }

    /// Everything a waiting run needs as it stands now, or the pull request of
    /// another run it shares.
    fn ready_pull_request(
        &self,
        run: &PlaybookActionRun,
        now: u64,
    ) -> Result<Result<Ready, PlaybookActionPullRequest>, Obstacle> {
        let subject = self.action_subject(run)?;
        let action = subject
            .action
            .pull_request()
            .filter(|action| run.trial || action.waits == run.waits)
            .ok_or(Obstacle::Final(PlaybookActionReason::ActionRemoved))?;
        if self.is_pull_request_of_a_workflow(&run.task_id) {
            return Err(Obstacle::Final(PlaybookActionReason::OpenedByWorkflow));
        }
        if self.fix_is_no_longer_needed(run) {
            return Err(Obstacle::Final(PlaybookActionReason::NoLongerNeeded));
        }
        let repository = format!("{}/{}", subject.repository.owner, subject.repository.name);
        let base_branch = self
            .pull_request_base(&subject, run)
            .ok_or(Obstacle::Wait(PlaybookActionReason::PullRequestUnavailable))?;
        match self.fix_ahead_of(run, &repository, &base_branch) {
            Ahead::Nothing => {}
            Ahead::Works => return Err(Obstacle::Wait(PlaybookActionReason::BehindAnother)),
            // Given up after a day like all that waits for a person.
            Ahead::Unclear => {
                return Err(
                    if now.saturating_sub(run.created_at_epoch_ms) >= QUEUED_MAX_MS {
                        Obstacle::Final(PlaybookActionReason::BehindAnother)
                    } else {
                        Obstacle::Wait(PlaybookActionReason::BehindAnother)
                    },
                );
            }
            Ahead::Opened(opened) => return Ok(Err(opened)),
        }
        if !self.is_tracked_base(&run.project_id, &base_branch) {
            return Err(Obstacle::Wait(PlaybookActionReason::BranchNotTracked));
        }
        let team_agent_name = self.pull_request_writer(action)?;
        if self.environment_for_changes(&run.project_id).is_err() {
            return Err(Obstacle::Wait(PlaybookActionReason::RunEnvironmentOff));
        }
        if !self.github_may_write() {
            return Err(Obstacle::Wait(PlaybookActionReason::GithubAppNotInstalled));
        }
        self.room_for_a_pull_request(&run.project_id, now)?;
        let evidence = self
            .store
            .playbook_step_progress()
            .iter()
            .find(|answer| answer.task_id == run.task_id && answer.milestone_id == run.milestone_id)
            .map(|answer| bounded(&answer.evidence, AGENT_WORK_EVIDENCE_MAX_BYTES))
            .unwrap_or_default();
        let origin = AgentWorkOrigin {
            action_run_id: run.id.clone(),
            milestone_title: subject.step.title.clone(),
            answer: run.answer,
            pull_request_number: subject.number,
            commit: self
                .landed_with_its_fixes(&run.task_id, &base_branch)
                .unwrap_or_else(|| run.head_commit.clone()),
            evidence,
            // A trial does what the action would.
            finds_cause: run.is_fix()
                || (run.trial && action.waits && run.answer == PlaybookStepAnswer::No),
        };
        Ok(Ok(Ready {
            repository,
            base_branch,
            team_agent_name,
            action: action.clone(),
            origin,
        }))
    }

    /// The name of the agent that writes it, when it may and can.
    fn pull_request_writer(&self, action: &PlaybookPullRequestAction) -> Result<String, Obstacle> {
        let unavailable = PlaybookActionReason::AgentUnavailable;
        match self.launchable_team_agent(&action.team_agent_id) {
            Ok((agent, _)) if agent.permission == TeamAgentPermission::Write => Ok(agent.name),
            Ok(_) => Err(Obstacle::Wait(PlaybookActionReason::AgentCannotWrite)),
            Err(TEAM_AGENT_MISSING) => Err(Obstacle::Final(unavailable)),
            Err(_) => Err(Obstacle::Wait(unavailable)),
        }
    }

    /// The fixed limits: at once, and within a day.
    fn room_for_a_pull_request(&self, project_id: &str, now: u64) -> Result<(), Obstacle> {
        let runs = || {
            self.store
                .playbook_action_runs()
                .iter()
                .filter(|run| run.kind == PlaybookStepActionKind::PullRequest)
        };
        let running = || runs().filter(|run| run.state == PlaybookActionState::Running);
        if running().count() >= PULL_REQUEST_ACTIONS_PER_SERVER_AT_ONCE
            || running().filter(|run| run.project_id == project_id).count()
                >= PULL_REQUEST_ACTIONS_PER_PROJECT_AT_ONCE
        {
            return Err(Obstacle::Wait(PlaybookActionReason::TooManyAtOnce));
        }
        let lately = |at: u64| at.saturating_add(PULL_REQUEST_ACTIONS_PERIOD_MS) > now;
        // Either record may have made room for newer ones, or been started
        // again by a person.
        let started = runs()
            .filter(|run| run.project_id == project_id)
            .filter(|run| run.last_attempt_at_epoch_ms.is_some_and(lately))
            .count();
        let asked = self
            .store
            .agent_work()
            .iter()
            .filter(|work| {
                work.project_id == project_id
                    && work.source == AgentWorkSource::Workflow
                    && lately(work.created_at_epoch_ms)
            })
            .count();
        if started.max(asked) >= PULL_REQUEST_ACTIONS_PER_PERIOD {
            return Err(Obstacle::Wait(PlaybookActionReason::DailyLimit));
        }
        Ok(())
    }

    /// The branch the pull request goes to: the one the step stands on. That
    /// is the branch the change was last awaited on, the step's own one
    /// included once it was reached, else the change's own target.
    pub(crate) fn pull_request_base(
        &self,
        subject: &ActionSubject<'_>,
        run: &PlaybookActionRun,
    ) -> Option<String> {
        self.awaited_base(&run.project_id, subject.step, run.answer)
            .or_else(|| {
                self.store
                    .task_landings()
                    .iter()
                    .find(|landing| {
                        landing.task_id == run.task_id
                            && landing.pull_request_number == Some(subject.number)
                    })
                    .map(|landing| landing.branch.clone())
            })
            .or_else(|| {
                self.pull_request_facts(subject.link, &subject.repository, subject.number)
                    .map(|facts| facts.base_branch.clone())
            })
    }

    fn awaited_base(
        &self,
        project_id: &str,
        step: &PlaybookMilestone,
        answer: PlaybookStepAnswer,
    ) -> Option<String> {
        step.deterministic_check
            .as_ref()
            .filter(|check| {
                answer == PlaybookStepAnswer::Yes
                    && matches!(
                        check.kind,
                        PlaybookDeterministicCheckKind::ChangeReachedBranch
                            | PlaybookDeterministicCheckKind::PullRequestMerged
                    )
            })
            .and_then(|check| check.base_branch.clone())
            .or_else(|| {
                self.store
                    .playbook_for_project(project_id)?
                    .last_awaited_branch_before(&step.id)
                    .map(str::to_owned)
            })
    }

    /// Whether another run stands for the same broken branch. Only once the
    /// change is on it: before that, each change fails on its own.
    fn fix_ahead_of(&self, run: &PlaybookActionRun, repository: &str, branch: &str) -> Ahead {
        if !run.is_fix() {
            return Ahead::Nothing;
        }
        let Some(landed_at) = self
            .store
            .task_landings()
            .iter()
            .find(|landing| landing.task_id == run.task_id && landing.branch == branch)
            .map(|landing| landing.landed_at_epoch_ms)
        else {
            return Ahead::Nothing;
        };
        // Of every Project of this server: two may follow one repository.
        let others = self
            .store
            .playbook_action_runs()
            .iter()
            .rev()
            .filter(|other| other.id != run.id && other.is_fix())
            .filter(|other| {
                other.work.as_ref().is_some_and(|work| {
                    work.base_branch == branch && work.repository.eq_ignore_ascii_case(repository)
                })
            })
            .collect::<Vec<_>>();
        if others
            .iter()
            .any(|other| other.state == PlaybookActionState::Running)
        {
            return Ahead::Works;
        }
        // What landed after another run was over is not what that one fixed.
        let was_there = |other: &&&PlaybookActionRun| {
            other
                .finished_at_epoch_ms
                .is_some_and(|finished_at| landed_at <= finished_at)
        };
        let opened = others.iter().find_map(|other| {
            let opened = other.pull_request.as_ref()?;
            match opened.state {
                PlaybookActionPullRequestState::Open => true,
                PlaybookActionPullRequestState::Merged => opened
                    .merged_at_epoch_ms
                    .is_some_and(|merged_at| landed_at <= merged_at),
                PlaybookActionPullRequestState::ClosedUnmerged => was_there(&other),
            }
            .then(|| opened.clone())
        });
        if let Some(opened) = opened {
            return Ahead::Opened(opened);
        }
        if others.iter().filter(was_there).any(|other| {
            other.state == PlaybookActionState::Unclear
                || other.reason == Some(PlaybookActionReason::PullRequestNotOpened)
        }) {
            return Ahead::Unclear;
        }
        Ahead::Nothing
    }

    /// Whether the change, or a person, left the no a fix was for.
    fn fix_is_no_longer_needed(&self, run: &PlaybookActionRun) -> bool {
        run.is_fix()
            && (self.was_moved_by_hand_since(run)
                || self
                    .step_of_task(&run.task_id, &run.milestone_id)
                    .is_none_or(|step| step.id != run.milestone_id))
    }

    fn was_moved_by_hand_since(&self, run: &PlaybookActionRun) -> bool {
        self.store
            .playbook_manual_move(&run.task_id)
            .is_some_and(|moved| {
                moved.moved_at_epoch_ms > run.created_at_epoch_ms
                    && self
                        .store
                        .playbook_for_project(&run.project_id)
                        .and_then(|playbook| playbook.line_of(&run.milestone_id))
                        .is_none_or(|line| {
                            // One in another line says nothing about this one.
                            let within = |count: u32| {
                                usize::try_from(count)
                                    .is_ok_and(|count| (line.start..=line.end).contains(&count))
                            };
                            within(moved.from_passed_milestone_count)
                                && within(moved.to_passed_milestone_count)
                        })
            })
    }

    /// The step the Task stands at in the line of `milestone_id`.
    fn step_of_task(&self, task_id: &str, milestone_id: &str) -> Option<&PlaybookMilestone> {
        self.step_at(&self.task_line_of_step(task_id, milestone_id)?)
    }

    /// Records that it starts, with the work it asks for. Nothing starts when
    /// that cannot be kept.
    fn start_pull_request(&mut self, run: PlaybookActionRun, ready: Ready, now: u64) -> bool {
        let title = ready.action.name.trim().to_owned();
        if !valid_agent_work_title(&title) {
            return self
                .settle_pull_request_run(given_up(run, PlaybookActionReason::Rejected, now), now);
        }
        let work = AgentWorkRecord {
            id: termloop_platform::generate_uuid_v4(),
            project_id: run.project_id.clone(),
            request_id: termloop_platform::generate_uuid_v4(),
            source: AgentWorkSource::Workflow,
            requested_by: PlaybookDecisionActor::Local,
            base_branch: ready.base_branch.clone(),
            title,
            instructions: ready.action.instructions,
            team_agent_id: ready.action.team_agent_id,
            team_agent_name: ready.team_agent_name,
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
            origin: Some(ready.origin),
            request: None,
            finding: None,
        };
        let running = PlaybookActionRun {
            state: PlaybookActionState::Running,
            reason: None,
            attempts: run.attempts + 1,
            last_attempt_at_epoch_ms: Some(now),
            unconfirmed: true,
            work: Some(PlaybookActionWork {
                id: work.id.clone(),
                repository: ready.repository,
                base_branch: ready.base_branch,
            }),
            ..run
        };
        self.store
            .start_playbook_pull_request(&self.write_authority, running, work)
            .is_ok()
    }

    /// What a running run becomes, when anything: its work ended, or nobody
    /// asks for it any more and it could still be stopped.
    fn run_after_its_work(
        &mut self,
        run: &PlaybookActionRun,
        now: u64,
    ) -> Option<PlaybookActionRun> {
        let failed = |reason, message: Option<&str>| PlaybookActionRun {
            state: PlaybookActionState::Failed,
            reason: Some(reason),
            unconfirmed: false,
            finished_at_epoch_ms: Some(now),
            message: message.and_then(outside_action_message),
            ..run.clone()
        };
        let unclear = |reason, message: Option<&str>| PlaybookActionRun {
            state: PlaybookActionState::Unclear,
            unconfirmed: true,
            ..failed(reason, message)
        };
        let Some(work) = run
            .work
            .as_ref()
            .and_then(|asked| self.agent_work_record(&asked.id))
            .cloned()
        else {
            return Some(unclear(PlaybookActionReason::OutcomeUnknown, None));
        };
        let unwanted = self.workflow_no_longer_asks_for(&work);
        if !work.state.is_over() {
            let late = work.state == AgentWorkState::Queued
                && now.saturating_sub(work.created_at_epoch_ms) >= QUEUED_MAX_MS;
            let reason = unwanted.or(late.then_some(PlaybookActionReason::NotStartedInTime))?;
            // One being pushed right now ends with its push.
            let is_dropped = !self.action_may_start(run);
            return self.stop_agent_work(&work.id).then(|| {
                if is_dropped {
                    dropped(run.clone(), now)
                } else {
                    failed(reason, None)
                }
            });
        }
        let detail = work.detail.as_deref();
        Some(match work.state {
            AgentWorkState::PushedAndOpened => {
                let (Some(number), Some(repository)) = (work.pull_request_number, &work.repository)
                else {
                    return Some(unclear(PlaybookActionReason::OutcomeUnknown, detail));
                };
                PlaybookActionRun {
                    state: PlaybookActionState::Done,
                    reason: None,
                    pull_request: Some(PlaybookActionPullRequest {
                        repository: repository.clone(),
                        number,
                        base_branch: work.base_branch.clone(),
                        state: PlaybookActionPullRequestState::Open,
                        shared: false,
                        merge_commit: None,
                        merged_at_epoch_ms: None,
                    }),
                    ..failed(
                        PlaybookActionReason::NothingToSubmit,
                        work.summary.as_deref(),
                    )
                }
            }
            AgentWorkState::NothingToSubmit => PlaybookActionRun {
                state: PlaybookActionState::Done,
                ..failed(
                    match work.finding {
                        Some(AgentWorkFinding::NotCausedByChange) => {
                            PlaybookActionReason::NotCausedByChange
                        }
                        Some(AgentWorkFinding::Unsure) => PlaybookActionReason::CauseUnsure,
                        None => PlaybookActionReason::NothingToSubmit,
                    },
                    detail,
                )
            },
            AgentWorkState::Cancelled => failed(PlaybookActionReason::Cancelled, detail),
            _ => match work.failure {
                Some(AgentWorkFailure::ServerRestarted) => {
                    unclear(PlaybookActionReason::ServerStopped, detail)
                }
                Some(AgentWorkFailure::PushUnknown) | None => {
                    unclear(PlaybookActionReason::OutcomeUnknown, detail)
                }
                Some(failure) => failed(
                    unwanted.unwrap_or(match failure {
                        AgentWorkFailure::AgentCouldNotStart => {
                            PlaybookActionReason::AgentCouldNotStart
                        }
                        AgentWorkFailure::TimedOut => PlaybookActionReason::TimedOut,
                        AgentWorkFailure::PullRequestNotOpened => {
                            PlaybookActionReason::PullRequestNotOpened
                        }
                        _ => PlaybookActionReason::ChangeNotSubmitted,
                    }),
                    detail,
                ),
            },
        })
    }

    /// Why the workflow does not want this work any more, `None` while it
    /// does, or when a person asked for it. Asked until right before the push.
    pub(crate) fn workflow_no_longer_asks_for(
        &self,
        work: &AgentWorkRecord,
    ) -> Option<PlaybookActionReason> {
        let origin = work.origin.as_ref()?;
        let Some(run) = self.store.playbook_action_runs().iter().find(|run| {
            run.id == origin.action_run_id
                && run.state == PlaybookActionState::Running
                && run.work.as_ref().is_some_and(|asked| asked.id == work.id)
        }) else {
            return Some(PlaybookActionReason::NoLongerNeeded);
        };
        // An agent at work finishes; one that never started does not start.
        if matches!(
            work.state,
            AgentWorkState::Queued | AgentWorkState::Preparing
        ) && !self.action_may_start(run)
        {
            return Some(PlaybookActionReason::NoLongerNeeded);
        }
        match self.action_subject(run) {
            Err(Obstacle::Final(reason) | Obstacle::Wait(reason)) => return Some(reason),
            Ok(subject) => {
                // What it was started with is what an admin applied, and no
                // more than that.
                let same = subject.action.pull_request().is_some_and(|action| {
                    (run.trial || action.waits == run.waits)
                        && action.instructions == work.instructions
                        && action.team_agent_id == work.team_agent_id
                });
                if !same {
                    return Some(PlaybookActionReason::ActionRemoved);
                }
            }
        }
        self.fix_is_no_longer_needed(run)
            .then_some(PlaybookActionReason::NoLongerNeeded)
    }

    /// The repository work of a workflow belongs to.
    pub(crate) fn repository_of_workflow_work(&self, work: &AgentWorkRecord) -> Option<String> {
        let origin = work.origin.as_ref()?;
        self.store
            .playbook_action_runs()
            .iter()
            .find(|run| run.id == origin.action_run_id)?
            .work
            .as_ref()
            .map(|asked| asked.repository.clone())
    }

    /// Keeps what became of a run, and asks its change again when that let go
    /// of it.
    fn settle_pull_request_run(&mut self, next: PlaybookActionRun, now: u64) -> bool {
        let task_id = next.task_id.clone();
        let waits = next.waits && next.state.is_over();
        if !self.keep_action_run(next) {
            return false;
        }
        if waits {
            self.go_on_after_pull_request(&task_id, now);
        }
        true
    }
}

#[cfg(test)]
mod tests;
