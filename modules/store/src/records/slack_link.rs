use termloop_domain::SlackLinks;

use super::super::{CoreWriteAuthority, CurrentState, Store, StoreError};

pub(crate) fn links_are_invalid(state: &CurrentState) -> bool {
    !state.slack_links.is_valid()
        || state.slack_links.links.iter().any(|link| {
            !state
                .projects
                .iter()
                .any(|project| project.id == link.project_id)
        })
}

impl Store {
    pub fn slack_links(&self) -> &SlackLinks {
        &self.state.slack_links
    }

    /// Records every Slack link. Nothing is written when nothing changed; the
    /// result says whether something did.
    pub fn record_slack_links(
        &mut self,
        _authority: &CoreWriteAuthority,
        links: SlackLinks,
    ) -> Result<bool, StoreError> {
        if self.state.slack_links == links {
            return Ok(false);
        }
        let previous = self.state.clone();
        self.state.slack_links = links;
        if links_are_invalid(&self.state) {
            self.state = previous;
            return Err(StoreError::ConstraintViolation);
        }
        self.commit_or_restore(previous).map(|_| true)
    }
}
