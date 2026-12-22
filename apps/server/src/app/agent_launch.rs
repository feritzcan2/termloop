use std::collections::VecDeque;

use serde_json::Value;
use termloop_core::{AgentLaunchPlan, CoreError, CoreRuntime};
use termloop_terminal::{TerminalEvent, TerminalService};
use tokio::sync::broadcast::error::RecvError;
use tokio::time::{Duration, Instant};

use super::AppState;
use super::gates::{
    AGENT_RESUME_ATTEMPT_TIMEOUT, FairObservationGate, FairObservationPermit, ObservationPriority,
};
use super::invalidation::{CommittedSessionMutation, finish_session_mutation};

#[cfg(test)]
mod tests;

const LAUNCH_OBSERVATION_TIMEOUT: Duration = Duration::from_secs(8);
const STARTUP_CURSOR_QUERY_WINDOW: Duration = Duration::from_secs(20);
/// An attached renderer replies within milliseconds; only then stay silent.
const RENDERER_CURSOR_REPLY_GRACE: Duration = Duration::from_millis(400);
const CURSOR_POSITION_QUERY: &[u8] = b"\x1b[6n";

#[derive(Clone, Copy)]
enum LaunchPreparation {
    Ordinary,
    Helper,
    Fork,
}

impl LaunchPreparation {
    fn label(self) -> &'static str {
        match self {
            Self::Ordinary => "agent",
            Self::Helper => "helper",
            Self::Fork => "fork",
        }
    }
}

pub(super) async fn execute_agent_launch(
    state: &AppState,
    plan: AgentLaunchPlan,
) -> Result<Value, CoreError> {
    let workflow_launch = plan.is_workflow_launch();
    let commit = execute_launch_attempt(
        state,
        plan,
        LaunchPreparation::Ordinary,
        Instant::now() + LAUNCH_OBSERVATION_TIMEOUT,
        |core, plan, _| core.complete_agent_launch(plan),
    )
    .await?;
    let effects =
        CommittedSessionMutation::launched(&commit.session, commit.state_revision, workflow_launch);
    finish_session_mutation(state, effects, Ok(commit.session)).await
}

pub(super) async fn execute_ask_to_launch(
    state: &AppState,
    plan: AgentLaunchPlan,
    request_id: &str,
) -> Result<Value, CoreError> {
    let result = execute_launch_attempt(
        state,
        plan,
        LaunchPreparation::Helper,
        Instant::now() + LAUNCH_OBSERVATION_TIMEOUT,
        |core, plan, _| {
            let result = core.complete_ask_to_launch(request_id, plan);
            if result.is_err() {
                core.fail_ask_to_launch(request_id);
            }
            result
        },
    )
    .await;
    let completion = match result {
        Ok(completion) => completion,
        Err(error) => {
            // Also covers queue, observation and preparation failure. Core's
            // failure transition is idempotent if commit already rejected it.
            state.core.lock().await.fail_ask_to_launch(request_id);
            return Err(error);
        }
    };
    let effects =
        CommittedSessionMutation::launched(&completion.session, completion.state_revision, false);
    finish_session_mutation(state, effects, Ok(completion.acknowledgement)).await
}

/// A committed child is not yet a successful fork. Even retention failure must
/// return its exact identity so the fork owner can retain or roll back the child.
#[must_use]
pub(super) struct PendingAgentFork {
    pub session: Value,
    pub session_id: String,
    pub runtime_epoch: u64,
    pub startup_deadline: Instant,
    pub retention: Result<(), CoreError>,
}

pub(super) async fn execute_agent_fork_attempt(
    state: &AppState,
    plan: AgentLaunchPlan,
    deadline: Instant,
) -> Result<PendingAgentFork, CoreError> {
    execute_launch_attempt(
        state,
        plan,
        LaunchPreparation::Fork,
        deadline,
        |core, plan, prepared_at| {
            let session_id = plan.session_id().to_owned();
            let runtime_epoch = plan.runtime_epoch();
            let startup_deadline = deadline.min(prepared_at + AGENT_RESUME_ATTEMPT_TIMEOUT);
            let commit = core.complete_agent_launch(plan)?;
            // Keep retention adjacent to commit under the same Core lock: the exit
            // reconciler must not consume the child before fork readiness is known.
            let retention = state
                .terminal
                .set_exit_replay_retention(&session_id, runtime_epoch, true)
                .map_err(|error| CoreError::Terminal(error.to_string()));
            Ok(PendingAgentFork {
                session: commit.session,
                session_id,
                runtime_epoch,
                startup_deadline,
                retention,
            })
        },
    )
    .await
}

