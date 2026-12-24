//! The agent's turns. Each is one run: its checkout is prepared outside the
//! core lock, its agent starts there, answers with one tool call, and leaves.
//!
//! The next turn continues the same provider conversation and is told only
//! what is new. The provider finds a conversation only from the directory it
//! began in, so a request keeps its workspace for good and waits for it when
//! another request reads there. When the conversation cannot be continued, a
//! new one reads the thread instead, once, without anyone doing anything.
//!
//! Which run works on a turn is in memory: no run outlives the daemon.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use termloop_domain::{
    REQUEST_CONVERSATION_TURNS_MAX, REQUEST_RUNNING_MAX, RequestAuthor, RequestConversation,
    RequestFailure, RequestMessage, RequestRecord, RequestState, ResumeRef, TaskSourceProvider,
};
use termloop_gitio::{GitRunner, HeadState};
use termloop_invocation::{ProductOwnerCheckout, ProductOwnerContext, ProductOwnerMessage};

use crate::runtime::playbook_evaluation::unattended::EVALUATOR_START_BOUND_MS;
use crate::runtime::playbook_evaluation::workspace::{
    EVALUATION_WORKSPACES_PER_PROJECT, EvaluationCommit, EvaluationWorkspaceFailure,
    EvaluationWorkspaceProvider, EvaluationWorkspaceRequest,
};
use crate::session_launch::{AgentLaunchPlan, PRODUCT_OWNER_PROVIDER, ProductOwnerLaunch};
use crate::{CoreError, CoreRuntime};

/// How long one turn may take.
const TURN_BOUND_MS: u64 = 10 * 60 * 1_000;
/// How long an agent that answered gets to finish by itself, so that its
/// conversation is complete when it is continued.
pub(super) const LEAVING_BOUND_MS: u64 = 30_000;
/// How soon to look again whether a stopped agent's Session is gone.
const GONE_RECHECK_MS: u64 = 1_000;

/// The places of a Project's worktrees that requests read in. They come after
/// the evaluators' ones.
pub(crate) const REQUEST_WORKSPACES: std::ops::Range<usize> =
    EVALUATION_WORKSPACES_PER_PROJECT..EVALUATION_WORKSPACES_PER_PROJECT + REQUEST_RUNNING_MAX;

#[derive(Default)]
pub(crate) struct RequestRuntime {
    /// By turn. One stays until its Session is gone, so that nobody else
    /// uses its workspace or conversation before.
    pub(super) runs: HashMap<String, RequestRun>,
}

pub(super) struct RequestRun {
    pub(super) request_id: String,
    project_id: String,
    workspace: Option<usize>,
    launched_at_epoch_ms: u64,
    /// Since when it is no longer waiting, its checkout included.
    pub(super) started_at_epoch_ms: u64,
    pub(super) phase: Phase,
    /// Set once its checkout is ready.
    pub(super) agent: Option<RunningAgent>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    /// Its checkout is being prepared, which cannot be stopped.
    Preparing {
        is_over: bool,
    },
    Working,
    /// It answered and may finish until then.
    Leaving {
        until_epoch_ms: u64,
    },
    /// Its Session is to be removed.
    Over,
}

pub(super) struct RunningAgent {
    pub(super) session_id: String,
    pub(super) runtime_epoch: u64,
    /// It showed a sign of work.
    pub(super) started: bool,
    exit_code: Option<u32>,
    /// How many messages it was given.
    pub(super) given: usize,
    pub(super) continues: bool,
    /// It took over from an agent whose conversation could not go on.
    pub(super) started_over: bool,
    /// What its conversation is once it answered.
    pub(super) conversation: Option<RequestConversation>,
}

impl RequestRuntime {
    pub(crate) fn has_session(&self, session_id: &str) -> bool {
        self.sessions().any(|(_, known)| known == session_id)
    }

    /// Those of turns that are not over.
    pub(crate) fn sessions(&self) -> impl Iterator<Item = (&str, &str)> {
        self.runs
            .iter()
            .filter(|(_, run)| run.phase != Phase::Over)
            .filter_map(|(turn_id, run)| {
                Some((turn_id.as_str(), run.agent.as_ref()?.session_id.as_str()))
            })
    }

    fn agents(&mut self) -> impl Iterator<Item = &mut RunningAgent> {
        self.runs.values_mut().filter_map(|run| run.agent.as_mut())
    }
}

/// The checkout of one turn, to be prepared without the core lock.
pub struct RequestPreparation {
    turn_id: String,
    place: Place,
}

