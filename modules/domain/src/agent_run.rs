//! One run of an agent, whichever record keeps it, and what is noted beside
//! that record so the run can still be told once its agent, step, or Task is
//! gone.

use serde::{Deserialize, Serialize};

use crate::{
    AgentWorkRecord, AgentWorkState, ContainerHelpRecord, EnvironmentSetup, EnvironmentSetupState,
    PLAYBOOK_EVALUATIONS_PER_PROJECT_MAX, PlaybookActionRun, PlaybookEvaluationOutcome,
    PlaybookEvaluationRecord, PlaybookFixerOutcome, PlaybookFixerRunRecord, RequestTurnRecord,
    StepHelpRecord, StepHelpState,
};

/// Runs of one kind a server keeps per Project, the newest.
pub const AGENT_RUNS_PER_KIND_MAX: usize = 2_000;
/// Of these, the ones that left the current state.
pub const PAST_AGENT_RUNS_PER_KIND_MAX: usize =
    AGENT_RUNS_PER_KIND_MAX - PLAYBOOK_EVALUATIONS_PER_PROJECT_MAX;
/// What an agent was asked, as far as it is noted.
pub const AGENT_RUN_ASKED_MAX_BYTES: usize = 4 * 1_024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentRunKind {
    /// It answered a step.
    Check,
    /// It changed a pull request after a no.
    Fix,
    /// It did something outside TermLoop, or opened a pull request whose
    /// request for work is no longer known.
    Action,
    /// It was asked for a change of its own.
    Work,
    /// It took one turn of a request.
    Request,
    /// It answered a message about the container engine.
    ContainerHelp,
    /// It worked out how a Project is built.
    Setup,
    /// It found out how a step is best done.
    StepHelp,
}

