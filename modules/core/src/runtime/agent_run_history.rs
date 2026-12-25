//! Every run of an agent as one list, over all Projects.
//!
//! The runs are the records their own features keep; nothing here is stored
//! but notes about what those records do not say. A read joins the runs of the
//! current state with those that left it.

use std::cmp::Reverse;
use std::collections::HashMap;

use serde::Deserialize;
use serde_json::{Value, json};
use termloop_domain::{
    AGENT_RUN_ASKED_MAX_BYTES, AgentRun, AgentRunKind, AgentRunNote, AgentWorkRecord,
    AgentWorkState, CONTAINER_ASSISTANT_CONVERSATION_ID, ContainerHelpRecord,
    EnvironmentSetupFailure, EnvironmentSetupState, PastAgentRun, PlaybookActionRun,
    PlaybookActionState, PlaybookEvaluationOutcome, PlaybookFixerOutcome, PlaybookStepActionKind,
    RequestTurnEnd, RequestTurnRecord, StepHelpState, TEAM_AGENT_PRODUCT_OWNER_ID, TeamAgent,
    WorkflowAssistantFailure, WorkflowAssistantTurnState, bounded_excerpt,
};

use crate::runtime::server_activity::RunLabel;
use crate::runtime::step_trials::action_of;
use crate::{CoreError, CoreRuntime};

const PAGE_DEFAULT: usize = 50;
const PAGE_MAX: usize = 100;
/// Runs that are not over yet, which only the first page has.
const CURRENT_MAX: usize = 100;
/// A name or title in a row. The whole one belongs to what it names.
const ROW_TEXT_MAX_BYTES: usize = 320;
const DETAIL_MAX_BYTES: usize = 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
enum RunResult {
    Running,
    Yes,
    No,
    Waiting,
    Failed,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ListParams {
    project_id: Option<String>,
    team_agent_id: Option<String>,
    task_id: Option<String>,
    result: Option<RunResult>,
    cursor: Option<String>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GetParams {
    project_id: String,
    kind: AgentRunKind,
    id: String,
}

/// Where a run stands in the list, the newest first. It never changes while
/// the run exists, so a page always goes on where the one before it ended.
type Place<'a> = (u64, AgentRunKind, &'a str);

fn place(run: AgentRun<'_>) -> Place<'_> {
    (run.at_epoch_ms(), run.kind(), run.id())
}

pub(crate) fn kind_name(kind: AgentRunKind) -> &'static str {
    match kind {
        AgentRunKind::Check => "check",
        AgentRunKind::Fix => "fix",
        AgentRunKind::Action => "action",
        AgentRunKind::Work => "work",
        AgentRunKind::Request => "request",
        AgentRunKind::ContainerHelp => "containerHelp",
        AgentRunKind::Setup => "setup",
        AgentRunKind::StepHelp => "stepHelp",
    }
}

fn cursor_of((at, kind, id): Place<'_>) -> String {
    format!("{at}:{}:{id}", kind_name(kind))
}

fn parse_cursor(cursor: &str) -> Option<Place<'_>> {
    let mut parts = cursor.splitn(3, ':');
    let at = parts.next()?.parse().ok()?;
    let kind = match parts.next()? {
        "check" => AgentRunKind::Check,
        "fix" => AgentRunKind::Fix,
        "action" => AgentRunKind::Action,
        "work" => AgentRunKind::Work,
        "request" => AgentRunKind::Request,
        "containerHelp" => AgentRunKind::ContainerHelp,
        "setup" => AgentRunKind::Setup,
        "stepHelp" => AgentRunKind::StepHelp,
        _ => return None,
    };
    Some((at, kind, parts.next().filter(|id| !id.is_empty())?))
}

