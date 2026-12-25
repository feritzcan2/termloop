//! The setup agent's launch and its two tools. Both tools block for as long
//! as a build takes, so they run on blocking workers.

use serde_json::{Value, json};
use termloop_contract::current::{EnvironmentCommandParams, ProjectionTopic};
use termloop_core::{CoreError, RUN_COMMAND_MAX_BYTES, RunCommandRefusal};

use crate::app::AppState;
use crate::app::playbook_run_command::invalidate;

pub(in crate::app) const COMMAND_TOOL: &str = "environment_command";
pub(in crate::app) const SUBMIT_TOOL: &str = "environment_submit";

/// Starts the agent of the setup `run_id`, whose container is there. When it
/// cannot start, the setup goes on without it.
pub(super) async fn start(state: AppState, run_id: String) {
    let planned = state
        .core
        .lock()
        .await
        .plan_environment_setup_agent(&run_id);
    let started = match planned {
        Ok(None) => return,
        Ok(Some(plan)) => {
            // It is a run from here on, and starting it takes a moment.
            invalidate(&state, vec![ProjectionTopic::Project]).await;
            crate::app::agent_launch::execute_agent_launch(&state, plan)
                .await
                .map(|_| ())
        }
        Err(error) => Err(error),
    };
    if let Err(error) = started {
        tracing::warn!(%error, "the setup agent could not start");
        state
            .core
            .lock()
            .await
            .environment_setup_agent_failed(&run_id);
    }
}

pub(in crate::app) async fn command(
    token: &str,
    params: EnvironmentCommandParams,
    state: &AppState,
) -> Result<Value, CoreError> {
    let command = params.command;
    if command.trim().is_empty() || command.len() > RUN_COMMAND_MAX_BYTES || command.contains('\0')
    {
        return Err(CoreError::InvalidParams("command".into()));
    }
    let bench = state.core.lock().await.environment_workbench_of(token)?;
    let as_test = params.as_test == Some(true);
    let output = tokio::task::spawn_blocking(move || {
        bench.run_command(&command, params.timeout_seconds, as_test)
    })
    .await
    .unwrap_or(Err(RunCommandRefusal::ContainerGone))
    .map_err(CoreError::RunCommandRefused)?;
    Ok(crate::app::playbook_run_command::answered(&output))
}

pub(in crate::app) async fn submit(
    token: &str,
    submission: Value,
    state: &AppState,
) -> Result<Value, CoreError> {
    let bench = state.core.lock().await.environment_workbench_of(token)?;
    Ok(
        tokio::task::spawn_blocking(move || bench.submit(submission))
            .await
            .unwrap_or_else(|_| json!({ "status": "refused", "submissionsLeft": 0 })),
    )
}
