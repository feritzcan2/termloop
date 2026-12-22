//! What the commands of a run did, kept with the lease of its container. The
//! server notes each one as it ends, so a record never rests on what an agent
//! says it ran.

use std::sync::Arc;

use termloop_domain::PlaybookRunCommands;

use crate::CoreRuntime;
use crate::runtime::playbook_evaluation::run_container::{RunCommandOutput, RunContainer};

impl CoreRuntime {
    /// Notes how a command ended, before its agent hears of it. One that
    /// outlived its run changes nothing: that run's record is written.
    pub fn note_run_command(&mut self, container: &Arc<RunContainer>, output: &RunCommandOutput) {
        if let Some(lease) = self
            .playbook_evaluation
            .workspaces
            .leases
            .values_mut()
            .find(|lease| {
                lease
                    .container
                    .as_ref()
                    .is_some_and(|leased| Arc::ptr_eq(leased, container))
            })
        {
            lease.commands.record(output.exit_code);
        }
    }

    /// `None` for a run that could not run commands.
    pub(crate) fn noted_run_commands(&self, run_id: &str) -> Option<PlaybookRunCommands> {
        self.playbook_evaluation
            .workspaces
            .leases
            .get(run_id)
            .filter(|lease| lease.run.is_some())
            .map(|lease| lease.commands)
    }
}