enum Place {
    /// A workspace of its own at the newest commit of `branch`.
    OwnCheckout {
        provider: Arc<dyn EvaluationWorkspaceProvider>,
        request: Box<EvaluationWorkspaceRequest>,
        branch: String,
    },
    /// The Project's own checkout, however old it is.
    ProjectFolder(PathBuf),
}

/// Where the agent reads.
pub struct PreparedRequestCheckout {
    directory: String,
    commit: Option<String>,
    newest_of: Option<String>,
}

impl RequestPreparation {
    pub fn turn_id(&self) -> &str {
        &self.turn_id
    }

    /// Blocking: Git, network, and disk.
    pub fn prepare(self) -> Result<PreparedRequestCheckout, EvaluationWorkspaceFailure> {
        match self.place {
            Place::OwnCheckout {
                provider,
                request,
                branch,
            } => {
                let workspace = provider.prepare(&request)?;
                Ok(PreparedRequestCheckout {
                    directory: workspace.directory,
                    commit: Some(workspace.commit),
                    newest_of: Some(branch),
                })
            }
            Place::ProjectFolder(folder) => {
                // Only told to the agent, so not knowing it stops nothing.
                let head = GitRunner::discover()
                    .and_then(|runner| runner.inspect_repository(&folder))
                    .map(|repository| repository.head);
                let commit = match head {
                    Ok(HeadState::Attached { oid, .. } | HeadState::Detached { oid }) => {
                        String::from_utf8(oid.as_bytes().to_vec()).ok()
                    }
                    Ok(HeadState::Unborn { .. }) | Err(_) => None,
                };
                Ok(PreparedRequestCheckout {
                    directory: folder
                        .to_str()
                        .ok_or(EvaluationWorkspaceFailure::RepositoryUnavailable)?
                        .to_owned(),
                    commit,
                    newest_of: None,
                })
            }
        }
    }
}

impl CoreRuntime {
    /// Starts the turns whose time it is, oldest first. Returns the checkouts
    /// to prepare and whether anything a client shows changed.
    pub fn plan_due_requests(&mut self, now: u64) -> (Vec<RequestPreparation>, bool) {
        let mut waiting = self
            .store
            .requests()
            .iter()
            .filter(|request| request.state == RequestState::WaitingForAgent)
            .filter_map(|request| {
                let turn = request.turn.as_ref()?;
                Some((turn.asked_at_epoch_ms, request.id.clone()))
            })
            .collect::<Vec<_>>();
        waiting.sort();
        let mut preparations = Vec::new();
        let mut changed = false;
        for (_, request_id) in waiting {
            if self.requests.runs.len() >= REQUEST_RUNNING_MAX {
                break;
            }
            // Its last agent is still leaving.
            if self
                .requests
                .runs
                .values()
                .any(|run| run.request_id == request_id)
            {
                continue;
            }
            let Some(request) = self.store.request(&request_id).cloned() else {
                continue;
            };
            if self.product_owner().is_none() {
                self.fail_request(&request_id, RequestFailure::AgentUnavailable, None, now);
                changed = true;
                continue;
            }
            match self.start_request_turn(request, now) {
                Ok(Some(preparation)) => preparations.push(preparation),
                Ok(None) => continue,
                Err(_) => {
                    self.fail_request(&request_id, RequestFailure::AgentCouldNotStart, None, now);
                }
            }
            changed = true;
        }
        (preparations, changed)
    }

    /// `None` while another request reads in this one's workspace.
    fn start_request_turn(
        &mut self,
        mut request: RequestRecord,
        now: u64,
    ) -> Result<Option<RequestPreparation>, CoreError> {
        let folder = self
            .store
            .projects()
            .iter()
            .find(|project| project.id == request.project_id)
            .map(|project| PathBuf::from(&project.folder_path))
            .ok_or(CoreError::NotFound)?;
        let turn_id = request
            .turn
            .as_ref()
            .map(|turn| turn.id.clone())
            .ok_or(CoreError::NotFound)?;
        let provider = self.evaluation_workspace_provider();
        let place = match provider.zip(self.request_branch(&request.project_id)) {
            None => Place::ProjectFolder(folder),
            Some((provider, branch)) => {
                let Some(slot) = self.request_workspace(&request) else {
                    return Ok(None);
                };
                request.workspace = Some(slot);
                Place::OwnCheckout {
                    provider,
                    request: Box::new(EvaluationWorkspaceRequest {
                        run_id: turn_id.clone(),
                        project_id: request.project_id.clone(),
                        slot,
                        project_folder: folder,
                        repository: None,
                        pull_request_number: None,
                        commit: EvaluationCommit::Landed {
                            branch: branch.clone(),
                            commit: None,
                            change: None,
                        },
                        tracked_branches: vec![branch.clone()],
                        merged_as: None,
                        known_bases: Vec::new(),
                    }),
                    branch,
                }
            }
        };
        request.state = RequestState::Working;
        let run = RequestRun {
            request_id: request.id.clone(),
            project_id: request.project_id.clone(),
            workspace: request.workspace,
            launched_at_epoch_ms: now,
            started_at_epoch_ms: now,
            phase: Phase::Preparing { is_over: false },
            agent: None,
        };
        let project_id = request.project_id.clone();
        self.keep_request(request)?;
        self.requests.runs.insert(turn_id.clone(), run);
        self.note_request_turn(&project_id, &turn_id, None);
        Ok(Some(RequestPreparation { turn_id, place }))
    }

