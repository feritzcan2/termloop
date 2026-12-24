//! Whose changes a Project works on.
//!
//! A Project whose pull-request source has `only_enabled_developers` on works
//! only on changes of the developers an admin turned on. The developer of a
//! change is the author of its first pull request; a pull request TermLoop
//! opened for a change belongs to the developer of that change.
//!
//! `change_on_since` is the one place that decides whether work may start for
//! a change. What GitHub says about a change is recorded either way.

use std::collections::HashSet;

use serde_json::{Value, json};
use termloop_domain::{
    AgentWorkRecord, AgentWorkSource, IssueLinkProvider, PlaybookActionRun, PlaybookStepVerdict,
    ProjectDevelopers, SeenDeveloper, TaskRecord, TaskSourceConfiguration, TaskSourceProvider,
    TaskStatus, is_workflow_branch,
};
use termloop_providers::PullRequestOpener;

use super::TaskSourcePullRequestFacts;
use crate::{CoreError, CoreRuntime, store_error};

/// Whose change a Task is.
enum ChangeOwner {
    ByHand,
    Developer(SeenDeveloper),
}

impl CoreRuntime {
    /// Whether this Project works for chosen developers only.
    pub fn only_enabled_developers(&self, project_id: &str) -> bool {
        self.store.only_enabled_developers(project_id)
    }

    /// Since when TermLoop works on this change: `None` while its developer is
    /// off, `0` when it always did. What happened before that moment is not
    /// made up for.
    pub(crate) fn change_on_since(&self, task_id: &str) -> Option<u64> {
        let Some(task) = self.store.tasks().iter().find(|task| task.id == task_id) else {
            return Some(0);
        };
        self.task_on_since(task)
    }

    pub(crate) fn task_on_since(&self, task: &TaskRecord) -> Option<u64> {
        let chosen_only = self.store.only_enabled_developers(&task.project_id);
        let record = self.store.project_developers(&task.project_id);
        if (!chosen_only && record.is_none()) || !self.task_is_pull_request_import(&task.id) {
            return Some(0);
        }
        match record {
            Some(record) => record.change_on_since(chosen_only, &task.id),
            None => None,
        }
    }

    pub(crate) fn change_is_on(&self, task_id: &str) -> bool {
        self.change_on_since(task_id).is_some()
    }

    /// Whether something that waits since `asked_at` may still start: one from
    /// before its developer was turned on is dropped, never caught up on.
    pub(crate) fn may_start_for(&self, task_id: &str, asked_at: u64) -> bool {
        self.change_on_since(task_id)
            .is_some_and(|since| since == 0 || asked_at > since)
    }

    pub(crate) fn action_may_start(&self, run: &PlaybookActionRun) -> bool {
        self.may_start_for(&run.task_id, run.created_at_epoch_ms)
    }

    /// For what a person asks for themselves, so that they learn the reason.
    pub(crate) fn require_change_is_on(&self, task_id: &str) -> Result<(), CoreError> {
        if self.change_is_on(task_id) {
            Ok(())
        } else {
            Err(CoreError::DeveloperIsOff)
        }
    }

    /// Whether the Project needs to know whose change this Task is and does
    /// not yet.
    pub(super) fn developer_is_missing(&self, project_id: &str, task_id: &str) -> bool {
        self.remembers_developers(project_id)
            && self
                .store
                .project_developers(project_id)
                .is_none_or(|record| record.change(task_id).is_none())
    }

    /// Records whose changes a refresh saw. Whether that changed anything.
    pub(super) fn record_seen_developers(
        &mut self,
        source: &TaskSourceConfiguration,
        sequence: u64,
        merged: Vec<(String, PullRequestOpener)>,
    ) -> Result<bool, CoreError> {
        if source.provider != TaskSourceProvider::GithubPullRequests
            || !self.remembers_developers(&source.project_id)
        {
            return Ok(false);
        }
        let mut seen = self
            .task_source_runtime
            .entries
            .get(&source.id)
            .into_iter()
            .flat_map(|entry| &entry.candidates)
            .filter(|observed| observed.matches_scope && observed.observation_sequence == sequence)
            .filter_map(|observed| {
                let (link, _) = self.find_linked_issue(source, &observed.candidate.external_id)?;
                let facts = observed.candidate.pull_request.as_ref()?;
                Some((
                    link.task_id.clone(),
                    facts.opened_by.clone(),
                    Some(facts.head.name.clone()),
                ))
            })
            .collect::<Vec<_>>();
        seen.extend(
            merged
                .into_iter()
                .map(|(task_id, opener)| (task_id, Some(opener), None)),
        );
        self.record_developers(&source.project_id, seen)
    }

    /// Records whose change an import brought in.
    pub(super) fn record_imported_developer(
        &mut self,
        project_id: &str,
        task_id: &str,
        facts: &TaskSourcePullRequestFacts,
    ) -> Result<bool, CoreError> {
        if !self.remembers_developers(project_id) {
            return Ok(false);
        }
        self.record_developers(
            project_id,
            vec![(
                task_id.to_owned(),
                facts.opened_by.clone(),
                Some(facts.head.name.clone()),
            )],
        )
    }