/// A run in the record that keeps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentRun<'a> {
    Check(&'a PlaybookEvaluationRecord),
    Fix(&'a PlaybookFixerRunRecord),
    Action(&'a PlaybookActionRun),
    Work(&'a AgentWorkRecord),
    Request(&'a RequestTurnRecord),
    ContainerHelp(&'a ContainerHelpRecord),
    /// A setup with an agent's run.
    Setup(&'a EnvironmentSetup),
    StepHelp(&'a StepHelpRecord),
}

impl<'a> AgentRun<'a> {
    pub fn kind(self) -> AgentRunKind {
        match self {
            Self::Check(_) => AgentRunKind::Check,
            Self::Fix(_) => AgentRunKind::Fix,
            Self::Action(_) => AgentRunKind::Action,
            Self::Work(_) => AgentRunKind::Work,
            Self::Request(_) => AgentRunKind::Request,
            Self::ContainerHelp(_) => AgentRunKind::ContainerHelp,
            Self::Setup(_) => AgentRunKind::Setup,
            Self::StepHelp(_) => AgentRunKind::StepHelp,
        }
    }

    pub fn id(self) -> &'a str {
        match self {
            Self::Check(run) => &run.id,
            Self::Fix(run) => &run.id,
            Self::Action(run) => &run.id,
            Self::Work(run) => &run.id,
            Self::Request(run) => &run.id,
            Self::ContainerHelp(run) => &run.id,
            Self::Setup(run) => run.agent_run.as_ref().map_or("", |run| &run.id),
            Self::StepHelp(run) => &run.id,
        }
    }

    pub fn project_id(self) -> &'a str {
        match self {
            Self::Check(run) => &run.project_id,
            Self::Fix(run) => &run.project_id,
            Self::Action(run) => &run.project_id,
            Self::Work(run) => &run.project_id,
            Self::Request(run) => &run.project_id,
            Self::ContainerHelp(run) => &run.project_id,
            Self::Setup(run) => &run.project_id,
            Self::StepHelp(run) => &run.project_id,
        }
    }

    /// When it started; for work and a request's turn, when it was asked for. It stays the same
    /// for as long as the run does, so lists are ordered by it.
    pub fn at_epoch_ms(self) -> u64 {
        match self {
            Self::Check(run) => run.started_at_epoch_ms,
            Self::Fix(run) => run.started_at_epoch_ms,
            Self::Action(run) => run
                .last_attempt_at_epoch_ms
                .unwrap_or(run.created_at_epoch_ms),
            Self::Work(run) => run.created_at_epoch_ms,
            Self::Request(run) => run.asked_at_epoch_ms,
            Self::ContainerHelp(run) => run.started_at_epoch_ms,
            Self::Setup(run) => run
                .agent_run
                .as_ref()
                .map_or(run.started_at_epoch_ms, |run| run.started_at_epoch_ms),
            Self::StepHelp(run) => run.started_at_epoch_ms,
        }
    }

    pub fn is_over(self) -> bool {
        match self {
            Self::Check(run) => run.outcome != PlaybookEvaluationOutcome::InProgress,
            Self::Fix(run) => run.outcome != PlaybookFixerOutcome::InProgress,
            Self::Action(run) => run.state.is_over(),
            Self::Work(run) => run.state.is_over(),
            Self::Request(run) => run.end.is_some(),
            Self::ContainerHelp(run) => run.state.is_over(),
            Self::Setup(run) => run.state != EnvironmentSetupState::Running,
            Self::StepHelp(run) => run.state != StepHelpState::Running,
        }
    }

    /// Whether it waits for its turn, so no agent runs yet.
    pub fn is_queued(self) -> bool {
        match self {
            Self::Work(run) => run.state == AgentWorkState::Queued,
            Self::Request(run) => run.end.is_none() && run.started_at_epoch_ms.is_none(),
            Self::Check(_)
            | Self::Fix(_)
            | Self::Action(_)
            | Self::ContainerHelp(_)
            | Self::Setup(_)
            | Self::StepHelp(_) => false,
        }
    }

    pub fn is_valid(self) -> bool {
        match self {
            Self::Check(run) => run.is_valid(),
            Self::Fix(run) => run.is_valid(),
            Self::Action(run) => run.is_valid(),
            Self::Work(run) => run.is_valid(),
            Self::Request(run) => run.is_valid(),
            Self::ContainerHelp(run) => run.is_valid(),
            Self::Setup(run) => run.agent_run.is_some() && run.is_valid(),
            Self::StepHelp(run) => run.is_valid(),
        }
    }
}

/// A run that left the current state, whole.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "record", rename_all = "camelCase")]
pub enum PastAgentRun {
    Check(PlaybookEvaluationRecord),
    Fix(PlaybookFixerRunRecord),
    Action(PlaybookActionRun),
    Work(AgentWorkRecord),
    Request(RequestTurnRecord),
    ContainerHelp(ContainerHelpRecord),
    Setup(EnvironmentSetup),
    StepHelp(StepHelpRecord),
}

impl PastAgentRun {
    pub fn run(&self) -> AgentRun<'_> {
        match self {
            Self::Check(run) => AgentRun::Check(run),
            Self::Fix(run) => AgentRun::Fix(run),
            Self::Action(run) => AgentRun::Action(run),
            Self::Work(run) => AgentRun::Work(run),
            Self::Request(run) => AgentRun::Request(run),
            Self::ContainerHelp(run) => AgentRun::ContainerHelp(run),
            Self::Setup(run) => AgentRun::Setup(run),
            Self::StepHelp(run) => AgentRun::StepHelp(run),
        }
    }
}

/// What a run's own record does not say, as it was when the run started or
/// when what it names was deleted. Display text only: nothing is decided from
/// it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AgentRunNote {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_agent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull_request_number: Option<u64>,
    /// The commit it looked at.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The question of its step.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asked: Option<String>,
    /// Set when the Project was not built or tested where it ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unbuilt: Option<crate::RunEnvironmentSource>,
}

impl AgentRunNote {
    /// Adds what `newer` knows; what it does not know stays.
    pub fn update(&mut self, newer: Self) {
        fn take<T>(known: &mut Option<T>, newer: Option<T>) {
            if newer.is_some() {
                *known = newer;
            }
        }
        take(&mut self.team_agent_id, newer.team_agent_id);
        take(&mut self.agent_name, newer.agent_name);
        take(&mut self.provider, newer.provider);
        take(&mut self.model, newer.model);
        take(&mut self.task_title, newer.task_title);
        take(&mut self.pull_request_number, newer.pull_request_number);
        take(&mut self.commit, newer.commit);
        take(&mut self.asked, newer.asked);
        take(&mut self.unbuilt, newer.unbuilt);
    }
}