    /// The first branch the Project follows on GitHub.
    fn request_branch(&self, project_id: &str) -> Option<String> {
        self.store
            .task_source_configurations()
            .iter()
            .filter(|source| {
                source.project_id == project_id
                    && source.enabled
                    && source.provider == TaskSourceProvider::GithubPullRequests
            })
            .find_map(|source| source.tracked_branches.first().cloned())
    }

    /// The request's own workspace, or a free one for its first turn. They
    /// come after the evaluators' ones, which this never touches.
    fn request_workspace(&self, request: &RequestRecord) -> Option<usize> {
        let is_free = |slot: &usize| {
            !self
                .requests
                .runs
                .values()
                .any(|run| run.project_id == request.project_id && run.workspace == Some(*slot))
        };
        match request.workspace {
            Some(slot) => Some(slot).filter(is_free),
            None => REQUEST_WORKSPACES.clone().find(is_free),
        }
    }

    /// Plans the agent of a prepared turn. `None` when the turn ended
    /// meanwhile, or ends here.
    pub fn settle_request_preparation(
        &mut self,
        turn_id: &str,
        prepared: Result<PreparedRequestCheckout, EvaluationWorkspaceFailure>,
        now: u64,
    ) -> Option<Box<AgentLaunchPlan>> {
        let run = self.requests.runs.get(turn_id)?;
        let request_id = run.request_id.clone();
        if run.phase != (Phase::Preparing { is_over: false }) {
            self.requests.runs.remove(turn_id);
            return None;
        }
        let checkout = match prepared {
            Ok(checkout) => checkout,
            Err(failure) => {
                let (problem, action) = failure.explanation();
                self.fail_request(
                    &request_id,
                    RequestFailure::AgentCouldNotStart,
                    Some(format!("{problem}. {action}.")),
                    now,
                );
                self.requests.runs.remove(turn_id);
                return None;
            }
        };
        let project_id = run.project_id.clone();
        let commit = checkout.commit.clone();
        let planned = self.plan_request_agent(turn_id, &request_id, checkout);
        let Some((plan, agent)) = planned else {
            self.fail_request(&request_id, RequestFailure::AgentCouldNotStart, None, now);
            self.requests.runs.remove(turn_id);
            return None;
        };
        if let Some(run) = self.requests.runs.get_mut(turn_id) {
            run.agent = Some(agent);
            run.phase = Phase::Working;
            run.launched_at_epoch_ms = now;
        }
        self.note_request_turn(&project_id, turn_id, commit);
        Some(Box::new(plan))
    }

    fn plan_request_agent(
        &self,
        turn_id: &str,
        request_id: &str,
        checkout: PreparedRequestCheckout,
    ) -> Option<(AgentLaunchPlan, RunningAgent)> {
        let request = self.store.request(request_id)?;
        let (agent, selection) = self.product_owner()?;
        let account_id = self
            .resolve_agent_account(PRODUCT_OWNER_PROVIDER, selection.account_id.as_deref())
            .ok()?
            .map(|account| account.account_id);
        let continued = request.conversation.as_ref().filter(|conversation| {
            conversation.directory == checkout.directory
                && conversation.account_id == account_id
                && conversation.turns < REQUEST_CONVERSATION_TURNS_MAX
        });
        let messages = match continued {
            Some(_) => request
                .unanswered()
                .map(|message| told(request, message))
                .collect(),
            None => request
                .messages
                .iter()
                .map(|message| told(request, message))
                .collect(),
        };
        let launch = ProductOwnerLaunch {
            context: ProductOwnerContext {
                agent_name: agent.name,
                agent_instructions: agent.instructions,
                checkout: ProductOwnerCheckout {
                    commit: checkout.commit.clone(),
                    newest_of: checkout.newest_of,
                    previous_commit: continued.and_then(|known| known.commit.clone()),
                },
                definition_stands: request.open_definition().is_some(),
                messages,
            },
            continues: continued.map(|known| known.reference.clone()),
        };
        let plan = self
            .plan_product_owner(
                turn_id,
                &request.project_id,
                checkout.directory.clone(),
                selection,
                launch,
            )
            .ok()
            .flatten()?;
        let (session_id, runtime_epoch) = plan.session_identity();
        let agent = RunningAgent {
            session_id,
            runtime_epoch,
            started: false,
            exit_code: None,
            given: request.messages.len(),
            continues: continued.is_some(),
            started_over: continued.is_none() && request.answered > 0,
            conversation: plan
                .conversation_reference()
                .map(|reference| RequestConversation {
                    reference: reference.clone(),
                    account_id,
                    directory: checkout.directory,
                    commit: checkout.commit,
                    turns: continued.map_or(0, |known| known.turns) + 1,
                }),
        };
        Some((plan, agent))
    }