    fn record_developers(
        &mut self,
        project_id: &str,
        seen: Vec<(String, Option<PullRequestOpener>, Option<String>)>,
    ) -> Result<bool, CoreError> {
        let mut record = self
            .store
            .project_developers(project_id)
            .cloned()
            .unwrap_or_else(|| ProjectDevelopers::new(project_id));
        for (task_id, opener, branch) in seen {
            match self.change_owner(&record, &task_id, opener, branch.as_deref()) {
                Some(ChangeOwner::ByHand) => record.record_change(&task_id, None),
                Some(ChangeOwner::Developer(by)) => record.record_change(&task_id, Some(by)),
                None => {}
            }
        }
        self.store
            .record_project_developers(&self.write_authority, record)
            .map_err(store_error)
    }

    /// The work and the run a Task's pull request comes from, where TermLoop
    /// opened it. `None` for a Task without a pull request.
    pub(super) fn opened_here(
        &self,
        task_id: &str,
    ) -> Option<(Option<&AgentWorkRecord>, Option<&PlaybookActionRun>)> {
        let link = self.store.issue_links().iter().find(|link| {
            link.task_id == task_id && link.provider == IssueLinkProvider::PullRequest
        })?;
        let repository = termloop_domain::github_pull_request_repository(link.url.as_deref()?)?;
        let number = link.external_id.as_deref()?.parse::<u64>().ok()?;
        let work = self.store.agent_work().iter().find(|work| {
            work.pull_request_number == Some(number)
                && work
                    .repository
                    .as_deref()
                    .is_some_and(|known| known.eq_ignore_ascii_case(repository))
        });
        let run = self.store.playbook_action_runs().iter().find(|run| {
            run.pull_request
                .as_ref()
                .is_some_and(|opened| opened.is(repository, number))
                || run
                    .opened
                    .iter()
                    .any(|opened| opened.is(repository, number))
                || work
                    .and_then(|work| work.origin.as_ref())
                    .is_some_and(|origin| origin.action_run_id == run.id)
        });
        Some((work, run))
    }

    /// `None` when that is not known: such a change stays off.
    fn change_owner(
        &self,
        record: &ProjectDevelopers,
        task_id: &str,
        opener: Option<PullRequestOpener>,
        branch: Option<&str>,
    ) -> Option<ChangeOwner> {
        let (work, run) = self.opened_here(task_id)?;
        if let Some(run) = run {
            // The fix belongs to the developer of the change it fixes.
            let change = record.change(&run.task_id)?;
            let Some(login) = &change.login else {
                return Some(ChangeOwner::ByHand);
            };
            return Some(ChangeOwner::Developer(SeenDeveloper {
                login: login.clone(),
                bot: record.developer(login).is_some_and(|known| known.bot),
                pull_request_at_epoch_ms: None,
            }));
        }
        match work.map(|work| work.source) {
            Some(AgentWorkSource::Dashboard | AgentWorkSource::Cli | AgentWorkSource::Request) => {
                return Some(ChangeOwner::ByHand);
            }
            // Which change it was for is no longer known.
            Some(AgentWorkSource::Workflow) => return None,
            None => {}
        }
        if branch.is_some_and(is_workflow_branch) {
            return None;
        }
        let opener = opener?;
        Some(ChangeOwner::Developer(SeenDeveloper {
            login: opener.login,
            bot: opener.bot,
            pull_request_at_epoch_ms: opener.opened_at_epoch_ms,
        }))
    }

    /// The Project's open changes nothing starts for, once it works for chosen
    /// people only.
    pub(crate) fn off_task_ids(&self, project_id: &str) -> Option<Vec<String>> {
        self.store.only_enabled_developers(project_id).then(|| {
            self.open_tasks(project_id)
                .filter(|task| self.task_on_since(task).is_none())
                .map(|task| task.id.clone())
                .collect()
        })
    }

    fn open_tasks<'a>(&'a self, project_id: &'a str) -> impl Iterator<Item = &'a TaskRecord> {
        self.store.tasks().iter().filter(move |task| {
            task.project_id == project_id
                && task.status == TaskStatus::Open
                && task.archived_at_epoch_ms.is_none()
        })
    }

    pub(crate) fn list_developers(&self, params: Value) -> Result<Value, CoreError> {
        let project_id = params
            .get("projectId")
            .and_then(Value::as_str)
            .ok_or_else(|| CoreError::InvalidParams("projectId".into()))?;
        if !self.project_exists(project_id) {
            return Err(CoreError::NotFound);
        }
        Ok(self.developers_json(project_id))
    }