/// How it ended, in the one word a list can be filtered by and in its own.
fn ending(run: AgentRun<'_>) -> (RunResult, &'static str) {
    use RunResult::{Failed, No, Running, Waiting, Yes};
    match run {
        AgentRun::Check(run) => match run.outcome {
            PlaybookEvaluationOutcome::InProgress => (Running, "running"),
            PlaybookEvaluationOutcome::Passed => (Yes, "passed"),
            PlaybookEvaluationOutcome::Waiting => (Waiting, "waiting"),
            PlaybookEvaluationOutcome::Blocked => (No, "blocked"),
            PlaybookEvaluationOutcome::Rewound => (No, "rewound"),
            PlaybookEvaluationOutcome::Failed => (Failed, "failed"),
            PlaybookEvaluationOutcome::Interrupted => (Failed, "interrupted"),
        },
        AgentRun::Fix(run) => match run.outcome {
            PlaybookFixerOutcome::InProgress => (Running, "running"),
            PlaybookFixerOutcome::Pushed => (Yes, "pushed"),
            PlaybookFixerOutcome::NothingPushed => (Failed, "nothingPushed"),
        },
        AgentRun::Action(run) => match run.state {
            PlaybookActionState::Waiting => (Waiting, "queued"),
            PlaybookActionState::Running => (Running, "running"),
            PlaybookActionState::Done if run.pull_request.is_some() => (Yes, "pullRequestOpened"),
            PlaybookActionState::Done if run.kind == PlaybookStepActionKind::PullRequest => {
                (No, "nothingToSubmit")
            }
            PlaybookActionState::Done => (Yes, "done"),
            PlaybookActionState::Failed => (Failed, "failed"),
            PlaybookActionState::Unclear => (Failed, "unclear"),
        },
        AgentRun::Work(run) => match run.state {
            AgentWorkState::Queued => (Waiting, "queued"),
            AgentWorkState::Preparing => (Running, "preparing"),
            AgentWorkState::Working => (Running, "running"),
            AgentWorkState::PushedAndOpened => (Yes, "pullRequestOpened"),
            AgentWorkState::NothingToSubmit => (No, "nothingToSubmit"),
            AgentWorkState::Failed => (Failed, "failed"),
            AgentWorkState::Cancelled => (Failed, "cancelled"),
        },
        // It never says yes or no: whatever it wrote waits for a person.
        AgentRun::Request(run) => match run.end {
            None if run.started_at_epoch_ms.is_none() => (Waiting, "queued"),
            None => (Running, "running"),
            Some(RequestTurnEnd::Asked) => (Waiting, "asked"),
            Some(RequestTurnEnd::Replied) => (Waiting, "replied"),
            Some(RequestTurnEnd::Defined) => (Waiting, "defined"),
            Some(RequestTurnEnd::Failed) => (Failed, "failed"),
            Some(RequestTurnEnd::Cancelled) => (Failed, "cancelled"),
        },
        AgentRun::ContainerHelp(run) => match run.state {
            WorkflowAssistantTurnState::Waiting => (Waiting, "queued"),
            WorkflowAssistantTurnState::Working => (Running, "running"),
            WorkflowAssistantTurnState::Answered => (Yes, "replied"),
            WorkflowAssistantTurnState::Failed => (Failed, "failed"),
            WorkflowAssistantTurnState::Cancelled => (Failed, "cancelled"),
        },
        AgentRun::Setup(run) => match run.state {
            EnvironmentSetupState::Running => (Running, "running"),
            EnvironmentSetupState::Succeeded => (Yes, "done"),
            // For somebody to say the password; the setup goes on then.
            EnvironmentSetupState::Failed
                if run
                    .failure
                    .is_some_and(EnvironmentSetupFailure::is_of_a_registry) =>
            {
                (Waiting, "waiting")
            }
            EnvironmentSetupState::Failed => (Failed, "failed"),
            EnvironmentSetupState::Cancelled => (Failed, "cancelled"),
            EnvironmentSetupState::Interrupted => (Failed, "interrupted"),
        },
        AgentRun::StepHelp(run) => match run.state {
            StepHelpState::Running => (Running, "running"),
            StepHelpState::Succeeded => (Yes, "done"),
            StepHelpState::Failed => (Failed, "failed"),
            StepHelpState::Interrupted => (Failed, "interrupted"),
        },
    }
}

/// Why the agent that knows the container engine gave no answer.
fn help_failure(failure: WorkflowAssistantFailure) -> &'static str {
    match failure {
        WorkflowAssistantFailure::AgentUnavailable => "No agent on this server can answer.",
        WorkflowAssistantFailure::AgentCouldNotStart => "The agent could not start.",
        WorkflowAssistantFailure::SignInMissing => {
            "The agent never began: usually nobody is signed in to its account."
        }
        WorkflowAssistantFailure::AgentStopped => {
            "The agent stopped with an error: usually its sign-in or usage limit."
        }
        WorkflowAssistantFailure::NoAnswer | WorkflowAssistantFailure::ChangesNotCounted => {
            "The agent ended without an answer."
        }
        WorkflowAssistantFailure::ProposalInvalid => {
            "What the agent proposed is not allowed or not possible."
        }
        WorkflowAssistantFailure::TimedOut => "The agent took too long.",
        WorkflowAssistantFailure::ServerRestarted => "The server restarted meanwhile.",
    }
}

