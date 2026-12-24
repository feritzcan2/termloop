//! What a pull request a workflow opened means for the changes around it:
//! which wait for it and for how long, which commit counts once it landed,
//! that it never opens another one, and what people see of it.

use serde_json::json;
use termloop_domain::PlaybookConfiguration;

use super::*;

impl CoreRuntime {
    /// A change that waited is asked again at once when what it waited for
    /// changed its commit, else when its step is due.
    pub(crate) fn go_on_after_pull_request(&mut self, task_id: &str, now: u64) {
        let standings = self.task_line_standings(task_id);
        let going_on = standings
            .iter()
            .filter(|standing| standing.asks)
            .filter_map(|standing| self.step_at(standing))
            .filter(|step| step.gate == termloop_domain::PlaybookGateKind::Automatic)
            .filter(|step| self.held_by_pull_request(task_id, step).is_none())
            .map(|step| {
                (
                    step.routine_id.clone(),
                    self.waited_for_a_merge(task_id, step),
                )
            })
            .collect::<Vec<_>>();
        if going_on.is_empty() {
            return;
        }
        for (routine_id, _) in going_on.into_iter().filter(|(_, landed)| *landed) {
            self.release_step_retry_floor(&routine_id, task_id);
            self.forget_answered_steps(&[task_id.to_owned()]);
            self.nudge_steps_after(&[(routine_id, task_id.to_owned())], now, 0);
        }
        self.initialize_routine_schedules();
    }

    /// Whether a pull request that `step`'s line waited for merged.
    fn waited_for_a_merge(&self, task_id: &str, step: &PlaybookMilestone) -> bool {
        let playbook = self
            .store
            .tasks()
            .iter()
            .find(|task| task.id == task_id)
            .and_then(|task| self.store.playbook_for_project(&task.project_id));
        self.store.playbook_action_runs().iter().any(|run| {
            run.task_id == task_id
                && run.waits
                && playbook.is_none_or(|playbook| playbook.same_line(&run.milestone_id, &step.id))
                && run
                    .pull_request
                    .as_ref()
                    .is_some_and(|opened| opened.state == PlaybookActionPullRequestState::Merged)
        })
    }

    /// The run whose pull request the Task waits for at `step`, so that the
    /// step is not asked by itself. A person who moves the Task, or asks its
    /// step now, does not wait.
    pub(crate) fn held_by_pull_request(
        &self,
        task_id: &str,
        step: &PlaybookMilestone,
    ) -> Option<&PlaybookActionRun> {
        let mut waiting = self
            .store
            .playbook_action_runs()
            .iter()
            .filter(|run| run.waits && run.task_id == task_id)
            .peekable();
        waiting.peek()?;
        let task = self.store.tasks().iter().find(|task| task.id == task_id)?;
        let playbook = self.store.playbook_for_project(&task.project_id)?;
        let head = self.pull_request_task_head_oid(task_id);
        waiting.find(|run| {
            head.is_none_or(|head| head == run.head_commit)
                && !self.was_moved_by_hand_since(run)
                && workflow_still_waits(playbook, run)
                && playbook.same_line(&run.milestone_id, &step.id)
                && holds(run, step)
        })
    }

    /// Where the change is on `branch` now: at its own landing, or at the
    /// newest pull request it waited for, which holds that landing too.
    pub(crate) fn landed_with_its_fixes(&self, task_id: &str, branch: &str) -> Option<String> {
        let landing = |task_id: &str| {
            self.store
                .task_landings()
                .iter()
                .find(|landing| landing.task_id == task_id && landing.branch == branch)
                .map(|landing| (landing.landed_at_epoch_ms, landing.commit_oid.clone()))
        };
        let own = landing(task_id)?;
        self.store
            .playbook_action_runs()
            .iter()
            .filter(|run| run.waits && run.task_id == task_id)
            .filter_map(|run| run.pull_request.as_ref())
            .filter(|opened| opened.state == PlaybookActionPullRequestState::Merged)
            .filter_map(|opened| {
                if opened.base_branch == branch {
                    return Some((opened.merged_at_epoch_ms?, opened.merge_commit.clone()?));
                }
                // Taken on to a later branch as a change of its own.
                landing(self.task_of_pull_request(None, &opened.repository, opened.number)?)
            })
            .chain(std::iter::once(own))
            .max_by_key(|(at, _)| *at)
            .map(|(_, commit)| commit)
    }

    /// The Task that follows this pull request, in one Project or in any.
    pub(crate) fn task_of_pull_request(
        &self,
        project_id: Option<&str>,
        repository: &str,
        number: u64,
    ) -> Option<&str> {
        let number = number.to_string();
        self.store
            .issue_links()
            .iter()
            .filter(|link| {
                link.provider == IssueLinkProvider::PullRequest
                    && link.external_id.as_deref() == Some(&number)
                    && link
                        .url
                        .as_deref()
                        .and_then(github_pull_request_repository)
                        .is_some_and(|found| found.eq_ignore_ascii_case(repository))
            })
            .map(|link| link.task_id.as_str())
            .find(|task_id| {
                self.store.tasks().iter().any(|task| {
                    task.id == *task_id
                        && project_id.is_none_or(|project_id| task.project_id == project_id)
                })
            })
    }