    pub(crate) fn request_turn_may_start(&self, turn_id: &str, session_id: &str) -> bool {
        self.requests.runs.get(turn_id).is_some_and(|run| {
            run.phase == Phase::Working
                && run
                    .agent
                    .as_ref()
                    .is_some_and(|agent| agent.session_id == session_id)
        })
    }

    pub fn fail_request_launch(&mut self, turn_id: &str, now: u64) {
        if self
            .requests
            .runs
            .get(turn_id)
            .is_some_and(|run| run.phase == Phase::Working)
        {
            self.end_request_run(turn_id, RequestFailure::AgentCouldNotStart, None, now);
        }
    }

    /// Ends every turn whose agent is gone or whose time is over, and lets go
    /// of those whose Session is gone too. Returns whether a client sees any
    /// of it.
    pub fn end_finished_requests(&mut self, now: u64) -> bool {
        let mut ended = Vec::new();
        let mut gone = Vec::new();
        for (turn_id, run) in &self.requests.runs {
            let Some(agent) = &run.agent else { continue };
            let session = self
                .store
                .sessions()
                .iter()
                .find(|session| session.id == agent.session_id);
            let exited = session.is_some_and(|session| {
                session.lifecycle_state != "running" || session.runtime_epoch != agent.runtime_epoch
            });
            match run.phase {
                Phase::Preparing { .. } => {}
                Phase::Working => {
                    let failure = if exited && agent.exit_code.is_some_and(|code| code != 0) {
                        RequestFailure::AgentStopped
                    } else if exited || !self.project_exists(&run.project_id) {
                        RequestFailure::NoAnswer
                    } else if !agent.started && now >= run.start_bound() {
                        RequestFailure::SignInMissing
                    } else if now >= run.deadline() {
                        RequestFailure::TimedOut
                    } else {
                        continue;
                    };
                    ended.push((turn_id.clone(), failure));
                }
                Phase::Leaving { until_epoch_ms } if exited || now >= until_epoch_ms => {
                    gone.push((turn_id.clone(), false));
                }
                Phase::Leaving { .. } => {}
                Phase::Over => {
                    if session.is_none()
                        && !self
                            .terminal
                            .contains_session(&agent.session_id)
                            .unwrap_or(true)
                    {
                        gone.push((turn_id.clone(), true));
                    }
                }
            }
        }
        for (turn_id, session_is_gone) in gone {
            if session_is_gone {
                self.requests.runs.remove(&turn_id);
            } else {
                self.let_go_of_request_run(&turn_id);
            }
        }
        let any = !ended.is_empty();
        for (turn_id, failure) in ended {
            self.end_request_run(&turn_id, failure, None, now);
        }
        any
    }

    /// Drops what two weeks after a request's end nobody continues.
    pub fn forget_old_request_conversations(&mut self, now: u64) -> Result<(), CoreError> {
        self.store
            .forget_old_request_conversations(&self.write_authority, now)
            .map_err(crate::store_error)
    }

    /// When to look at the turns again, for the server's scheduler.
    pub fn next_request_due_epoch_ms(&self, now: u64) -> Option<u64> {
        self.requests
            .runs
            .values()
            .filter_map(|run| match run.phase {
                Phase::Preparing { .. } => None,
                Phase::Working if run.agent.as_ref().is_some_and(|agent| agent.started) => {
                    Some(run.deadline())
                }
                Phase::Working => Some(run.start_bound()),
                Phase::Leaving { until_epoch_ms } => Some(until_epoch_ms),
                Phase::Over => Some(now.saturating_add(GONE_RECHECK_MS)),
            })
            .min()
    }