/// All AgentLaunchPlan execution passes through this owner. The named entry
/// points above retain their Core commands and completion semantics; this seam
/// owns preparation, lock boundaries and disposal, including cancelled futures.
async fn execute_launch_attempt<T>(
    state: &AppState,
    plan: AgentLaunchPlan,
    preparation: LaunchPreparation,
    deadline: Instant,
    commit: impl FnOnce(&mut CoreRuntime, &mut AgentLaunchPlan, Instant) -> Result<T, CoreError>,
) -> Result<T, CoreError> {
    let started = Instant::now();
    let session_id = plan.session_id().to_owned();
    let result = run_launch_attempt(state, plan, preparation, deadline, commit).await;
    // Fork attempts are retried and logged by their owner.
    if let Err(error) = &result
        && !matches!(preparation, LaunchPreparation::Fork)
    {
        tracing::warn!(
            %error,
            %session_id,
            launch_kind = preparation.label(),
            elapsed_ms = started.elapsed().as_millis(),
            "agent launch failed"
        );
    }
    result
}

async fn run_launch_attempt<T>(
    state: &AppState,
    plan: AgentLaunchPlan,
    preparation: LaunchPreparation,
    deadline: Instant,
    commit: impl FnOnce(&mut CoreRuntime, &mut AgentLaunchPlan, Instant) -> Result<T, CoreError>,
) -> Result<T, CoreError> {
    let mut plan =
        prepare_launch_plan(&state.git_observation_gate, plan, preparation, deadline).await?;
    if let Some(error) = plan.get_mut().observation_warning() {
        tracing::warn!(%error, launch_kind = preparation.label(), "agent status runtime unavailable");
    }
    let prepared_at = Instant::now();
    let session_id = plan.get_mut().session_id().to_owned();
    let runtime_epoch = plan.get_mut().runtime_epoch();
    let result = {
        let mut core = state.core.lock().await;
        commit(&mut core, plan.get_mut(), prepared_at)
    };
    // Schedule process-owning disposal before propagating any commit error.
    drop(plan);
    // Fork readiness answers its own startup DSR before the child is published.
    if result.is_ok() && !matches!(preparation, LaunchPreparation::Fork) {
        answer_unrendered_startup_cursor_queries(state.terminal.clone(), session_id, runtime_epoch);
    }
    result
}

/// Windows ConPTY asks for the cursor position before its child may run, and
/// interactive TUIs may ask too. A Session launched from a client without a
/// terminal emulator (mobile, CLI) has no renderer to reply, so the agent never
/// starts. Answer each startup query no client answered within a short grace.
fn answer_unrendered_startup_cursor_queries(
    terminal: TerminalService,
    session_id: String,
    runtime_epoch: u64,
) {
    let Ok(mut subscription) = terminal.subscribe(&session_id, runtime_epoch) else {
        return;
    };
    tokio::spawn(async move {
        let deadline = Instant::now() + STARTUP_CURSOR_QUERY_WINDOW;
        let mut query_tail = VecDeque::with_capacity(CURSOR_POSITION_QUERY.len());
        let mut queries = 0_u64;
        let mut headless_replies = 0_u64;
        let mut reply_due = None;
        loop {
            let wake = reply_due.unwrap_or(deadline).min(deadline);
            match tokio::time::timeout_at(wake, subscription.recv()).await {
                Ok(Ok(TerminalEvent::Output(bytes))) => {
                    let found = count_cursor_position_queries(&mut query_tail, &bytes);
                    if found > 0 {
                        queries += found;
                        reply_due = Some(Instant::now() + RENDERER_CURSOR_REPLY_GRACE);
                    }
                }
                Ok(Ok(TerminalEvent::Gap(_))) | Ok(Err(RecvError::Lagged(_))) => {
                    query_tail.clear();
                }
                Ok(Ok(TerminalEvent::Eof)) | Ok(Err(RecvError::Closed)) => return,
                Err(_) => {
                    if reply_due.take().is_some() {
                        let Ok(client_replies) =
                            terminal.client_cursor_position_replies(&session_id, runtime_epoch)
                        else {
                            return;
                        };
                        while client_replies + headless_replies < queries {
                            if terminal
                                .input(
                                    &session_id,
                                    termloop_terminal::HEADLESS_CURSOR_POSITION_REPORT,
                                )
                                .is_err()
                            {
                                return;
                            }
                            headless_replies += 1;
                        }
                    }
                    if Instant::now() >= deadline {
                        return;
                    }
                }
            }
        }
    });
}

