//! What a Desktop daemon leaves alone. It may open a state TermLoop Teams
//! wrote: it keeps all of it as it is and runs none of it, so the next Teams
//! daemon goes on, and settles what was interrupted, where the last one
//! stopped.

use termloop_domain::{DaemonProduct, TaskSourceProvider};
use termloop_store::{CoreWriteAuthority, Store};

use crate::{CoreError, CoreRuntime, store_error};

/// Settles what an earlier Teams daemon was in the middle of.
pub(crate) fn prepare_store(
    product: DaemonProduct,
    store: &mut Store,
    write_authority: &CoreWriteAuthority,
) -> Result<(), CoreError> {
    if !product.is_teams() {
        return Ok(());
    }
    let now = termloop_platform::current_epoch_ms();
    store
        .interrupt_playbook_fixer_runs_on_restart(write_authority, now)
        .map_err(store_error)?;
    store
        .settle_agent_work_on_restart(write_authority, now)
        .map_err(store_error)?;
    store
        .settle_workflow_assistant_on_restart(write_authority)
        .map_err(store_error)?;
    store
        .settle_requests_on_restart(write_authority)
        .map_err(store_error)?;
    store
        .settle_outside_actions_on_restart(write_authority, now)
        .map_err(store_error)?;
    store
        .interrupt_environment_setups_on_restart(write_authority, now)
        .map_err(store_error)?;
    store
        .interrupt_step_helps_on_restart(write_authority, now)
        .map_err(store_error)?;
    crate::runtime::outside_action::sweep_leftover_directories(store.state_directory());
    Ok(())
}

impl CoreRuntime {
    pub(crate) fn is_teams(&self) -> bool {
        self.product.is_teams()
    }

    /// Whether the state holds anything of TermLoop Teams.
    pub fn holds_teams_data(&self) -> bool {
        self.store.holds_teams_data()
    }

    pub(crate) fn follows_task_source(&self, provider: TaskSourceProvider) -> bool {
        self.is_teams() || provider != TaskSourceProvider::GithubPullRequests
    }

    /// Whether only a Teams daemon walks this Task through its Playbook: one
    /// imported from a pull request, seen by a Desktop daemon.
    pub(crate) fn task_belongs_to_teams(&self, task_id: &str) -> bool {
        !self.is_teams() && self.task_is_pull_request_import(task_id)
    }
}

#[cfg(test)]
mod tests;