    /// Whether a workflow of any Project opened the pull request this Task
    /// follows. The name of its branch tells after every record is gone, and
    /// for another server of the same repository.
    pub(crate) fn is_pull_request_of_a_workflow(&self, task_id: &str) -> bool {
        let Some(link) = self.store.issue_links().iter().find(|link| {
            link.task_id == task_id && link.provider == IssueLinkProvider::PullRequest
        }) else {
            return false;
        };
        let branch = self
            .store
            .tasks()
            .iter()
            .find(|task| task.id == task_id)
            .and_then(|task| task.branch.as_ref());
        if branch.is_some_and(|branch| is_workflow_branch(&branch.name)) {
            return true;
        }
        let (Some(repository), Some(number)) = (
            link.url.as_deref().and_then(github_pull_request_repository),
            link.external_id
                .as_deref()
                .and_then(|id| id.parse::<u64>().ok()),
        ) else {
            return false;
        };
        self.store.playbook_action_runs().iter().any(|run| {
            run.pull_request
                .as_ref()
                .is_some_and(|opened| opened.is(repository, number))
        }) || self.store.agent_work().iter().any(|work| {
            work.source == AgentWorkSource::Workflow
                && work.pull_request_number == Some(number)
                && work
                    .repository
                    .as_deref()
                    .is_some_and(|known| known.eq_ignore_ascii_case(repository))
        })
    }

    /// Whether the pull request this Task follows is one an agent action
    /// opened itself. Such an action does nothing about its own.
    pub(crate) fn is_pull_request_of_an_agent_action(&self, task_id: &str) -> bool {
        let named = self
            .store
            .tasks()
            .iter()
            .find(|task| task.id == task_id)
            .and_then(|task| task.branch.as_ref())
            .is_some_and(|branch| termloop_domain::is_agent_action_branch(&branch.name));
        named
            || self.store.issue_links().iter().any(|link| {
                link.task_id == task_id
                    && link.provider == IssueLinkProvider::PullRequest
                    && self.store.playbook_action_runs().iter().any(|run| {
                        run.opened
                            .iter()
                            .any(|opened| link.url.as_deref() == Some(opened.url().as_str()))
                    })
            })
    }

    /// Whether `action` may still happen for this answer: once for each step,
    /// answer, and commit, however often the Task comes back, and one fix for
    /// what one change broke on one branch.
    pub(crate) fn may_open_pull_request_for(
        &self,
        run: &PlaybookActionRun,
        step: &PlaybookMilestone,
    ) -> bool {
        let base = self.awaited_base(&run.project_id, step, run.answer);
        !self.store.playbook_action_runs().iter().any(|known| {
            known.is_about_the_same_answer(run)
                || (run.is_fix()
                    && known.is_fix()
                    && known.task_id == run.task_id
                    && known.head_commit == run.head_commit
                    && known.pull_request.as_ref().is_some_and(|opened| {
                        base.as_deref()
                            .is_none_or(|base| base == opened.base_branch)
                    }))
        })
    }

