//! Carrying out what an agent does outside TermLoop once a step is answered.
//!
//! The intent is recorded with the answer like every other action
//! (`task_source/pull_request_actions.rs`), and nothing here touches the
//! answer or the Task's place. The agent uses its own account's tools, so
//! TermLoop cannot look up afterwards what it did. That decides how it runs:
//! at most once. The stored run says `running` before the agent's process can
//! exist. Only while that process surely never started does the run go back to
//! waiting; every other end without a report is `unclear`, and only a person
//! starts it again.
//!
//! What runs is in memory: no agent outlives the daemon, so after a restart a
//! running one has ended unclear.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};
use termloop_domain::{
    AgentLaunchSelection, AgentRunNote, PlaybookActionReason, PlaybookActionRun,
    PlaybookActionState, PlaybookAgentAction, PlaybookStepAction, PlaybookStepActionKind,
    PlaybookStepAnswer, outside_action_message, valid_tracked_branch_name,
};

use crate::outside_services::MissingService;
use crate::session_launch::{AgentLaunchPlan, AgentMcpRole};
use crate::task_source::outside_action_tickets;
use crate::task_source::pull_request_actions::{
    ActionSubject, Obstacle, dropped, due_at_epoch_ms, given_up, waiting_for,
};
use crate::{CoreError, CoreRuntime, required_string, store_error};

mod continuation;
mod recipient;
pub use recipient::CommitAuthorLookup;
use recipient::{AuthorLookup, NotYet, RunMessage};
mod repository;
mod repository_files;
mod repository_tools;

pub use repository::{PreparedRepositoryAction, RepositoryActionPreparation};
pub use repository_tools::{RepositoryToolCall, RepositoryToolOutcome};

use repository::{RepositoryHost, RepositoryNeed, RepositoryWork};

/// The only provider that can do this for now.
pub(crate) const PROVIDER: &str = "claude";
/// Agents acting at the same time on one server.
const RUNNING_MAX: usize = 2;
/// How long one may take, its start included.
const RUN_BOUND_MS: u64 = 3 * 60 * 1_000;
/// The same for one that works with the repository, from its launch.
const REPOSITORY_RUN_BOUND_MS: u64 = 10 * 60 * 1_000;
/// Starts that may fail before the agent's process exists.
const STARTS_MAX: u32 = 3;
/// Holds one empty folder for each agent that acts.
const DIRECTORY: &str = "outside-actions";

#[derive(Default)]
pub(crate) struct OutsideActionRuntime {
    runs: HashMap<String, ActingRun>,
    /// Ended runs whose agent may still be on its way out.
    ended: Vec<ActingRun>,
    /// By waiting run, for a message to its developer.
    authors: HashMap<String, AuthorLookup>,
    /// Runs whose checkout is being prepared outside the core lock.
    preparing: HashSet<String>,
    /// What the server still has to prepare.
    preparations: Vec<RepositoryActionPreparation>,
    /// Stands in for GitHub in tests.
    host: Option<Arc<dyn RepositoryHost>>,
}

struct ActingRun {
    run_id: String,
    session_id: String,
    runtime_epoch: u64,
    launched_at_epoch_ms: u64,
    /// Its process was started: it may have done what it was told.
    started: bool,
    directory: PathBuf,
    /// Whom it writes to, when its action is a message to the developer.
    message: Option<RunMessage>,
    /// Its checkout and what it may do with it, when it has one.
    repository: Option<Arc<RepositoryWork>>,
}

impl OutsideActionRuntime {
    /// Each run with its agent's Session.
    pub(crate) fn sessions(&self) -> impl Iterator<Item = (&str, &str)> {
        self.runs
            .iter()
            .map(|(run_id, run)| (run_id.as_str(), run.session_id.as_str()))
    }

    pub(crate) fn has_session(&self, session_id: &str) -> bool {
        self.runs.values().any(|run| run.session_id == session_id)
    }

    /// Whether the checkout of this run may still be written to.
    pub(crate) fn uses_checkout(&self, run_id: &str) -> bool {
        self.preparing.contains(run_id)
            || self.runs.contains_key(run_id)
            || self.ended.iter().any(|run| run.run_id == run_id)
    }

