//! Where a developer can be written to, and to whom a message went.
//!
//! An action whose recipient is the developer names nobody: who it is follows
//! from each pull request. A mail address is never part of any of this.

use serde::{Deserialize, Serialize};

pub const CONTACTS_PER_DEVELOPER_MAX: usize = 5;
pub const CONTACT_SERVICE_MAX_CHARS: usize = 80;
pub const CONTACT_NAME_MAX_CHARS: usize = 120;
const CONTACT_ID_MAX_BYTES: usize = 128;
/// Where a pull request itself is the place to write.
const GITHUB: &str = "GitHub";

/// Whom an agent action writes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybookActionRecipient {
    /// Whoever opened the change's pull request.
    Developer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeveloperContactSource {
    /// An agent found them.
    Found,
    /// An admin named them. An agent never changes that.
    Admin,
}

/// One person in one service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct DeveloperContact {
    pub service: String,
    pub name: String,
    pub source: DeveloperContactSource,
    /// The service's own id of them. Clients never get it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
}

impl DeveloperContact {
    /// `None` when the service or the name cannot be kept. An id that looks
    /// like anything else than an id is left out.
    pub fn new(
        service: &str,
        name: &str,
        source: DeveloperContactSource,
        user_id: Option<&str>,
    ) -> Option<Self> {
        let contact = Self {
            service: service.trim().to_owned(),
            name: name.trim().to_owned(),
            source,
            user_id: user_id.filter(|id| valid_id(id)).map(str::to_owned),
        };
        contact.is_valid().then_some(contact)
    }

    pub fn is_for(&self, service: &str) -> bool {
        same_service(&self.service, service)
    }

    pub(crate) fn is_valid(&self) -> bool {
        plain_line(&self.service, CONTACT_SERVICE_MAX_CHARS)
            && !service_key(&self.service).is_empty()
            && plain_line(&self.name, CONTACT_NAME_MAX_CHARS)
            && self.user_id.as_deref().is_none_or(valid_id)
    }
}

/// Whom a message of an action reached.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PlaybookActionSentTo {
    pub login: String,
    pub name: String,
    pub service: String,
}

impl PlaybookActionSentTo {
    pub(crate) fn is_valid(&self) -> bool {
        crate::project_developers::valid_login(&self.login)
            && plain_line(&self.name, CONTACT_NAME_MAX_CHARS)
            && plain_line(&self.service, CONTACT_SERVICE_MAX_CHARS)
    }
}

/// Where an agent with these exact tools can write to somebody. One that works
/// with the repository can do it on the pull request too.
pub fn message_services(tools: &[String], repository: bool) -> Vec<String> {
    let mut services = Vec::<String>::new();
    for tool in tools {
        let Some((service, _)) = tool
            .strip_prefix("mcp__")
            .and_then(|rest| rest.split_once("__"))
        else {
            continue;
        };
        let service = service
            .strip_prefix("claude_ai_")
            .unwrap_or(service)
            .replace('_', " ");
        if !services.iter().any(|known| same_service(known, &service)) {
            services.push(service);
        }
    }
    if repository && !services.iter().any(|known| is_github_service(known)) {
        services.push(GITHUB.into());
    }
    services
}

/// Whether people are known there by their GitHub login already.
pub fn is_github_service(service: &str) -> bool {
    same_service(service, GITHUB)
}

pub fn same_service(left: &str, right: &str) -> bool {
    service_key(left) == service_key(right)
}

/// A sentence without any mail address in it. A mention like `@dana` stays.
pub fn without_addresses(text: &str) -> String {
    text.split(' ')
        .map(|word| if has_address(word) { "[address]" } else { word })
        .collect::<Vec<_>>()
        .join(" ")
}

fn has_address(text: &str) -> bool {
    text.char_indices().any(|(at, character)| {
        character == '@'
            && text[..at]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric)
            && text[at + 1..].starts_with(char::is_alphanumeric)
    })
}

/// What two spellings of one service have in common.
fn service_key(service: &str) -> String {
    service
        .chars()
        .filter(|character| character.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn plain_line(text: &str, max_chars: usize) -> bool {
    !text.is_empty()
        && text.trim() == text
        && text.chars().count() <= max_chars
        && !text.chars().any(char::is_control)
        && !has_address(text)
}

fn valid_id(id: &str) -> bool {
    (1..=CONTACT_ID_MAX_BYTES).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b':'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_contact_never_holds_an_address() {
        let found = |name: &str, id| {
            DeveloperContact::new("Chat", name, DeveloperContactSource::Found, Some(id))
        };
        let kept = found(" Dana Kaya ", "U0123").unwrap();
        assert_eq!(
            (kept.name.as_str(), kept.user_id.as_deref()),
            ("Dana Kaya", Some("U0123"))
        );
        assert_eq!(
            found("Dana Kaya", "dana@acme.example").unwrap().user_id,
            None
        );
        for name in ["", "dana@acme.example", "Dana\nKaya", &"x".repeat(121)] {
            assert_eq!(found(name, "U0123"), None, "{name}");
        }
        assert_eq!(
            without_addresses("Wrote @dana, not dana@acme.example, today."),
            "Wrote @dana, not [address] today."
        );
    }

    #[test]
    fn the_service_follows_from_the_tools() {
        let tools = |names: &[&str]| {
            names
                .iter()
                .map(|name| (*name).to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            message_services(
                &tools(&[
                    "mcp__claude_ai_Team_Chat__send",
                    "mcp__claude_ai_Team_Chat__find",
                    "mcp__mail__send",
                ]),
                false
            ),
            ["Team Chat", "mail"]
        );
        assert_eq!(message_services(&[], true), ["GitHub"]);
        assert_eq!(
            message_services(&tools(&["mcp__mail__send"]), true),
            ["mail", "GitHub"]
        );
        assert!(is_github_service("github") && !is_github_service("Chat"));
        assert!(same_service("Team Chat", "team-chat"));
    }
}
