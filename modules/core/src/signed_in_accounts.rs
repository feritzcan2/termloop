//! The mail addresses of the people this server's agents are signed in as.
//!
//! Claude tells its model the address of a person's sign-in, and no setting of
//! it leaves that out. An agent that nobody watches reads text of strangers
//! and writes where others can read, so nothing it hands to this server may
//! hold that address. It is read when it is needed and never kept, logged, or
//! named in an answer.

use termloop_agents::AgentAccountContext;

use crate::CoreRuntime;
use crate::runtime::playbook_evaluation::run_container::private_addresses::PrivateAddresses;

pub const PRIVATE_ADDRESS_REFUSED: &str = "This holds the e-mail address of the account you run as. It belongs to a person and must stay private: leave it out everywhere and try again";

/// Whose addresses to look for. Made under the core lock, read outside it.
#[derive(Clone, Debug, Default)]
pub struct SignedInAccounts(Vec<AgentAccountContext>);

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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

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