/// Why the agent that works out how a Project is built did not manage it.
fn setup_failure(failure: EnvironmentSetupFailure) -> Option<&'static str> {
    use EnvironmentSetupFailure as Failure;
    Some(match failure {
        Failure::RegistryPasswordNeeded => "A package registry wants a password.",
        Failure::RegistryPasswordRejected => "A package registry refuses the saved password.",
        Failure::AgentGaveUp => "The agent found no way that works.",
        Failure::TimedOut => "It took too long.",
        Failure::DiskLimit => "It needed more disk than there is.",
        Failure::ContainerRuntimeUnavailable => "Docker could not be reached.",
        Failure::ConfigurationChanged => "Somebody changed the settings meanwhile.",
        _ => return None,
    })
}

/// Whether an agent was started for this action. A comment has none, and one
/// that shares another change's pull request opened nothing itself.
fn agent_acted(run: &PlaybookActionRun) -> bool {
    match run.kind {
        PlaybookStepActionKind::Comment => false,
        PlaybookStepActionKind::Agent => {
            run.attempts > 0 && run.state != PlaybookActionState::Waiting
        }
        PlaybookStepActionKind::PullRequest => run.work.is_some(),
    }
}

/// Turns whose records the state keeps only in part, put together to be read.
#[derive(Default)]
struct StateTurns {
    requests: Vec<RequestTurnRecord>,
    help: Option<ContainerHelpRecord>,
}

/// One Project's runs, each once.
struct ProjectRuns<'a> {
    runs: HashMap<(AgentRunKind, &'a str), AgentRun<'a>>,
}

impl<'a> ProjectRuns<'a> {
    fn work(&self, id: &str) -> Option<&'a AgentWorkRecord> {
        match self.runs.get(&(AgentRunKind::Work, id))? {
            AgentRun::Work(work) => Some(work),
            _ => None,
        }
    }

    /// The step's action that asked for this work.
    fn asked_by(&self, work: &AgentWorkRecord) -> Option<&'a PlaybookActionRun> {
        let id = work.origin.as_ref()?.action_run_id.as_str();
        match self.runs.get(&(AgentRunKind::Action, id))? {
            AgentRun::Action(action) => Some(action),
            _ => None,
        }
    }

    /// Whether it is a run of an agent, and not one that is listed already: a
    /// pull request a workflow opens is an action and the work it asked for.
    fn is_listed(&self, run: AgentRun<'_>) -> bool {
        match run {
            AgentRun::Action(action) => {
                agent_acted(action)
                    && action
                        .work
                        .as_ref()
                        .is_none_or(|work| self.work(&work.id).is_none())
            }
            _ => true,
        }
    }
}

impl CoreRuntime {
    /// Whether runs are kept for longer than the current state holds them,
    /// which only a server that shows them does.
    pub fn keep_run_history(&mut self, keep: bool) {
        self.store.keep_run_history(&self.write_authority, keep);
    }

    pub(crate) fn note_agent_run(
        &mut self,
        project_id: &str,
        run_id: &str,
        task_id: Option<&str>,
        agent: Option<&TeamAgent>,
        mut note: AgentRunNote,
    ) {
        if !self.store.keeps_run_history() {
            return;
        }
        if let Some(agent) = agent {
            note.team_agent_id = Some(agent.id.clone());
            note.agent_name = Some(agent.name.clone());
            note.provider = Some(agent.provider.clone());
            note.model = agent.model.clone();
        }
        if let Some(task_id) = task_id {
            note.task_title = self.task_title(task_id).map(str::to_owned);
            note.pull_request_number = self.own_pull_request_number(task_id);
        }
        note.asked = note
            .asked
            .filter(|asked| !asked.trim().is_empty())
            .map(|asked| bounded_excerpt(&asked, AGENT_RUN_ASKED_MAX_BYTES));
        self.store
            .note_agent_run(&self.write_authority, project_id, run_id, note);
    }