    pub(crate) fn observe_request_turn(
        &mut self,
        session_id: &str,
        runtime_epoch: u64,
        state: termloop_agents::AgentState,
    ) {
        if !crate::turn_is_running(state) {
            return;
        }
        for agent in self.requests.agents() {
            agent.started |= agent.session_id == session_id && agent.runtime_epoch == runtime_epoch;
        }
    }

    pub(crate) fn note_request_exit(
        &mut self,
        session_id: &str,
        runtime_epoch: u64,
        exit_code: u32,
    ) {
        for agent in self.requests.agents() {
            if agent.session_id == session_id && agent.runtime_epoch == runtime_epoch {
                agent.exit_code = Some(exit_code);
            }
        }
    }

    /// Ends a turn without an answer. One that continued an earlier
    /// conversation and is simply gone waits again, for an agent that starts
    /// over; anything else fails the request.
    pub(super) fn end_request_run(
        &mut self,
        turn_id: &str,
        failure: RequestFailure,
        detail: Option<String>,
        now: u64,
    ) {
        let Some(run) = self.requests.runs.get(turn_id) else {
            return;
        };
        let request_id = run.request_id.clone();
        let continued = run.agent.as_ref().is_some_and(|agent| agent.continues);
        // An answer that broke the rules, or took too long, is no sign of a
        // lost conversation.
        let starts_over =
            continued && detail.is_none() && !matches!(failure, RequestFailure::TimedOut);
        if !starts_over {
            self.fail_request(&request_id, failure, detail, now);
        } else if let Some(mut request) = self.store.request(&request_id).cloned()
            && request.state == RequestState::Working
        {
            request.state = RequestState::WaitingForAgent;
            request.conversation = None;
            // A write that fails leaves it to the next restart.
            let _ = self.keep_request(request);
        }
        self.let_go_of_request_run(turn_id);
    }

    /// Stops whatever works on a request that ended.
    pub(super) fn stop_request_run(&mut self, request_id: &str) {
        let turns = self
            .requests
            .runs
            .iter()
            .filter(|(_, run)| run.request_id == request_id)
            .map(|(turn_id, _)| turn_id.clone())
            .collect::<Vec<_>>();
        for turn_id in turns {
            self.let_go_of_request_run(&turn_id);
        }
    }

    /// Its Session is then swept like an evaluator's.
    fn let_go_of_request_run(&mut self, turn_id: &str) {
        let Some(run) = self.requests.runs.get_mut(turn_id) else {
            return;
        };
        let Some(agent) = &run.agent else {
            run.phase = Phase::Preparing { is_over: true };
            return;
        };
        run.phase = Phase::Over;
        self.mcp_authorizer.remove(&agent.session_id);
        self.pending_agent_forks.remove(&agent.session_id);
    }

    /// While its run is still known, so that it is told when the turn started.
    fn fail_request(
        &mut self,
        request_id: &str,
        failure: RequestFailure,
        detail: Option<String>,
        now: u64,
    ) {
        // Its Project may be gone, and the request with it.
        if let Some(mut request) = self.store.request(request_id).cloned()
            && request.state.is_the_agents()
        {
            let mut turn = self.current_request_turn(&request);
            if let Some(turn) = &mut turn {
                turn.failed(failure, now);
            }
            request.fail(
                failure,
                detail,
                termloop_platform::generate_opaque_id(),
                now,
            );
            let _ = self.keep_request_after_turn(request, turn);
        }
    }

    /// The provider conversation as the Session last reported it.
    pub(super) fn reported_conversation(&self, session_id: &str) -> Option<ResumeRef> {
        self.store
            .sessions()
            .iter()
            .find(|session| session.id == session_id)?
            .resume_ref
            .clone()
    }
}

fn told(request: &RequestRecord, message: &RequestMessage) -> ProductOwnerMessage {
    ProductOwnerMessage {
        from: match &message.author {
            RequestAuthor::Person { person } => person.name.clone(),
            RequestAuthor::Agent { name } => name.clone(),
        },
        is_the_agents: !message.is_from_a_person(),
        before_the_request: message.before_the_request,
        text: message.text.clone(),
        questions: message.questions.clone(),
        definition: request
            .definition
            .as_ref()
            .filter(|definition| message.definition_id.as_ref() == Some(&definition.id))
            .cloned(),
    }
}

impl RequestRun {
    fn start_bound(&self) -> u64 {
        self.launched_at_epoch_ms
            .saturating_add(EVALUATOR_START_BOUND_MS)
    }

    fn deadline(&self) -> u64 {
        self.launched_at_epoch_ms.saturating_add(TURN_BOUND_MS)
    }
}