    pub(crate) fn note_started(&mut self, run_id: &str, session_id: &str) {
        if let Some(run) = self.runs.get_mut(run_id) {
            run.started |= run.session_id == session_id;
        }
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Outcome {
    Done,
    Failed,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Report {
    outcome: Outcome,
    message: String,
}

/// An agent action ready to start.
struct Ready {
    selection: AgentLaunchSelection,
    team_agent_id: Option<String>,
    context: termloop_invocation::OutsideActionContext,
    message: Option<RunMessage>,
    repository: Option<RepositoryNeed>,
}

/// Removes the folders an earlier daemon left. Nothing runs in them.
pub(crate) fn sweep_leftover_directories(state_directory: &Path) {
    let Ok(entries) = std::fs::read_dir(state_directory.join(DIRECTORY)) else {
        return;
    };
    for entry in entries.flatten() {
        let _ = termloop_platform::sweep_directory_files(&entry.path());
    }
}

/// A new empty folder only this server's user can open.
pub(crate) fn empty_directory(state_directory: &Path) -> Option<PathBuf> {
    let root = termloop_platform::canonical_existing_directory_path(state_directory)
        .ok()?
        .join(DIRECTORY);
    let directory = root.join(termloop_platform::generate_opaque_id());
    termloop_platform::ensure_private_directory(&root).ok()?;
    termloop_platform::ensure_private_directory(&directory).ok()?;
    Some(directory)
}

impl CoreRuntime {
    /// Starts the agent actions whose turn it is. Returns their launches,
    /// each with its run, and whether anything a client shows changed.
    pub fn plan_due_outside_actions(
        &mut self,
        now: u64,
    ) -> (Vec<(String, Box<AgentLaunchPlan>)>, bool) {
        self.forget_ended_outside_actions();
        self.forget_commit_authors();
        let mut waiting = self
            .store
            .playbook_action_runs()
            .iter()
            .filter(|run| {
                run.kind == PlaybookStepActionKind::Agent
                    && run.state == PlaybookActionState::Waiting
                    && due_at_epoch_ms(run) <= now
                    // Never two agents for one run, not even for a moment.
                    && !self.outside_actions.runs.contains_key(&run.id)
                    && !self.outside_actions.preparing.contains(&run.id)
                    && !self.outside_actions.ended.iter().any(|ended| ended.run_id == run.id)
            })
            .cloned()
            .collect::<Vec<_>>();
        waiting.sort_by_key(|run| run.created_at_epoch_ms);
        let mut plans = Vec::new();
        let mut changed = false;
        for run in waiting {
            if !self.action_may_start(&run) {
                changed |= self.keep_action_run(dropped(run, now));
                continue;
            }
            if self.waits_for_its_conversation(&run) {
                continue;
            }
            let Some(tools) = self.tools_of_outside_action(&run, now) else {
                // The server looks at the agent's account first.
                continue;
            };
            let tools = match tools {
                Ok(tools) => tools,
                Err(missing) => {
                    let reason = PlaybookActionReason::AgentCouldNotStart;
                    let mut run = given_up(run, reason, now);
                    run.message = outside_action_message(&missing.message());
                    changed |= self.keep_action_run(run);
                    continue;
                }
            };
            let ready = match self.ready_outside_action(&run, tools) {
                Ok(ready) => ready,
                Err(obstacle) => {
                    let next = match obstacle {
                        Obstacle::Wait(reason) => waiting_for(run.clone(), reason, now),
                        Obstacle::Final(reason) => given_up(run.clone(), reason, now),
                    };
                    changed |= next != run && self.keep_action_run(next);
                    continue;
                }
            };
            let ready = match self.with_recipient(&run, ready) {
                Ok(ready) => ready,
                Err(NotYet::LooksUp) => continue,
                Err(NotYet::Never(why)) => {
                    let mut run = given_up(run, PlaybookActionReason::AgentCouldNotStart, now);
                    run.message = Some(why.into());
                    changed |= self.keep_action_run(run);
                    continue;
                }
            };
            if self.outside_actions.runs.len() + self.outside_actions.preparing.len() >= RUNNING_MAX
            {
                continue;
            }
            if let Some(need) = &ready.repository {
                // Not running yet: it does nothing before its checkout stands.
                self.prepare_repository_action(&run, need);
                continue;
            }
            changed = true;
            let run_id = run.id.clone();
            match self.start_outside_action(run, ready, None, now) {
                Some(plan) => plans.push((run_id, plan)),
                None => self.take_back_outside_action(&run_id, now),
            }
        }
        self.settle_wanted_outside_services();
        (plans, changed)
    }

    /// The exact tools of the run's action, its services resolved. `None`
    /// while those are not known. An action whose services are not allowed is
    /// told apart where everything else about it is looked up.
    fn tools_of_outside_action(
        &mut self,
        run: &PlaybookActionRun,
        now: u64,
    ) -> Option<Result<Vec<String>, MissingService>> {
        let (tools, services) = match self.action_subject(run).map(|subject| subject.action) {
            Ok(PlaybookStepAction::Agent(action))
                if self
                    .outside_service_not_allowed(&action.outside_services)
                    .is_none() =>
            {
                (action.tools.clone(), action.outside_services.clone())
            }
            _ => return Some(Ok(Vec::new())),
        };
        self.outside_action_tools(&tools, &services, now)
    }

    fn start_outside_action(
        &mut self,
        run: PlaybookActionRun,
        ready: Ready,
        repository: Option<Arc<RepositoryWork>>,
        now: u64,
    ) -> Option<Box<AgentLaunchPlan>> {
        let answered = run.clone();
        let run_id = run.id.clone();
        let project_id = run.project_id.clone();
        let task_id = run.task_id.clone();
        // Recorded first: without this no agent starts.
        if !self.keep_action_run(PlaybookActionRun {
            state: PlaybookActionState::Running,
            reason: None,
            attempts: run.attempts + 1,
            last_attempt_at_epoch_ms: Some(now),
            unconfirmed: true,
            note: None,
            ..run
        }) {
            return None;
        }
        let agent = self.team_agent(ready.team_agent_id.as_deref());
        let note = AgentRunNote {
            provider: Some(PROVIDER.into()),
            asked: Some(ready.context.instructions.clone()),
            ..AgentRunNote::default()
        };
        self.note_agent_run(&project_id, &run_id, Some(&task_id), agent.as_ref(), note);
        let directory = empty_directory(self.store.state_directory())?;
        let plan = self
            .plan_outside_action(
                &run_id,
                &project_id,
                directory.to_string_lossy().into_owned(),
                ready.selection,
                ready.context,
            )
            .ok()
            .flatten();
        let Some(mut plan) = plan else {
            let _ = termloop_platform::sweep_directory_files(&directory);
            return None;
        };
        self.continue_outside_action(&answered, &mut plan);
        let (session_id, runtime_epoch) = plan.session_identity();
        self.outside_actions.runs.insert(
            run_id.clone(),
            ActingRun {
                run_id,
                session_id,
                runtime_epoch,
                launched_at_epoch_ms: now,
                started: false,
                directory,
                message: ready.message,
                repository,
            },
        );
        Some(Box::new(plan))
    }

    /// Everything an action needs, looked up as it stands now.
    fn ready_outside_action(
        &self,
        run: &PlaybookActionRun,
        tools: Vec<String>,
    ) -> Result<Ready, Obstacle> {
        let subject = self.action_subject(run)?;
        let PlaybookStepAction::Agent(action) = subject.action else {
            return Err(Obstacle::Final(PlaybookActionReason::ActionRemoved));
        };
        if self.outside_tool_not_allowed(&action.tools).is_some()
            || self
                .outside_service_not_allowed(&action.outside_services)
                .is_some()
        {
            return Err(Obstacle::Final(PlaybookActionReason::ToolNotAllowed));
        }
        let selection = self.outside_action_selection(action)?;
        let context = self
            .outside_action_context(run, action, tools, &subject)
            .ok_or(Obstacle::Final(
                PlaybookActionReason::PullRequestUnavailable,
            ))?;
        let repository = action
            .repository
            .then(|| self.repository_need(run, &subject))
            .transpose()?;
        Ok(Ready {
            selection,
            context,
            repository,
            team_agent_id: action.team_agent_id.clone(),
            message: None,
        })
    }

    /// The model it runs with: its Team agent's, else Claude's defaults.
    fn outside_action_selection(
        &self,
        action: &PlaybookAgentAction,
    ) -> Result<AgentLaunchSelection, Obstacle> {
        let unavailable = PlaybookActionReason::AgentUnavailable;
        let Some(id) = &action.team_agent_id else {
            return if self.can_run_playbook_evaluator(PROVIDER) {
                Ok(AgentLaunchSelection::new("default", "plan", "default"))
            } else {
                Err(Obstacle::Wait(unavailable))
            };
        };
        let agent = self
            .effective_team_agents()
            .into_iter()
            .find(|agent| agent.id == *id)
            .ok_or(Obstacle::Final(unavailable))?;
        if agent.provider != PROVIDER {
            return Err(Obstacle::Final(PlaybookActionReason::ProviderUnsupported));
        }
        self.launchable_team_agent(id)
            .map(|(_, selection)| selection)
            .map_err(|_| Obstacle::Wait(unavailable))
    }

    /// What the agent is told. Of the pull request only facts with a strict
    /// form: never its title, description, comments, or branch, which are
    /// whatever its author wrote.
    fn outside_action_context(
        &self,
        run: &PlaybookActionRun,
        action: &PlaybookAgentAction,
        tools: Vec<String>,
        subject: &ActionSubject<'_>,
    ) -> Option<termloop_invocation::OutsideActionContext> {
        let project = self
            .store
            .projects()
            .iter()
            .find(|project| project.id == run.project_id)?;
        let task = self
            .store
            .tasks()
            .iter()
            .find(|task| task.id == run.task_id)?;
        let facts = self.pull_request_facts(subject.link, &subject.repository, subject.number);
        let mut named = vec![task.title.as_str()];
        named.extend(task.branch.as_ref().map(|branch| branch.name.as_str()));
        named.extend(facts.map(|facts| facts.head.name.as_str()));
        Some(termloop_invocation::OutsideActionContext {
            instructions: action.instructions.clone(),
            tools,
            project: project.name.clone(),
            step: subject.step.title.clone(),
            answer: match run.answer {
                PlaybookStepAnswer::Yes => "yes",
                PlaybookStepAnswer::No => "no",
            },
            number: subject.number,
            url: format!(
                "https://github.com/{}/{}/pull/{}",
                subject.repository.owner, subject.repository.name, subject.number
            ),
            target_branch: facts
                .map(|facts| facts.base_branch.clone())
                .filter(|branch| valid_tracked_branch_name(branch)),
            head_commit: run.head_commit.clone(),
            author: facts
                .and_then(|facts| facts.opened_by.as_ref())
                .map(|opener| opener.login.clone())
                .filter(|author| is_github_login(author)),
            tickets: outside_action_tickets(&named),
            recipient: None,
            // Known once its checkout is prepared.
            repository: None,
            earlier: None,
        })
    }

    /// Whether the planned Session may still start: its run is current and
    /// an admin still allows every tool it was planned with.
    pub(crate) fn outside_action_may_start(
        &self,
        run_id: &str,
        session_id: &str,
        runtime_epoch: u64,
        tools: &[String],
    ) -> bool {
        self.outside_actions.runs.get(run_id).is_some_and(|run| {
            run.session_id == session_id && run.runtime_epoch == runtime_epoch && !run.started
        }) && self.outside_run_tools_are_allowed(tools)
            && self
                .store
                .playbook_action_runs()
                .iter()
                .any(|run| run.id == run_id && run.state == PlaybookActionState::Running)
    }

    /// The launch of a run failed. When its process had started all the same,
    /// nobody knows what it did.
    pub fn fail_outside_action_launch(&mut self, run_id: &str, now: u64) {
        let Some(run) = self.outside_actions.runs.get(run_id) else {
            return;
        };
        if run.started {
            self.end_outside_action(run_id, now, |run| {
                run.state = PlaybookActionState::Unclear;
                run.reason = Some(PlaybookActionReason::NoReport);
            });
        } else {
            self.let_go_of_outside_action(run_id);
            self.take_back_outside_action(run_id, now);
        }
    }

    /// Nothing was started for this run: it waits for another start, a few
    /// times at most.
    fn take_back_outside_action(&mut self, run_id: &str, now: u64) {
        let Some(run) = self.running_action(run_id) else {
            return;
        };
        let reason = PlaybookActionReason::AgentCouldNotStart;
        let run = PlaybookActionRun {
            state: PlaybookActionState::Waiting,
            reason: Some(reason),
            unconfirmed: false,
            ..run
        };
        let next = if run.attempts >= STARTS_MAX {
            given_up(run, reason, now)
        } else {
            run
        };
        self.keep_action_run(next);
    }

    /// Ends every run whose agent is gone or whose time is over. Returns
    /// whether any ended.
    pub fn end_finished_outside_actions(&mut self, now: u64) -> bool {
        let over = self
            .outside_actions
            .runs
            .values()
            .filter_map(|run| {
                let gone = run.started && !self.session_runs(&run.session_id, run.runtime_epoch);
                let late = now >= run.deadline();
                (gone || late).then(|| {
                    let reason = if gone {
                        PlaybookActionReason::NoReport
                    } else {
                        PlaybookActionReason::TimedOut
                    };
                    (run.run_id.clone(), run.started, reason)
                })
            })
            .collect::<Vec<_>>();
        for (run_id, started, reason) in &over {
            if *started {
                self.end_outside_action(run_id, now, |run| {
                    run.state = PlaybookActionState::Unclear;
                    run.reason = Some(*reason);
                });
            } else {
                self.fail_outside_action_launch(run_id, now);
            }
        }
        !over.is_empty()
    }

    /// When an agent that acts has to be done, or another start is due, for
    /// the server's scheduler.
    pub fn next_outside_action_due_epoch_ms(&self, now: u64) -> Option<u64> {
        let starts = self
            .store
            .playbook_action_runs()
            .iter()
            .filter(|run| {
                run.kind == PlaybookStepActionKind::Agent
                    && run.state == PlaybookActionState::Waiting
            })
            .map(due_at_epoch_ms)
            // What is due already waits for something else than time.
            .filter(|due| *due > now);
        self.outside_actions
            .runs
            .values()
            .map(ActingRun::deadline)
            .chain(starts)
            .min()
    }

    /// Takes the one report of the caller's own run. The token decides which
    /// run it is; its text is kept as untrusted words for people.
    pub fn report_outside_action(
        &mut self,
        token: &str,
        report: Value,
        now: u64,
    ) -> Result<Value, CoreError> {
        let principal = self.mcp_authorizer.authenticate(token)?;
        let AgentMcpRole::OutsideAction { run_id } = principal.role() else {
            return Err(CoreError::CapabilityDenied);
        };
        let run_id = run_id.clone();
        if !self.outside_actions.runs.get(&run_id).is_some_and(|run| {
            run.session_id == principal.session_id()
                && run.runtime_epoch == principal.runtime_epoch()
                && run.started
                && self.session_runs(&run.session_id, run.runtime_epoch)
        }) {
            return Err(CoreError::CapabilityDenied);
        }
        let report: Report = serde_json::from_value(report)
            .map_err(|_| CoreError::InvalidParams("report".into()))?;
        // Checked first: a report that is refused leaves the run as it is.
        let to = self
            .outside_actions
            .runs
            .get(&run_id)
            .and_then(|run| run.message.as_ref());
        let (message, sent) = match (to, report.outcome) {
            (Some(to), Outcome::Done) => {
                let (message, sent_to, contact) = to.sent(&report.message)?;
                (Some(message), Some((sent_to, contact)))
            }
            (Some(to), Outcome::Failed) => (to.sentence(&report.message), None),
            (None, _) => (outside_action_message(&report.message), None),
        };
        let message = message.ok_or_else(|| CoreError::InvalidParams("message".into()))?;
        let (sent_to, contact) = sent.unzip();
        let to = self
            .outside_actions
            .runs
            .get_mut(&run_id)
            .and_then(|run| run.message.take());
        self.end_outside_action(&run_id, now, |run| {
            run.message = Some(message);
            run.sent_to = sent_to;
            run.unconfirmed = false;
            (run.state, run.reason) = match report.outcome {
                Outcome::Done => (PlaybookActionState::Done, None),
                Outcome::Failed => (
                    PlaybookActionState::Failed,
                    Some(PlaybookActionReason::AgentReportedFailure),
                ),
            };
        });
        if let (Some(to), Some(contact)) = (to, contact) {
            self.keep_message_contact(&run_id, &to, contact);
        }
        Ok(json!({ "content": "Accepted. Stop now." }))
    }

    /// An admin asks for an ended run once more, knowing that it may do the
    /// same a second time.
    pub(crate) fn run_outside_action_again(&mut self, params: Value) -> Result<Value, CoreError> {
        let project_id = required_string(&params, "projectId")?;
        let run_id = required_string(&params, "actionRunId")?;
        let run = self
            .store
            .playbook_action_runs()
            .iter()
            .find(|run| run.id == run_id && run.project_id == project_id)
            .ok_or(CoreError::NotFound)?;
        if run.run_again().is_none() {
            return Err(CoreError::InvalidParams(
                "actionRunId: only an action of an agent that failed or ended unclear can run again"
                    .into(),
            ));
        }
        self.require_change_is_on(&run.task_id)?;
        // One from before its developer was turned on is asked for anew now.
        let asked_at = (!self.action_may_start(run)).then(termloop_platform::current_epoch_ms);
        self.store
            .repeat_playbook_action_run(&self.write_authority, &project_id, &run_id, asked_at)
            .map_err(store_error)?;
        Ok(json!({ "stateRevision": self.store.revision() }))
    }

    fn session_runs(&self, session_id: &str, runtime_epoch: u64) -> bool {
        self.store.sessions().iter().any(|session| {
            session.id == session_id
                && session.runtime_epoch == runtime_epoch
                && session.lifecycle_state == "running"
        })
    }

    fn running_action(&self, run_id: &str) -> Option<PlaybookActionRun> {
        // Its Task or Project may be gone, and its record with it.
        self.store
            .playbook_action_runs()
            .iter()
            .find(|run| run.id == run_id && run.state == PlaybookActionState::Running)
            .cloned()
    }

    fn end_outside_action(
        &mut self,
        run_id: &str,
        now: u64,
        end: impl FnOnce(&mut PlaybookActionRun),
    ) {
        self.let_go_of_outside_action(run_id);
        if let Some(mut run) = self.running_action(run_id) {
            run.finished_at_epoch_ms = Some(now);
            end(&mut run);
            self.keep_action_run(run);
        }
    }

    /// Its Session is then swept like an evaluator's.
    fn let_go_of_outside_action(&mut self, run_id: &str) {
        if let Some(run) = self.outside_actions.runs.remove(run_id) {
            if let Some(repository) = &run.repository {
                repository.close();
            }
            self.mcp_authorizer.remove(&run.session_id);
            self.pending_agent_forks.remove(&run.session_id);
            self.outside_actions.ended.push(run);
        }
    }

    /// Clears up after ended runs whose agent is gone.
    fn forget_ended_outside_actions(&mut self) {
        let (alive, gone) = std::mem::take(&mut self.outside_actions.ended)
            .into_iter()
            .partition::<Vec<_>, _>(|run| {
                self.session_runs(&run.session_id, run.runtime_epoch)
                    || run.repository.as_ref().is_some_and(RepositoryWork::is_used)
            });
        self.outside_actions.ended = alive;
        for run in gone {
            let _ = termloop_platform::sweep_directory_files(&run.directory);
        }
    }
}

impl ActingRun {
    fn deadline(&self) -> u64 {
        self.launched_at_epoch_ms
            .saturating_add(if self.repository.is_some() {
                REPOSITORY_RUN_BOUND_MS
            } else {
                RUN_BOUND_MS
            })
    }
}

/// A GitHub login, a bot's included.
fn is_github_login(value: &str) -> bool {
    let name = value.strip_suffix("[bot]").unwrap_or(value);
    (1..=39).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

#[cfg(test)]
mod tests;