    fn task_title(&self, task_id: &str) -> Option<&str> {
        let mut tasks = self.store.tasks().iter();
        tasks
            .find(|task| task.id == task_id)
            .map(|task| task.title.as_str())
    }

    /// Runs of the current state count before older ones of the same id.
    /// `turns` are the state's own, of all or only this Project.
    fn project_runs<'a>(&'a self, project_id: &str, turns: &'a StateTurns) -> ProjectRuns<'a> {
        let past = self
            .store
            .project_run_history(project_id)
            .into_iter()
            .flat_map(|history| history.runs().map(PastAgentRun::run));
        let checks = self.store.playbook_evaluations().iter();
        let fixes = self.store.playbook_fixer_runs().iter();
        let actions = self.store.playbook_action_runs().iter();
        let work = self.store.agent_work().iter();
        let setups = self.store.environment_setups().iter();
        let current = checks
            .map(AgentRun::Check)
            .chain(fixes.map(AgentRun::Fix))
            .chain(actions.map(AgentRun::Action))
            .chain(work.map(AgentRun::Work))
            .chain(turns.requests.iter().map(AgentRun::Request))
            .chain(turns.help.iter().map(AgentRun::ContainerHelp))
            .chain(
                setups
                    .filter(|setup| setup.agent_run.is_some())
                    .map(AgentRun::Setup),
            )
            .chain(self.store.step_helps().iter().map(AgentRun::StepHelp))
            .filter(|run| run.project_id() == project_id);
        ProjectRuns {
            runs: past
                .chain(current)
                .map(|run| ((run.kind(), run.id()), run))
                .collect(),
        }
    }

