//! What an agent that writes to a developer is told about them.

use super::*;

pub(super) const DEVELOPER_MESSAGE_TEMPLATE: PromptTemplate = PromptTemplate {
    id: "builtin.agent.developer-message",
    version: 1,
    authored_body: include_str!("../../../resources/prompts/builtin.agent.developer-message.md"),
};

/// Whoever opened the change's pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageRecipient {
    pub login: String,
    /// Where the agent can write.
    pub services: Vec<String>,
    pub contacts: Vec<termloop_domain::DeveloperContact>,
    pub commit_author: Option<CommitAuthorFacts>,
}

/// How the developer signs commits. For this agent's eyes only.
#[derive(Clone, PartialEq, Eq)]
pub struct CommitAuthorFacts {
    pub name: Option<String>,
    pub address: Option<String>,
}

impl std::fmt::Debug for CommitAuthorFacts {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("CommitAuthorFacts(withheld)")
    }
}

/// The part of the prompt about them.
pub(super) fn recipient_part(recipient: &MessageRecipient) -> Result<String, InvocationError> {
    assistant::validate_template_asset(&DEVELOPER_MESSAGE_TEMPLATE)?;
    let contacts = recipient
        .contacts
        .iter()
        .map(|contact| {
            serde_json::json!({
                "service": contact.service,
                "name": contact.name,
                "userId": contact.user_id,
            })
        })
        .collect::<Vec<_>>();
    // One line of JSON: nothing in it can end the block it stands in.
    let facts = serde_json::json!({
        "login": recipient.login,
        "services": recipient.services,
        "contacts": contacts,
        "commitAuthor": recipient.commit_author.as_ref().map(|author| {
            serde_json::json!({ "name": author.name, "address": author.address })
        }),
    })
    .to_string();
    bind_ordered(
        DEVELOPER_MESSAGE_TEMPLATE.body(),
        &[("developer", facts.as_str())],
    )
}
