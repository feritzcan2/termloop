//! The runs of a step's fixer: a second Team agent that changes the pull
//! request after the step's own agent blocked it. It never decides the step.

use serde::{Deserialize, Serialize};

/// Kept per Project, the newest. They are also what the attempt budget is
/// counted from, so this is far more than one Task can use.
pub const PLAYBOOK_FIXER_RUNS_PER_PROJECT_MAX: usize = 500;
/// Attempts of one step's fixer per Task, unless the Project says otherwise.
pub const FIXER_ATTEMPTS_DEFAULT: u32 = 2;
pub const FIXER_ATTEMPTS_LIMIT: u32 = 5;
/// The agent's own words about its change, on one line.
pub const FIXER_SUMMARY_MAX_BYTES: usize = 300;
pub const FIXER_REASON_MAX_BYTES: usize = 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybookFixerOutcome {
    InProgress,
    /// One commit was pushed. The step is judged again at that commit.
    Pushed,
    /// The run ended and nothing was pushed; `reason` says why.
    NothingPushed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybookFixerRunRecord {
    pub id: String,
    pub project_id: String,
    pub task_id: String,
    pub milestone_id: String,
    pub milestone_title: String,
    pub team_agent_id: String,
    pub team_agent_name: String,
    /// The commit the step was blocked at, and the pushed commit's parent.
    pub head_commit: String,
    /// Which attempt of this step for this Task it was, from one.
    pub attempt: u32,
    pub started_at_epoch_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at_epoch_ms: Option<u64>,
    pub outcome: PlaybookFixerOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pushed_commit: Option<String>,
    /// Untrusted text of the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// Why nothing was pushed. It may name paths, which are untrusted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// What its commands did before the submission that was pushed, or in the
    /// whole run when nothing was. `None` while it runs, when the daemon
    /// stopped first, and for a run from before this was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commands: Option<crate::PlaybookRunCommands>,
}

impl PlaybookFixerRunRecord {
    pub fn is_valid(&self) -> bool {
        let text = |value: &str, max: usize| {
            !value.trim().is_empty() && value.len() <= max && !value.chars().any(char::is_control)
        };
        let finished = self.outcome != PlaybookFixerOutcome::InProgress;
        [
            &self.id,
            &self.project_id,
            &self.task_id,
            &self.milestone_id,
        ]
        .into_iter()
        .all(|id| text(id, 256))
            && text(&self.milestone_title, 1_000)
            && crate::valid_team_agent_id(&self.team_agent_id)
            && text(&self.team_agent_name, 400)
            && crate::valid_commit_oid(&self.head_commit)
            && self.attempt >= 1
            && self.finished_at_epoch_ms.is_some() == finished
            && self
                .finished_at_epoch_ms
                .is_none_or(|at| at >= self.started_at_epoch_ms)
            && self.pushed_commit.is_some() == (self.outcome == PlaybookFixerOutcome::Pushed)
            && self
                .pushed_commit
                .as_deref()
                .is_none_or(crate::valid_commit_oid)
            && self.reason.is_some() == (self.outcome == PlaybookFixerOutcome::NothingPushed)
            && self
                .summary
                .as_deref()
                .is_none_or(|summary| text(summary, FIXER_SUMMARY_MAX_BYTES))
            && self
                .reason
                .as_deref()
                .is_none_or(|reason| text(reason, FIXER_REASON_MAX_BYTES))
            && self
                .commands
                .is_none_or(|commands| finished && commands.is_valid())
    }

    /// Whether `next` only adds this run's result.
    pub fn is_finished_by(&self, next: &Self) -> bool {
        self.outcome == PlaybookFixerOutcome::InProgress
            && next.outcome != PlaybookFixerOutcome::InProgress
            && Self {
                finished_at_epoch_ms: next.finished_at_epoch_ms,
                outcome: next.outcome,
                pushed_commit: next.pushed_commit.clone(),
                summary: next.summary.clone(),
                reason: next.reason.clone(),
                commands: next.commands,
                ..self.clone()
            } == *next
    }
}