    /// How this run ended or stands, in its own word. `None` for one that is
    /// in no list.
    pub(crate) fn outcome_of_run(&self, label: &RunLabel) -> Option<&'static str> {
        let (project_id, kind, id) = (
            label.project_id.as_ref()?,
            label.kind?,
            label.id.as_deref()?,
        );
        let turns = StateTurns::default();
        let runs = self.project_runs(project_id, &turns);
        runs.runs.get(&(kind, id)).map(|run| ending(*run).1)
    }

    fn turns_of_state(&self, project_id: &str) -> StateTurns {
        StateTurns {
            requests: self.request_turns_of_state(project_id),
            // One that is over is in the history.
            help: self
                .store
                .workflow_assistant_conversation(CONTAINER_ASSISTANT_CONVERSATION_ID)
                .and_then(|conversation| ContainerHelpRecord::of(conversation, 0))
                .filter(|run| !run.state.is_over() && run.project_id == project_id),
        }
    }

    fn run_note(&self, run: AgentRun<'_>) -> Option<&AgentRunNote> {
        self.store
            .project_run_history(run.project_id())?
            .note(run.id())
    }

    fn is_run_of_agent(&self, run: AgentRun<'_>, team_agent_id: &str) -> bool {
        match run {
            AgentRun::Check(run) => run.team_agent_id.as_deref() == Some(team_agent_id),
            AgentRun::Fix(run) => run.team_agent_id == team_agent_id,
            AgentRun::Work(run) => run.team_agent_id == team_agent_id,
            AgentRun::Request(_) => team_agent_id == TEAM_AGENT_PRODUCT_OWNER_ID,
            AgentRun::Action(_)
            | AgentRun::ContainerHelp(_)
            | AgentRun::Setup(_)
            | AgentRun::StepHelp(_) => self
                .run_note(run)
                .is_some_and(|note| note.team_agent_id.as_deref() == Some(team_agent_id)),
        }
    }

    /// Whether it is about this Task, or its pull request became the Task.
    fn is_run_of_task(&self, runs: &ProjectRuns<'_>, run: AgentRun<'_>, task_id: &str) -> bool {
        match run {
            AgentRun::Check(run) => run.task_id == task_id,
            AgentRun::Fix(run) => run.task_id == task_id,
            AgentRun::Action(run) => run.task_id == task_id,
            AgentRun::Work(work) => {
                runs.asked_by(work)
                    .is_some_and(|action| action.task_id == task_id)
                    || self.task_of_agent_work(work) == Some(task_id)
            }
            AgentRun::Request(_)
            | AgentRun::ContainerHelp(_)
            | AgentRun::Setup(_)
            | AgentRun::StepHelp(_) => false,
        }
    }

    /// `agentRun.list` and `agentRun.get`. What agents say and run is for
    /// admins; everybody else sees that a run is at work, and its result.
    pub fn agent_runs(
        &mut self,
        method: &str,
        params: Value,
        for_admin: bool,
    ) -> Result<Value, CoreError> {
        let mut answer = match method {
            "agentRun.list" => self.list_agent_runs(params)?,
            _ => self.get_agent_run(params)?,
        };
        if !for_admin {
            without_what_agents_say(&mut answer);
        }
        Ok(answer)
    }

    fn list_agent_runs(&mut self, params: Value) -> Result<Value, CoreError> {
        let params: ListParams = serde_json::from_value(params)
            .map_err(|_| CoreError::InvalidParams("agent runs".into()))?;
        let after = match &params.cursor {
            Some(cursor) => Some(
                parse_cursor(cursor).ok_or_else(|| CoreError::InvalidParams("cursor".into()))?,
            ),
            None => None,
        };
        let limit = params.limit.unwrap_or(PAGE_DEFAULT).clamp(1, PAGE_MAX);
        let project_ids = match params.project_id {
            Some(id) if self.project_exists(&id) => vec![id],
            Some(_) => return Err(CoreError::NotFound),
            None => {
                let projects = self.store.projects().iter();
                projects.map(|project| project.id.clone()).collect()
            }
        };
        for project_id in &project_ids {
            self.store.read_run_history(project_id);
        }
        let turns = project_ids
            .iter()
            .map(|project_id| self.turns_of_state(project_id))
            .collect::<Vec<_>>();
        let projects = project_ids
            .iter()
            .zip(&turns)
            .map(|(project_id, turns)| self.project_runs(project_id, turns))
            .collect::<Vec<_>>();
        let mut current = Vec::new();
        let mut over = Vec::new();
        for runs in &projects {
            for run in runs.runs.values().copied() {
                let listed = if run.is_over() {
                    after.is_none_or(|after| place(run) < after)
                } else {
                    after.is_none()
                };
                if listed
                    && params.result.is_none_or(|result| ending(run).0 == result)
                    && params
                        .team_agent_id
                        .as_deref()
                        .is_none_or(|id| self.is_run_of_agent(run, id))
                    && runs.is_listed(run)
                    && params
                        .task_id
                        .as_deref()
                        .is_none_or(|id| self.is_run_of_task(runs, run, id))
                {
                    if run.is_over() {
                        over.push((runs, run));
                    } else {
                        current.push((runs, run));
                    }
                }
            }
        }
        let total = after.is_none().then(|| current.len() + over.len());
        // Those at work first, then those that wait for their turn.
        current.sort_by_key(|(_, run)| (run.is_queued(), Reverse(place(*run))));
        current.truncate(CURRENT_MAX);
        over.sort_by_key(|(_, run)| Reverse(place(*run)));
        let more = over.len() > limit;
        over.truncate(limit);
        let rows = |listed: &[(&ProjectRuns<'_>, AgentRun<'_>)]| {
            listed
                .iter()
                .map(|(runs, run)| self.agent_run_row(runs, *run))
                .collect::<Vec<_>>()
        };
        let mut page = json!({"current": rows(&current), "entries": rows(&over)});
        if let Some(total) = total {
            page["total"] = json!(total);
        }
        if let Some((_, last)) = over.last().filter(|_| more) {
            page["nextCursor"] = json!(cursor_of(place(*last)));
        }
        Ok(page)
    }

    /// One run with everything that is recorded about it. What is not, is
    /// left out.
    fn get_agent_run(&mut self, params: Value) -> Result<Value, CoreError> {
        let params: GetParams = serde_json::from_value(params)
            .map_err(|_| CoreError::InvalidParams("agent run".into()))?;
        if !self.project_exists(&params.project_id) {
            return Err(CoreError::NotFound);
        }
        self.store.read_run_history(&params.project_id);
        let turns = self.turns_of_state(&params.project_id);
        let runs = self.project_runs(&params.project_id, &turns);
        let run = runs
            .runs
            .get(&(params.kind, params.id.as_str()))
            .copied()
            .ok_or(CoreError::NotFound)?;
        // An old link to an action leads to the work it asked for.
        let run = match run {
            AgentRun::Action(action) if agent_acted(action) => action
                .work
                .as_ref()
                .and_then(|work| runs.work(&work.id))
                .map_or(run, AgentRun::Work),
            AgentRun::Action(_) => return Err(CoreError::NotFound),
            _ => run,
        };
        let mut detail = self.agent_run_detail(&runs, run);
        detail["run"] = self.agent_run_row(&runs, run);
        Ok(detail)
    }

    fn agent_run_row(&self, runs: &ProjectRuns<'_>, run: AgentRun<'_>) -> Value {
        let note = self.run_note(run);
        let short = |text: &str| bounded_excerpt(text, ROW_TEXT_MAX_BYTES);
        let (_, outcome) = ending(run);
        let unbuilt = note.and_then(|note| note.unbuilt);
        let mut row = json!({
            "id": run.id(),
            "kind": kind_name(run.kind()),
            "projectId": run.project_id(),
            "result": match ending(run).0 {
                RunResult::Running => "running",
                RunResult::Yes => "yes",
                RunResult::No => "no",
                RunResult::Waiting => "waiting",
                RunResult::Failed => "failed",
            },
            "outcome": outcome,
            "atEpochMs": run.at_epoch_ms(),
        });
        let mut set = |name: &str, value: Option<Value>| {
            if let Some(value) = value {
                row[name] = value;
            }
        };
        // What the record itself says comes first, then what was noted.
        let (agent_id, agent_name, provider, model) = match run {
            AgentRun::Check(run) => (
                run.team_agent_id.as_deref(),
                None,
                Some(run.agent_id.as_str()),
                Some(run.model.as_str()),
            ),
            AgentRun::Fix(run) => (
                Some(run.team_agent_id.as_str()),
                Some(run.team_agent_name.as_str()),
                None,
                None,
            ),
            AgentRun::Action(_)
            | AgentRun::ContainerHelp(_)
            | AgentRun::Setup(_)
            | AgentRun::StepHelp(_) => (None, None, None, None),
            AgentRun::Work(run) => (
                Some(run.team_agent_id.as_str()),
                Some(run.team_agent_name.as_str()),
                None,
                None,
            ),
            AgentRun::Request(run) => (
                Some(TEAM_AGENT_PRODUCT_OWNER_ID),
                run.agent_name.as_deref(),
                None,
                None,
            ),
        };
        let agent_id = agent_id.or_else(|| note?.team_agent_id.as_deref());
        let agent = self.team_agent(agent_id);
        // A check from before names were noted has the one its agent has now.
        let agent_name = agent_name
            .or_else(|| note?.agent_name.as_deref())
            .or_else(|| Some(agent.as_ref()?.name.as_str()))
            .map(short);
        // One that did not start yet will run with what its agent has now.
        let upcoming = agent.as_ref().filter(|_| !run.is_over());
        set("teamAgentId", agent_id.map(|id| json!(id)));
        set("agentName", agent_name.map(|name| json!(name)));
        set(
            "provider",
            provider
                .or_else(|| note?.provider.as_deref())
                .or_else(|| Some(upcoming?.provider.as_str()))
                .map(|provider| json!(provider)),
        );
        set(
            "model",
            model
                .or_else(|| note?.model.as_deref())
                .filter(|model| *model != "default")
                .map(|model| json!(model)),
        );
        let (started, finished) = match run {
            AgentRun::Check(run) => (Some(run.started_at_epoch_ms), run.finished_at_epoch_ms),
            AgentRun::Fix(run) => (Some(run.started_at_epoch_ms), run.finished_at_epoch_ms),
            AgentRun::Action(run) => (run.last_attempt_at_epoch_ms, run.finished_at_epoch_ms),
            AgentRun::Work(run) => (run.started_at_epoch_ms, run.finished_at_epoch_ms),
            AgentRun::Request(run) => (run.started_at_epoch_ms, run.finished_at_epoch_ms),
            AgentRun::ContainerHelp(run) => {
                (Some(run.started_at_epoch_ms), run.finished_at_epoch_ms)
            }
            AgentRun::Setup(setup) => (Some(run.at_epoch_ms()), setup.finished_at_epoch_ms),
            AgentRun::StepHelp(run) => (Some(run.started_at_epoch_ms), run.finished_at_epoch_ms),
        };
        set("startedAtEpochMs", started.map(|at| json!(at)));
        set("finishedAtEpochMs", finished.map(|at| json!(at)));
        let task_id = match run {
            AgentRun::Check(run) => Some(run.task_id.as_str()),
            AgentRun::Fix(run) => Some(run.task_id.as_str()),
            AgentRun::Action(run) => Some(run.task_id.as_str()),
            AgentRun::Work(run) => self.task_of_agent_work(run),
            AgentRun::Request(_)
            | AgentRun::ContainerHelp(_)
            | AgentRun::Setup(_)
            | AgentRun::StepHelp(_) => None,
        }
        .filter(|id| self.task_title(id).is_some());
        set("taskId", task_id.map(|id| json!(id)));
        let action = match run {
            AgentRun::Action(run) => run.name.as_deref(),
            AgentRun::Work(run) => runs.asked_by(run).and_then(|action| action.name.as_deref()),
            AgentRun::StepHelp(run) => run.action.and_then(|wanted| {
                let step = self.step_of(&run.project_id, &run.milestone_id)?;
                action_of(step, wanted)?.name()
            }),
            _ => None,
        }
        .filter(|name| !name.trim().is_empty());
        let title = match run {
            AgentRun::Check(run) => Some(run.task_title.as_str()),
            AgentRun::Work(run) => Some(run.title.as_str()),
            AgentRun::Request(run) => Some(run.title.as_str()),
            AgentRun::ContainerHelp(run) => {
                run.question.lines().find(|line| !line.trim().is_empty())
            }
            AgentRun::Setup(_) => None,
            // It may learn an action of the step, and not how to answer it.
            AgentRun::StepHelp(run) => action.or(Some(run.milestone_title.as_str())),
            AgentRun::Fix(_) | AgentRun::Action(_) => note
                .and_then(|note| note.task_title.as_deref())
                .or_else(|| self.task_title(task_id?)),
        };
        set("title", title.map(|title| json!(short(title))));
        let pull_request = match run {
            AgentRun::Work(run) => run.pull_request_number,
            AgentRun::Check(run) => run.pull_request_number,
            AgentRun::Fix(_)
            | AgentRun::Action(_)
            | AgentRun::Request(_)
            | AgentRun::ContainerHelp(_)
            | AgentRun::Setup(_)
            | AgentRun::StepHelp(_) => None,
        };
        set(
            "pullRequestNumber",
            pull_request
                .or_else(|| note?.pull_request_number)
                .or_else(|| self.own_pull_request_number(task_id?))
                .map(|number| json!(number)),
        );
        let step = match run {
            AgentRun::Check(run) => Some(run.milestone_title.as_str()),
            AgentRun::Fix(run) => Some(run.milestone_title.as_str()),
            AgentRun::Action(run) => Some(run.milestone_title.as_str()),
            AgentRun::Work(run) => run
                .origin
                .as_ref()
                .map(|origin| origin.milestone_title.as_str()),
            AgentRun::StepHelp(run) => Some(run.milestone_title.as_str()),
            AgentRun::Request(_) | AgentRun::ContainerHelp(_) | AgentRun::Setup(_) => None,
        };
        set("stepTitle", step.map(|step| json!(short(step))));
        set("actionName", action.map(|name| json!(short(name))));
        // Of these the answer counts, unlike of one that is only shown.
        let is_first = match run {
            AgentRun::Check(run) => self.is_first_run(run),
            AgentRun::Action(run) => self.is_first_action(run),
            AgentRun::Work(run) => runs
                .asked_by(run)
                .is_some_and(|action| self.is_first_action(action)),
            _ => false,
        };
        let trial = match run {
            AgentRun::Check(run) => run.trial,
            AgentRun::Action(run) => run.trial,
            AgentRun::Work(run) => runs.asked_by(run).is_some_and(|action| action.trial),
            _ => false,
        };
        if trial {
            set("trial", Some(json!(true)));
        }
        if is_first {
            set("first", Some(json!(true)));
        }
        set("now", self.run_now(run));
        set("unbuilt", unbuilt.map(|level| json!(level)));
        if let AgentRun::Work(work) = run {
            set("workState", Some(json!(work.state)));
        }
        if let AgentRun::Request(turn) = run {
            set("requestId", Some(json!(turn.request_id)));
            set("channelName", Some(json!(turn.channel_name)));
            set("requestFailure", turn.failure.map(|failure| json!(failure)));
        }
        row
    }

    fn agent_run_detail(&self, runs: &ProjectRuns<'_>, run: AgentRun<'_>) -> Value {
        let note = self.run_note(run);
        let mut detail = json!({});
        let mut set = |name: &str, value: Value| {
            if !value.is_null() && value != "" && value != json!([]) {
                detail[name] = value;
            }
        };
        set("asked", json!(note.and_then(|note| note.asked.as_ref())));
        set("commit", json!(note.and_then(|note| note.commit.as_ref())));
        match run {
            AgentRun::Check(run) => {
                set("evidence", json!(run.evidence));
                set("criteria", json!(run.criteria));
                set("commands", json!(run.commands));
                if run.reading_only {
                    set("readingOnly", json!(true));
                }
                if let Some(exit) = &run.exit_taken {
                    set("exitTaken", json!(exit));
                }
            }
            AgentRun::Fix(run) => {
                set("commit", json!(run.head_commit));
                set("pushedCommit", json!(run.pushed_commit));
                set("attempt", json!(run.attempt));
                set("summary", json!(run.summary));
                set("detail", json!(run.reason));
                set("commands", json!(run.commands));
            }
            AgentRun::Action(run) => {
                set("commit", json!(run.head_commit));
                set("answer", json!(run.answer));
                set("summary", json!(run.message));
                set("actionReason", json!(run.reason));
            }
            AgentRun::Work(work) => {
                // A step's own words are for whoever may read the workflow,
                // as in the list of work.
                let row = self.project_agent_work(work);
                if work.origin.is_none() {
                    set("asked", json!(work.instructions));
                    set("requestedBy", json!(work.requested_by));
                    set("source", json!(work.source));
                }
                set("commit", json!(work.base_commit));
                set("commands", row["commands"].clone());
                set("workflow", row["workflow"].clone());
                set("waitReason", row["waitReason"].clone());
                set(
                    "answer",
                    json!(work.origin.as_ref().map(|origin| origin.answer)),
                );
                set("pushedCommit", json!(work.pushed_commit));
                set("branch", json!(work.branch));
                set("baseBranch", json!(work.base_branch));
                set("summary", json!(work.summary));
                set("detail", json!(work.detail));
                set("failure", json!(work.failure));
                set("finding", json!(work.finding));
                if let Some(action) = runs.asked_by(work)
                    && self.task_title(&action.task_id).is_some()
                {
                    set("askedByTaskId", json!(action.task_id));
                }
            }
            AgentRun::Request(turn) => set("conversation", json!(turn.conversation)),
            AgentRun::ContainerHelp(run) => {
                let short = |text: &String| bounded_excerpt(text, DETAIL_MAX_BYTES);
                set("asked", json!(run.question));
                set("summary", json!(run.answer.as_ref().map(short)));
                set("detail", json!(run.failure.map(help_failure)));
            }
            AgentRun::Setup(setup) => {
                let commands = setup.agent_run.as_ref().and_then(|run| run.commands);
                set("commands", json!(commands));
                set("detail", json!(setup.failure.and_then(setup_failure)));
            }
            AgentRun::StepHelp(run) => {
                set("commands", json!(run.commands));
                set("detail", json!(run.detail));
            }
        }
        if detail.get("commands").is_none()
            && let Some(commands) = self.commands_so_far(run)
        {
            detail["commands"] = json!(commands);
        }
        if let Some(activity) = self.run_activity(run) {
            detail["activity"] = json!(activity);
        }
        detail
    }
}

fn without_what_agents_say(answer: &mut Value) {
    let hide = |run: &mut Value| {
        if let Some(now) = run.get_mut("now").and_then(Value::as_object_mut) {
            for said in ["command", "server", "tool"] {
                now.remove(said);
            }
        }
    };
    if let Some(answer) = answer.as_object_mut() {
        answer.remove("activity");
    }
    for list in ["current", "entries"] {
        let runs = answer.get_mut(list).and_then(Value::as_array_mut);
        runs.into_iter().flatten().for_each(hide);
    }
    answer.get_mut("run").into_iter().for_each(hide);
}

#[cfg(test)]
mod tests;
