//! What this server has at work at one moment, for telling what an ended run
//! left behind. A copy, so nothing is looked at under the core lock.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use termloop_domain::{
    AgentRunKind, AgentWorkState, CONTAINER_ASSISTANT_CONVERSATION_ID, ContainerHelpRecord,
    PlaybookFixerOutcome, SessionKind, bounded_excerpt,
};

use crate::runtime::playbook_evaluation::EVALUATOR_TEMPLATE;
use crate::{ContainerRuntime, CoreRuntime};

const TITLE_MAX_BYTES: usize = 320;

/// What a person knows a run by.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RunLabel {
    pub project_id: Option<String>,
    /// Where the list of runs has it.
    pub kind: Option<AgentRunKind>,
    pub id: Option<String>,
    /// The title of its change or work, or the name of its Session. Untrusted.
    pub title: Option<String>,
}

/// One start of an agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentAtWork {
    /// The Session, and what tells this start from its others.
    pub key: String,
    /// `None` while that cannot be told, and once the agent ended.
    pub root_process: Option<u32>,
    /// False once its run is over, even when its process is still there.
    pub at_work: bool,
    pub label: RunLabel,
}

#[derive(Clone, Default)]
pub struct ServerActivity {
    pub agents: Vec<AgentAtWork>,
    /// The runs that may use a container or a checkout.
    pub runs: HashMap<String, RunLabel>,
    /// Since when a run that may make a commit is at work, the oldest one.
    pub oldest_change_run_at: Option<u64>,
    /// Each Project's id and folder.
    pub projects: Vec<(String, PathBuf)>,
    /// `None` when no Project has a run environment, so none is asked.
    pub containers: Option<Arc<ContainerRuntime>>,
}

impl CoreRuntime {
    /// Quick: it reads memory only.
    pub fn server_activity(&self) -> ServerActivity {
        let mut runs = self
            .runs_with_workspace()
            .map(|(run_id, project_id)| {
                let label = RunLabel {
                    project_id: Some(project_id.to_owned()),
                    ..RunLabel::default()
                };
                (run_id.to_owned(), label)
            })
            .collect::<HashMap<_, _>>();
        let unattended = self.unattended_runs();
        for (run_id, label) in unattended.values() {
            if label.id.is_some() {
                runs.insert((*run_id).to_owned(), label.clone());
            }
        }

        let root_processes = self.terminal.root_processes();
        let agents = self
            .store
            .sessions()
            .iter()
            .filter(|session| session.kind == SessionKind::Agent)
            .filter_map(|session| {
                let root_process = root_processes.get(&session.id).copied();
                let running = session.runtime_epoch == self.runtime_epoch
                    && session.lifecycle_state == "running";
                if !running && root_process.is_none() {
                    return None;
                }
                let run = unattended.get(session.id.as_str());
                // Its run may have ended while its agent did not. A parked one
                // belongs to its Task.
                let at_work = session.process.template_ref.as_deref() != Some(EVALUATOR_TEMPLATE)
                    || run.is_some()
                    || self.pending_agent_forks.contains(&session.id)
                    || self.session_is_archive_suspended(&session.id);
                let mut label = run.map(|(_, label)| label.clone()).unwrap_or_default();
                label
                    .project_id
                    .get_or_insert_with(|| session.project_id.clone());
                label.title = label.title.or_else(|| session.name.as_deref().map(title));
                // Once the agent ended, a person may have a shell in its place:
                // what the agent left is not the shell's.
                let shell = if running { "" } else { ":shell" };
                Some(AgentAtWork {
                    key: format!("{}:{}{shell}", session.id, session.runtime_epoch),
                    root_process,
                    at_work,
                    label,
                })
            })
            .collect();

        let fixes = self
            .store
            .playbook_fixer_runs()
            .iter()
            .filter(|run| run.outcome == PlaybookFixerOutcome::InProgress)
            .map(|run| run.started_at_epoch_ms);
        let work = self
            .store
            .agent_work()
            .iter()
            .filter(|work| {
                matches!(
                    work.state,
                    AgentWorkState::Preparing | AgentWorkState::Working
                )
            })
            .map(|work| work.started_at_epoch_ms.unwrap_or(work.created_at_epoch_ms));
        ServerActivity {
            agents,
            runs,
            oldest_change_run_at: fixes.chain(work).min(),
            projects: self
                .store
                .projects()
                .iter()
                .map(|project| (project.id.clone(), PathBuf::from(&project.folder_path)))
                .collect(),
            containers: (!self.store.project_run_environments().is_empty())
                .then(|| self.run_containers())
                .flatten(),
        }
    }