fn count_cursor_position_queries(tail: &mut VecDeque<u8>, bytes: &[u8]) -> u64 {
    let mut found = 0;
    for byte in bytes {
        tail.push_back(*byte);
        if tail.len() > CURSOR_POSITION_QUERY.len() {
            tail.pop_front();
        }
        if tail
            .iter()
            .copied()
            .eq(CURSOR_POSITION_QUERY.iter().copied())
        {
            found += 1;
            tail.clear();
        }
    }
    found
}

async fn prepare_launch_plan(
    gate: &FairObservationGate,
    plan: AgentLaunchPlan,
    preparation: LaunchPreparation,
    deadline: Instant,
) -> Result<BlockingDrop<AgentLaunchPlan>, CoreError> {
    let mut plan = BlockingDrop::new(plan);
    let task_scope = plan
        .get_mut()
        .launch_observation_scope()
        .map(|(task, project)| (task.to_owned(), project.to_owned()));
    let permit = acquire_launch_observation(gate, task_scope.as_ref(), deadline).await?;
    run_blocking_preparation(plan, permit, preparation.label(), move |launch| {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .filter(|remaining| !remaining.is_zero())
            .ok_or_else(|| launch_observation_timeout(task_scope.as_ref(), preparation))?;
        if matches!(preparation, LaunchPreparation::Fork) {
            launch.observe_fork_worktree(remaining)?;
        } else {
            launch.observe_task_worktree(remaining)?;
        }
        launch.prepare_runtime();
        if matches!(preparation, LaunchPreparation::Fork) {
            launch.verify_fork_source_history()?;
            if !launch.fork_runtime_ready() {
                return Err(CoreError::AgentForkUnavailable {
                    reason: termloop_core::AgentForkUnavailableReason::RuntimeConflict,
                });
            }
        }
        Ok(())
    })
    .await
}

async fn run_blocking_preparation<T: Send + 'static>(
    mut plan: BlockingDrop<T>,
    permit: Option<FairObservationPermit>,
    label: &'static str,
    prepare: impl FnOnce(&mut T) -> Result<(), CoreError> + Send + 'static,
) -> Result<BlockingDrop<T>, CoreError> {
    tokio::task::spawn_blocking(move || {
        // The blocking job retains the permit even if its awaiting task is
        // cancelled. A queued successor cannot overlap the unfinished Git work.
        let _permit = permit;
        prepare(plan.get_mut())?;
        Ok(plan)
    })
    .await
    .map_err(|error| CoreError::Terminal(format!("{label} runtime preparation failed: {error}")))?
}

async fn acquire_launch_observation(
    gate: &FairObservationGate,
    task_scope: Option<&(String, String)>,
    deadline: Instant,
) -> Result<Option<FairObservationPermit>, CoreError> {
    let Some((task_id, project_id)) = task_scope else {
        return Ok(None);
    };
    gate.acquire_until(project_id.as_str(), ObservationPriority::Explicit, deadline)
        .await
        .map(Some)
        .map_err(|_| task_launch_timeout(task_id))
}

fn launch_observation_timeout(
    task_scope: Option<&(String, String)>,
    preparation: LaunchPreparation,
) -> CoreError {
    match task_scope {
        Some((task_id, _)) => task_launch_timeout(task_id),
        None if matches!(preparation, LaunchPreparation::Fork) => CoreError::AgentForkUnavailable {
            reason: termloop_core::AgentForkUnavailableReason::RuntimeConflict,
        },
        None => CoreError::GitObservationTimedOut,
    }
}

fn task_launch_timeout(task_id: &str) -> CoreError {
    CoreError::TaskWorktreeUnavailable {
        task_id: task_id.to_owned(),
        reason: termloop_core::TaskWorktreeUnavailableReason::Timeout,
    }
}

/// Ownership travels through the blocking worker's result, so cancellation
/// while waiting for preparation or the Core lock cannot reap on an async worker.
struct BlockingDrop<T: Send + 'static>(Option<T>);

impl<T: Send + 'static> BlockingDrop<T> {
    fn new(value: T) -> Self {
        Self(Some(value))
    }

    fn get_mut(&mut self) -> &mut T {
        self.0.as_mut().expect("blocking-owned value")
    }
}

impl<T: Send + 'static> Drop for BlockingDrop<T> {
    fn drop(&mut self) {
        if let Some(value) = self.0.take() {
            std::mem::drop(tokio::task::spawn_blocking(move || drop(value)));
        }
    }
}
