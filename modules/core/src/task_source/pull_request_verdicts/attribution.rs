//! Who a published verdict names, and what a step's fixer did about it.

use termloop_domain::{
    PlaybookFixerOutcome, PlaybookFixerRunRecord, PlaybookMilestone, PlaybookStepVerdict,
};
use termloop_providers::VerdictCommentFix;

use crate::CoreRuntime;

/// Keeps the end of a status description readable next to a long name.
const STATUS_AGENT_NAME_MAX_CHARS: usize = 60;

impl CoreRuntime {
    /// The untrusted name of the Team agent that decides `milestone`.
    pub(super) fn deciding_team_agent_name(&self, milestone: &PlaybookMilestone) -> Option<String> {
        let id = milestone.team_agent_id.as_deref()?;
        self.effective_team_agents()
            .into_iter()
            .find(|agent| agent.id == id)
            .map(|agent| agent.name)
    }

    /// The last result of the step's fixer that is about `head`: a commit it
    /// pushed there, or why it pushed nothing on top of it.
    pub(super) fn published_fix(
        &self,
        task_id: &str,
        milestone_id: &str,
        head: Option<&str>,
    ) -> Option<VerdictCommentFix> {
        let head = head?;
        self.store
            .playbook_fixer_runs()
            .iter()
            .filter(|run| {
                run.task_id == task_id
                    && run.milestone_id == milestone_id
                    && run.outcome != PlaybookFixerOutcome::InProgress
                    && (run.head_commit == head || run.pushed_commit.as_deref() == Some(head))
            })
            .max_by_key(|run| run.finished_at_epoch_ms)
            .map(fix)
    }
}

fn fix(run: &PlaybookFixerRunRecord) -> VerdictCommentFix {
    VerdictCommentFix {
        agent_name: run.team_agent_name.clone(),
        pushed_commit: run.pushed_commit.clone(),
        text: match run.outcome {
            PlaybookFixerOutcome::Pushed => run.summary.clone(),
            _ => run.reason.clone(),
        }
        .unwrap_or_default(),
        commands: run.commands.map(|commands| commands.phrase()),
    }
}

/// What a commit status says about an agent's verdict.
pub(super) fn agent_description(verdict: PlaybookStepVerdict, name: Option<&str>) -> String {
    let Some(name) = name else {
        return super::description(verdict).into();
    };
    let mut bounded = name
        .chars()
        .take(STATUS_AGENT_NAME_MAX_CHARS)
        .collect::<String>();
    if bounded.len() < name.len() {
        bounded.push('…');
    }
    match verdict {
        PlaybookStepVerdict::Passed => format!("Passed by {bounded}"),
        PlaybookStepVerdict::Blocked => format!("Blocked by {bounded}: needs attention"),
        PlaybookStepVerdict::Waiting => format!("Waiting: not proven yet to {bounded}"),
    }
}
