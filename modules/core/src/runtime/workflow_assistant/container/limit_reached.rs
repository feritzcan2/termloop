//! A job that came up against the server's limits: the server itself then
//! puts a higher one into the conversation as a proposal. Applying it stays
//! an admin's, like any other.

use termloop_domain::{
    ContainerRunLimits, RUN_DISK_MAX_MB, WorkflowAssistantAuthor, WorkflowAssistantMessage,
    WorkflowProposal, WorkflowProposalBase, WorkflowProposalState,
};
use termloop_observability::ContainerRunRecord;

use super::{CONVERSATION, change_of};
use crate::CoreRuntime;
use crate::container_engine::capacity::hit_own_limit;
use crate::container_engine::limits::most_for_one_job;
use crate::container_engine::sizing::higher_limit;

impl CoreRuntime {
    /// Nothing is said again while the same proposal stands, or once an admin
    /// discarded it, and nothing when this engine has no more to give.
    pub(crate) fn propose_higher_limits(&mut self, run: &ContainerRunRecord) {
        let now = self.run_limits();
        let memory_mb = (hit_own_limit(run) && run.memory_limit_mb >= now.memory_mb)
            .then(|| higher_limit(now.memory_mb))
            .map(|wanted| match self.engine_machine() {
                Some(machine) => wanted.min(most_for_one_job(machine).0),
                None => wanted,
            })
            .filter(|wanted| *wanted > now.memory_mb);
        let was_full = run.disk_limit_mb >= now.disk_mb
            && run
                .disk_peak_mb
                .is_some_and(|peak| peak >= u64::from(run.disk_limit_mb));
        let disk_mb = was_full
            .then(|| higher_limit(now.disk_mb).min(RUN_DISK_MAX_MB))
            .filter(|wanted| *wanted > now.disk_mb);
        if memory_mb.is_none() && disk_mb.is_none() {
            return;
        }
        let limits = ContainerRunLimits {
            memory_mb,
            disk_mb,
            ..ContainerRunLimits::default()
        };
        let Ok(mut conversation) = self.assistant_conversation(CONVERSATION) else {
            return;
        };
        let stands = conversation.proposal.as_ref().is_some_and(|proposal| {
            let says_the_same = change_of(proposal)
                .is_some_and(|change| change.limits == Some(limits) && !self.has_moved_on(&change));
            proposal.state == WorkflowProposalState::Open || says_the_same
        });
        if conversation.is_busy() || stands {
            return;
        }
        let Ok(change) = self.checked_limits(run.project_id.clone(), limits) else {
            return;
        };
        let Ok(content) = serde_json::to_string(&change) else {
            return;
        };
        let what = match (memory_mb, disk_mb) {
            (Some(_), Some(_)) => "memory and disk space",
            (Some(_), None) => "memory",
            _ => "disk space",
        };
        let text = format!(
            "A job used all the {what} one job may use on this server. A higher limit for all jobs would give it more."
        );
        let proposal = WorkflowProposal {
            id: termloop_platform::generate_opaque_id(),
            title: format!("Give each job more {what}"),
            request: text.clone(),
            base: WorkflowProposalBase {
                playbook_revision: 0,
                jobs_revision: 0,
                team_agents_revision: 0,
                request_flow_revision: 0,
            },
            state: WorkflowProposalState::Open,
            content,
        };
        conversation.say(WorkflowAssistantMessage {
            id: termloop_platform::generate_opaque_id(),
            author: WorkflowAssistantAuthor::Assistant,
            text,
            sent_at_epoch_ms: termloop_platform::current_epoch_ms(),
            subject: None,
            proposal_id: Some(proposal.id.clone()),
        });
        conversation.proposal = Some(proposal);
        // Without it only the advice is missing; the next such job tries again.
        let _ = self.keep_conversation(conversation);
    }
}