    /// What the Project lacks before any step can open a pull request, as far
    /// as that is known without asking GitHub.
    pub(crate) fn pull_request_needs(&self, project_id: &str) -> Vec<&'static str> {
        let mut needs = Vec::new();
        if self.environment_for_changes(project_id).is_err() {
            needs.push("runEnvironment");
        }
        if !self.github_may_write() {
            needs.push("githubConnection");
        }
        needs
    }

    pub(super) fn github_may_write(&self) -> bool {
        self.agent_work.host.is_some()
            || self
                .github_client
                .as_ref()
                .is_some_and(|github| github.app().may_act())
    }

    /// Why this server refuses `action` when it is saved, in plain words.
    pub(crate) fn pull_request_action_problem(
        &self,
        step: &PlaybookMilestone,
        answer: PlaybookStepAnswer,
        action: &PlaybookPullRequestAction,
    ) -> Option<String> {
        let id = &action.team_agent_id;
        match self
            .effective_team_agents()
            .iter()
            .find(|agent| agent.id == *id)
        {
            None => return Some(format!("this server has no Team agent \"{id}\"")),
            Some(agent) if agent.permission != TeamAgentPermission::Write => {
                return Some(format!(
                    "\"{}\" may not write code; it needs the permission write",
                    agent.name
                ));
            }
            Some(_) => {}
        }
        // The step is asked again about a commit that holds its change.
        (action.waits && answer == PlaybookStepAnswer::No && step.team_agent_id.as_ref() == Some(id))
            .then(|| {
                "the Team agent that answers this step cannot also write the change it is then asked about; name another one"
                    .to_owned()
            })
    }

    /// The Project's open pull requests of its workflow, for its source.
    pub(crate) fn followed_workflow_pull_requests(
        &self,
        project_id: &str,
    ) -> Vec<PlaybookActionPullRequest> {
        let mut followed = Vec::<PlaybookActionPullRequest>::new();
        for opened in self
            .store
            .playbook_action_runs()
            .iter()
            .filter(|run| run.project_id == project_id)
            .filter_map(|run| run.pull_request.as_ref())
            .filter(|opened| opened.state != PlaybookActionPullRequestState::Merged)
        {
            if !followed
                .iter()
                .any(|known| known.is(&opened.repository, opened.number))
            {
                followed.push(opened.clone());
            }
        }
        followed
    }

    /// Takes over where those pull requests stand now. Every change that
    /// waits for one goes on when it landed.
    pub(crate) fn note_workflow_pull_requests(
        &mut self,
        seen: Vec<PlaybookActionPullRequest>,
        now: u64,
    ) {
        for opened in seen {
            let known = opened.clone();
            if !matches!(
                self.store
                    .follow_playbook_pull_request(&self.write_authority, opened),
                Ok(true)
            ) {
                continue;
            }
            let mut waiting = self
                .store
                .playbook_action_runs()
                .iter()
                .filter(|run| {
                    run.waits
                        && run
                            .pull_request
                            .as_ref()
                            .is_some_and(|opened| opened.is(&known.repository, known.number))
                })
                .map(|run| run.task_id.clone())
                .collect::<Vec<_>>();
            waiting.dedup();
            for task_id in waiting {
                self.go_on_after_pull_request(&task_id, now);
            }
        }
    }

    /// Adds to a client's row what only such a run has.
    pub(crate) fn project_pull_request_run(
        &self,
        run: &PlaybookActionRun,
        row: &mut serde_json::Value,
    ) {
        row["waits"] = json!(run.waits);
        if self
            .step_of_task(&run.task_id, &run.milestone_id)
            .and_then(|step| self.held_by_pull_request(&run.task_id, step))
            .is_some_and(|held| held.id == run.id)
        {
            row["holds"] = json!(true);
        }
        let queued = run
            .work
            .as_ref()
            .filter(|_| run.state == PlaybookActionState::Running)
            .and_then(|asked| self.agent_work_record(&asked.id))
            .filter(|work| work.state == AgentWorkState::Queued);
        if let Some(work) = queued {
            // Its agent has not started, which is all a person sees.
            row["state"] = json!(PlaybookActionState::Waiting);
            if let Some(reason) = self.agent_work_wait_reason(&work.id) {
                row["waitReason"] = json!(reason);
            }
        }
        if let Some(opened) = &run.pull_request {
            let mut pull_request = json!({
                "number": opened.number,
                "url": format!(
                    "https://github.com/{}/pull/{}",
                    opened.repository, opened.number
                ),
                "baseBranch": opened.base_branch,
                "state": opened.state,
                "shared": opened.shared,
            });
            if let Some(task_id) =
                self.task_of_pull_request(Some(&run.project_id), &opened.repository, opened.number)
            {
                pull_request["taskId"] = json!(task_id);
            }
            row["pullRequest"] = pull_request;
        }
    }
}

/// Whether the step still says that the change waits.
fn workflow_still_waits(playbook: &PlaybookConfiguration, run: &PlaybookActionRun) -> bool {
    playbook
        .milestones
        .iter()
        .find(|step| step.id == run.milestone_id)
        .is_some_and(|step| {
            match run.answer {
                PlaybookStepAnswer::Yes => &step.on_yes_actions,
                PlaybookStepAnswer::No => &step.on_no_actions,
            }
            .iter()
            .filter_map(PlaybookStepAction::pull_request)
            .any(|action| action.waits)
        })
}

/// Whether the Task at `step` waits for `run`. After a no it waits until it
/// is known what comes of it; the step's own no then needs a person. After a
/// yes nothing says that the change must stop, so it goes on only once the
/// pull request landed or none was needed, and a person decides about any
/// other end.
fn holds(run: &PlaybookActionRun, step: &PlaybookMilestone) -> bool {
    let opened = run.pull_request.as_ref().map(|opened| opened.state);
    let expected = !run.state.is_over() || opened == Some(PlaybookActionPullRequestState::Open);
    match run.answer {
        PlaybookStepAnswer::No => step.id == run.milestone_id && expected,
        PlaybookStepAnswer::Yes => {
            step.id != run.milestone_id
                && run.reason != Some(PlaybookActionReason::OpenedByWorkflow)
                && (expected
                    || run.state != PlaybookActionState::Done
                    || opened == Some(PlaybookActionPullRequestState::ClosedUnmerged))
        }
    }
}
