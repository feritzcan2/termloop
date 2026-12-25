//! The mail addresses of the people this server's agents are signed in as.
//!
//! Claude tells its model the address of a person's sign-in, and no setting of
//! it leaves that out. An agent that nobody watches reads text of strangers
//! and writes where others can read, so nothing it hands to this server may
//! hold that address. It is read when it is needed and never kept, logged, or
//! named in an answer.

use std::borrow::Cow;

use serde_json::Value;
use termloop_agents::AgentAccountContext;

use crate::CoreRuntime;

pub const PRIVATE_ADDRESS_REFUSED: &str = "This holds the e-mail address of the account you run as. It belongs to a person and must stay private: leave it out everywhere and try again";

/// What stands where one was.
const PRIVATE_ADDRESS: &str = "<private address>";

/// Whose addresses to look for. Made under the core lock, read outside it.
#[derive(Clone, Debug, Default)]
pub struct SignedInAccounts(Vec<AgentAccountContext>);

/// Deliberately without `Debug`.
#[derive(Default)]
pub struct PrivateAddresses(Vec<String>);

impl CoreRuntime {
    /// Every account agents can be started with: a request may name another
    /// one than the default.
    pub fn signed_in_accounts(&self) -> SignedInAccounts {
        SignedInAccounts(
            self.store
                .agent_accounts()
                .iter()
                .filter_map(|account| {
                    self.resolve_agent_account(
                        account.agent_id.command(),
                        Some(&account.account_id),
                    )
                    .ok()
                    .flatten()
                })
                .collect(),
        )
    }
}

impl SignedInAccounts {
    /// Blocking: reads files of the agent programs.
    pub fn addresses(&self) -> PrivateAddresses {
        PrivateAddresses::new(
            self.0
                .iter()
                .filter_map(AgentAccountContext::address_told_to_the_model),
        )
    }
}

#[cfg(test)]
impl SignedInAccounts {
    pub(crate) fn with_claude_folder(folder: std::path::PathBuf) -> Self {
        Self(vec![AgentAccountContext {
            agent_id: "claude".into(),
            account_id: "a".into(),
            name: "Work".into(),
            config_directory: Some(folder),
        }])
    }
}

impl PrivateAddresses {
    pub(crate) fn new(addresses: impl IntoIterator<Item = String>) -> Self {
        Self(
            addresses
                .into_iter()
                .map(|address| address.trim().to_lowercase())
                // Anything shorter would refuse ordinary text.
                .filter(|address| address.len() >= 6 && address.contains('@'))
                .collect(),
        )
    }

    pub(crate) fn count_in(&self, text: &[u8]) -> usize {
        if self.0.is_empty() {
            return 0;
        }
        let text = match String::from_utf8_lossy(text) {
            Cow::Borrowed(text) => text.to_lowercase(),
            Cow::Owned(text) => text.to_lowercase(),
        };
        self.0
            .iter()
            .map(|address| text.matches(address.as_str()).count())
            .sum()
    }

    /// `text` without them, for people to read.
    pub(crate) fn left_out_of<'a>(&self, text: &'a str) -> Cow<'a, str> {
        // Most text holds none.
        if self.0.is_empty() || !text.contains('@') {
            return Cow::Borrowed(text);
        }
        let mut kept = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(first) = rest.chars().next() {
            let ends = self.0.iter().filter_map(|address| end_of(address, rest));
            if let Some(end) = ends.max() {
                kept.push_str(PRIVATE_ADDRESS);
                rest = &rest[end..];
            } else {
                kept.push(first);
                rest = &rest[first.len_utf8()..];
            }
        }
        Cow::Owned(kept)
    }

    /// Whether any text or name in it holds one.
    pub fn are_in(&self, value: &Value) -> bool {
        match value {
            Value::String(text) => self.count_in(text.as_bytes()) > 0,
            Value::Array(values) => values.iter().any(|value| self.are_in(value)),
            Value::Object(fields) => fields
                .iter()
                .any(|(name, value)| self.count_in(name.as_bytes()) > 0 || self.are_in(value)),
            _ => false,
        }
    }
}

/// Where `address` ends in `text`, when `text` starts with it in any case.
fn end_of(address: &str, text: &str) -> Option<usize> {
    let mut wanted = address.chars().peekable();
    for (at, character) in text.char_indices() {
        if wanted.peek().is_none() {
            return Some(at);
        }
        for lower in character.to_lowercase() {
            wanted.next_if_eq(&lower)?;
        }
    }
    wanted.peek().is_none().then_some(text.len())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn an_address_is_found_in_every_text_whatever_its_case() {
        let private = PrivateAddresses::new([" Dana@Example.com ".into(), "x".into()]);
        assert!(private.are_in(&json!({"summary": "by DANA@example.com."})));
        assert!(private.are_in(&json!({"evidence": [{"note": "<dana@example.com>"}]})));
        assert!(private.are_in(&json!({"dana@example.com": 1})));
        assert!(!private.are_in(&json!({"summary": "x, by Dana at example.com", "count": 3})));
        assert_eq!(
            private.count_in(b"\xffdana@example.com dana@example.com"),
            2
        );
        assert!(!PrivateAddresses::new([]).are_in(&json!("dana@example.com")));
    }

    #[test]
    fn an_address_is_left_out_whatever_its_case_and_the_rest_stays() {
        let private =
            PrivateAddresses::new(["dana@example.com".into(), "dana@example.com.au".into()]);
        assert_eq!(
            private.left_out_of("İ <DANA@Example.com>, dana@example.com.au\nand bo@example.com"),
            "İ <<private address>>, <private address>\nand bo@example.com"
        );
        assert_eq!(private.left_out_of("dana@example.co"), "dana@example.co");
        assert_eq!(
            private.left_out_of("@dana@example.com"),
            "@<private address>"
        );
    }

    #[test]
    fn the_address_is_the_one_in_the_account_s_own_folder() {
        let folder = std::env::temp_dir().join(format!(
            "termloop-signed-in-{}",
            termloop_platform::generate_uuid_v4()
        ));
        std::fs::create_dir_all(&folder).unwrap();
        let account = |agent: &str| AgentAccountContext {
            agent_id: agent.into(),
            account_id: "a".into(),
            name: "Work".into(),
            config_directory: Some(folder.clone()),
        };
        let accounts = SignedInAccounts(vec![account("claude"), account("codex")]);
        assert!(!accounts.addresses().are_in(&json!("dana@example.com")));
        std::fs::write(
            folder.join(".claude.json"),
            r#"{"oauthAccount":{"emailAddress":"dana@example.com"}}"#,
        )
        .unwrap();
        assert!(accounts.addresses().are_in(&json!("dana@example.com")));
        std::fs::remove_dir_all(folder).unwrap();
    }
}