    pub(super) fn developers_json(&self, project_id: &str) -> Value {
        let record = self.store.project_developers(project_id);
        // Pull requests that are neither merged nor closed.
        let over = self
            .store
            .task_landings()
            .iter()
            .map(|landing| landing.task_id.as_str())
            .chain(
                self.store
                    .issue_links()
                    .iter()
                    .filter(|link| link.pull_request_closed_unmerged)
                    .map(|link| link.task_id.as_str()),
            )
            .collect::<HashSet<_>>();
        let open = self
            .open_tasks(project_id)
            .filter(|task| !over.contains(task.id.as_str()))
            .filter_map(|task| record?.change(&task.id)?.login.as_deref())
            .collect::<Vec<_>>();
        let mut developers = record
            .map(|record| record.developers.iter().collect::<Vec<_>>())
            .unwrap_or_default();
        developers.sort_by(|left, right| {
            right
                .enabled
                .cmp(&left.enabled)
                .then_with(|| {
                    right
                        .last_pull_request_at_epoch_ms
                        .cmp(&left.last_pull_request_at_epoch_ms)
                })
                .then_with(|| left.login.cmp(&right.login))
        });
        let rows = developers
            .into_iter()
            .map(|developer| {
                let mut row = json!({
                    "login": developer.login,
                    "bot": developer.bot,
                    "enabled": developer.enabled,
                    "openPullRequests": open
                        .iter()
                        .filter(|login| login.eq_ignore_ascii_case(&developer.login))
                        .count(),
                });
                if let Some(at) = developer.last_pull_request_at_epoch_ms {
                    row["lastPullRequestAtEpochMs"] = json!(at);
                }
                if !developer.contacts.is_empty() {
                    row["contacts"] = developer
                        .contacts
                        .iter()
                        .map(|contact| {
                            json!({
                                "service": contact.service,
                                "name": contact.name,
                                "source": contact.source,
                            })
                        })
                        .collect();
                }
                row
            })
            .collect::<Vec<_>>();
        json!({
            "projectId": project_id,
            "onlyEnabled": self.store.only_enabled_developers(project_id),
            "developers": rows,
        })
    }

    pub(crate) fn set_developer_enabled(&mut self, params: Value) -> Result<Value, CoreError> {
        let now = termloop_platform::current_epoch_ms();
        self.set_developer_enabled_at(&params, now)
    }

    /// Lets the changes of somebody who was just turned on go on where they
    /// stand.
    fn go_on_for_developer(&mut self, task_ids: &[String], now: u64) {
        // Their fixer could not start while they were off, and nothing new
        // would ask the blocked step again.
        let blocked = self
            .store
            .playbook_step_progress()
            .iter()
            .filter(|answer| {
                answer.verdict == PlaybookStepVerdict::Blocked && task_ids.contains(&answer.task_id)
            })
            .filter(|answer| {
                self.store.tasks().iter().any(|task| {
                    task.id == answer.task_id
                        && self
                            .fixer_milestone(&task.project_id, &answer.milestone_id)
                            .is_some()
                })
            })
            .map(|answer| (answer.routine_id.clone(), answer.task_id.clone()))
            .collect::<Vec<_>>();
        let blocked_tasks = blocked
            .iter()
            .map(|(_, task_id)| task_id.clone())
            .collect::<Vec<_>>();
        self.forget_answered_steps(&blocked_tasks);
        self.nudge_steps_after(&blocked, now, 0);
        // What they waited for may have merged meanwhile.
        for task_id in task_ids {
            self.go_on_after_pull_request(task_id, now);
        }
        self.initialize_routine_schedules();
    }

    pub(crate) fn set_developer_enabled_at(
        &mut self,
        params: &Value,
        now: u64,
    ) -> Result<Value, CoreError> {
        let text = |name: &str| {
            params
                .get(name)
                .and_then(Value::as_str)
                .ok_or_else(|| CoreError::InvalidParams(name.into()))
        };
        let (project_id, login) = (text("projectId")?, text("login")?);
        let enabled = params
            .get("enabled")
            .and_then(Value::as_bool)
            .ok_or_else(|| CoreError::InvalidParams("enabled".into()))?;
        if !self.project_exists(project_id) {
            return Err(CoreError::NotFound);
        }
        let mut record = self
            .store
            .project_developers(project_id)
            .cloned()
            .ok_or(CoreError::DeveloperUnknown)?;
        let changed = record
            .set_enabled(login, enabled, now)
            .ok_or(CoreError::DeveloperUnknown)?;
        if changed {
            let theirs = record
                .changes
                .iter()
                .filter(|change| {
                    change
                        .login
                        .as_deref()
                        .is_some_and(|known| known.eq_ignore_ascii_case(login))
                })
                .map(|change| change.task_id.clone())
                .collect::<Vec<_>>();
            self.store
                .record_project_developers(&self.write_authority, record)
                .map_err(store_error)?;
            if enabled {
                self.go_on_for_developer(&theirs, now);
            }
        }
        Ok(self.developers_json(project_id))
    }
}

#[cfg(test)]
pub(crate) mod tests;