    /// The agents that work at a run, by their Session: what a container is
    /// made for, and what the list of runs has it as.
    pub(crate) fn unattended_runs(&self) -> HashMap<&str, (&str, RunLabel)> {
        let mut unattended = HashMap::new();
        let evaluations = &self.playbook_evaluation.evaluations;
        for (run_id, evaluation) in evaluations {
            unattended.insert(
                evaluation.session_id.as_str(),
                (run_id.as_str(), self.check_label(run_id)),
            );
        }
        for (run_id, session_id) in self.playbook_fixer.sessions() {
            unattended.insert(session_id, (run_id, self.fix_label(run_id)));
        }
        for (run_id, work_id, session_id) in self.agent_work.sessions() {
            unattended.insert(session_id, (run_id, self.work_label(work_id)));
        }
        for (run_id, session_id) in self.outside_actions.sessions() {
            unattended.insert(session_id, (run_id, self.action_label(run_id)));
        }
        for (run_id, session_id) in self.workflow_assistant.sessions() {
            unattended.insert(session_id, (run_id, self.container_help_label(run_id)));
        }
        for (turn_id, session_id) in self.requests.sessions() {
            unattended.insert(session_id, (turn_id, self.request_turn_label(turn_id)));
        }
        if let Some((run_id, session_id)) = self.setup_agent_session() {
            unattended.insert(session_id, (run_id, self.setup_label(run_id)));
        }
        for (run_id, session_id) in self.step_helpers.sessions() {
            unattended.insert(session_id, (run_id, self.step_help_label(run_id)));
        }
        unattended
    }

    fn setup_label(&self, run_id: &str) -> RunLabel {
        let mut setups = self.store.environment_setups().iter();
        setups
            .find(|setup| setup.agent_run.as_ref().is_some_and(|run| run.id == run_id))
            .map(|setup| RunLabel {
                project_id: Some(setup.project_id.clone()),
                kind: Some(AgentRunKind::Setup),
                id: Some(run_id.to_owned()),
                title: None,
            })
            .unwrap_or_default()
    }

    fn step_help_label(&self, run_id: &str) -> RunLabel {
        let mut helps = self.store.step_helps().iter();
        helps
            .find(|help| help.id == run_id)
            .map(|help| RunLabel {
                project_id: Some(help.project_id.clone()),
                kind: Some(AgentRunKind::StepHelp),
                id: Some(run_id.to_owned()),
                title: Some(title(&help.milestone_title)),
            })
            .unwrap_or_default()
    }

    fn check_label(&self, id: &str) -> RunLabel {
        let mut runs = self.store.playbook_evaluations().iter();
        runs.find(|run| run.id == id)
            .map(|run| RunLabel {
                project_id: Some(run.project_id.clone()),
                kind: Some(AgentRunKind::Check),
                id: Some(run.id.clone()),
                title: Some(title(&run.task_title)),
            })
            .unwrap_or_default()
    }

    fn fix_label(&self, id: &str) -> RunLabel {
        let mut runs = self.store.playbook_fixer_runs().iter();
        runs.find(|run| run.id == id)
            .map(|run| RunLabel {
                project_id: Some(run.project_id.clone()),
                kind: Some(AgentRunKind::Fix),
                id: Some(run.id.clone()),
                title: self.title_of_task(&run.task_id),
            })
            .unwrap_or_default()
    }

    fn action_label(&self, id: &str) -> RunLabel {
        let mut runs = self.store.playbook_action_runs().iter();
        runs.find(|run| run.id == id)
            .map(|run| RunLabel {
                project_id: Some(run.project_id.clone()),
                kind: Some(AgentRunKind::Action),
                id: Some(run.id.clone()),
                title: self.title_of_task(&run.task_id),
            })
            .unwrap_or_default()
    }

    /// Nothing for an answer about a workflow, which is in no list.
    fn container_help_label(&self, turn_id: &str) -> RunLabel {
        self.store
            .workflow_assistant_conversation(CONTAINER_ASSISTANT_CONVERSATION_ID)
            .and_then(|conversation| ContainerHelpRecord::of(conversation, 0))
            .filter(|run| run.id == turn_id)
            .map(|run| RunLabel {
                project_id: Some(run.project_id),
                kind: Some(AgentRunKind::ContainerHelp),
                id: Some(run.id),
                title: Some(title(&run.question)),
            })
            .unwrap_or_default()
    }

    fn work_label(&self, id: &str) -> RunLabel {
        let mut runs = self.store.agent_work().iter();
        runs.find(|run| run.id == id)
            .map(|run| RunLabel {
                project_id: Some(run.project_id.clone()),
                kind: Some(AgentRunKind::Work),
                id: Some(run.id.clone()),
                title: Some(title(&run.title)),
            })
            .unwrap_or_default()
    }

    pub(crate) fn title_of_task(&self, task_id: &str) -> Option<String> {
        let mut tasks = self.store.tasks().iter();
        tasks
            .find(|task| task.id == task_id)
            .map(|task| title(&task.title))
    }
}

pub(crate) fn title(text: &str) -> String {
    bounded_excerpt(text, TITLE_MAX_BYTES)
}

#[cfg(test)]
mod tests;
