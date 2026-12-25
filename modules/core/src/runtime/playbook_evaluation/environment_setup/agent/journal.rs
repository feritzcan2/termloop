//! Lets people see what the agent submits and what the server says to it.

use serde_json::Value;
use termloop_domain::SubmissionAnswer;

use super::Workbench;
use crate::runtime::playbook_evaluation::run_container::journals::RunJournals;

/// Of one agent's run.
pub struct SeenWorkbench {
    pub(super) bench: std::sync::Arc<Workbench>,
    pub(super) journals: RunJournals,
    pub(super) run_id: String,
}

impl std::ops::Deref for SeenWorkbench {
    type Target = Workbench;

    fn deref(&self) -> &Workbench {
        &self.bench
    }
}

impl SeenWorkbench {
    /// As `Workbench::submit`.
    pub fn submit(&self, submission: Value) -> Value {
        let text = submission["checkCommand"]
            .as_str()
            .or_else(|| submission["needs"]["host"].as_str())
            .unwrap_or_default();
        let number = self.journals.submission_begins(&self.run_id, text);
        let answer = self.bench.submit(submission);
        let said = match answer["status"].as_str() {
            Some("accepted") => SubmissionAnswer::Accepted,
            Some("noted") => SubmissionAnswer::Noted,
            _ => SubmissionAnswer::Refused,
        };
        self.journals.submission_ends(
            &self.run_id,
            number,
            said,
            answer["reason"].as_str(),
            answer["output"].as_str(),
        );
        answer
    }
}
