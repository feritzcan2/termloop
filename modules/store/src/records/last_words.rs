//! What an agent said last, kept with a run that ended without a report or a
//! change: nothing else tells a person why. Nothing is decided from it.

use termloop_domain::{
    AGENT_WORK_DETAIL_MAX_BYTES, AgentRunKind, AgentWorkState, FIXER_SUMMARY_MAX_BYTES,
    OUTSIDE_ACTION_MESSAGE_MAX_BYTES, PlaybookActionState, PlaybookFixerOutcome,
    PlaybookStepActionKind,
};

use super::super::{CoreWriteAuthority, Store, StoreError};

impl Store {
    /// Whether a record took them. `shortened` gives them in at most so many
    /// bytes, on one line. What a record says already stays.
    pub fn keep_last_words(
        &mut self,
        _authority: &CoreWriteAuthority,
        kind: AgentRunKind,
        id: &str,
        shortened: impl Fn(usize) -> String,
    ) -> Result<bool, StoreError> {
        if !matches!(
            kind,
            AgentRunKind::Work | AgentRunKind::Fix | AgentRunKind::Action
        ) {
            return Ok(false);
        }
        let previous = self.state.clone();
        let mut kept = false;
        let mut keep = |field: &mut Option<String>, max: usize| {
            let words = shortened(max);
            if field.is_none() && !words.is_empty() {
                *field = Some(words);
                kept = true;
            }
        };
        if kind == AgentRunKind::Work {
            let mut work = self.state.agent_work.iter_mut();
            if let Some(work) = work.find(|work| work.id == id) {
                match work.state {
                    AgentWorkState::NothingToSubmit => {
                        keep(&mut work.detail, AGENT_WORK_DETAIL_MAX_BYTES);
                    }
                    // Its detail is the server's own reason.
                    AgentWorkState::Failed if work.pushed_commit.is_none() => {
                        keep(&mut work.summary, FIXER_SUMMARY_MAX_BYTES);
                    }
                    _ => {}
                }
            }
        }
        if kind == AgentRunKind::Fix {
            let mut fixes = self.state.playbook_fixer_runs.iter_mut();
            if let Some(fix) =
                fixes.find(|fix| fix.id == id && fix.outcome == PlaybookFixerOutcome::NothingPushed)
            {
                keep(&mut fix.summary, FIXER_SUMMARY_MAX_BYTES);
            }
        }
        // Also the one that asked for this work.
        for action in &mut self.state.playbook_action_runs {
            let is_its = match kind {
                AgentRunKind::Action => action.id == id,
                AgentRunKind::Work => action.work.as_ref().is_some_and(|work| work.id == id),
                _ => false,
            };
            if is_its
                && action.state.is_over()
                && match action.kind {
                    PlaybookStepActionKind::Comment => false,
                    PlaybookStepActionKind::PullRequest => action.pull_request.is_none(),
                    PlaybookStepActionKind::Agent => action.state != PlaybookActionState::Done,
                }
            {
                keep(&mut action.message, OUTSIDE_ACTION_MESSAGE_MAX_BYTES);
            }
        }
        if !kept {
            return Ok(false);
        }
        self.commit_or_restore(previous).map(|_| true)
    }
}
