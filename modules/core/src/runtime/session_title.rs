//! Titles a Session takes without the user: the one Claude generates for its
//! conversation, and the one the Agent sets when the work moves on. A name the
//! user gave is never replaced here, and neither is a Task's title.

use crate::{CoreError, CoreRuntime, store_error};
use serde_json::{Value, json};
use std::collections::HashMap;
use termloop_domain::{SessionKind, SessionNaming, SessionRecord};

/// User prompts between two title checks. Rare on purpose: each one adds a
/// little context to the conversation, and most work outlasts ten prompts.
const PROMPTS_PER_TITLE_CHECK: u32 = 10;

/// Claude writes its title a few seconds after the first prompt, which can be
/// after a short turn already ended, and again once it resumed a conversation.
const TITLE_WINDOW_MS: u64 = 30_000;

#[derive(Debug, Default)]
pub(crate) struct SessionTitles {
    claude_conversations: HashMap<String, ClaudeConversation>,
    prompts_since_check: HashMap<String, u32>,
}

impl SessionTitles {
    pub(crate) fn forget_session(&mut self, session_id: &str) {
        self.claude_conversations.remove(session_id);
        self.prompts_since_check.remove(session_id);
    }
}

#[derive(Debug)]
struct ClaudeConversation {
    runtime_epoch: u64,
    transcript_path: std::path::PathBuf,
    seen_at_epoch_ms: u64,
}

/// One bounded question to Claude's live record, planned under the core lock
/// and answered outside it.
#[derive(Debug, Clone)]
pub struct ClaudeTitleCheck {
    pub session_id: String,
    pub transcript_path: std::path::PathBuf,
    pub native_session_id: String,
    runtime_epoch: u64,
}

impl CoreRuntime {
    /// Remembers where a Claude conversation that just started, resumed, or got
    /// a prompt lives, so its generated title can be read.
    pub(crate) fn watch_claude_title(
        &mut self,
        session_id: &str,
        runtime_epoch: u64,
        transcript_path: std::path::PathBuf,
        seen_at_epoch_ms: u64,
    ) {
        self.session_titles.claude_conversations.insert(
            session_id.to_owned(),
            ClaudeConversation {
                runtime_epoch,
                transcript_path,
                seen_at_epoch_ms,
            },
        );
    }

    pub fn plan_claude_title_checks(&mut self, now_epoch_ms: u64) -> Vec<ClaudeTitleCheck> {
        let observations = &self.agent_observations;
        self.session_titles
            .claude_conversations
            .retain(|session_id, conversation| {
                observations.get(session_id).is_some_and(|capability| {
                    capability.runtime_epoch == conversation.runtime_epoch
                })
            });
        self.session_titles
            .claude_conversations
            .iter()
            .filter(|(session_id, conversation)| {
                self.claude_turn_watches.contains_key(*session_id)
                    || now_epoch_ms.saturating_sub(conversation.seen_at_epoch_ms) <= TITLE_WINDOW_MS
            })
            .filter_map(|(session_id, conversation)| {
                let session = self.running_claude_agent_session(session_id)?;
                if !self.takes_provider_title(session) {
                    return None;
                }
                Some(ClaudeTitleCheck {
                    session_id: session_id.clone(),
                    transcript_path: conversation.transcript_path.clone(),
                    native_session_id: session.resume_ref.as_ref()?.native_session_id.clone(),
                    runtime_epoch: conversation.runtime_epoch,
                })
            })
            .collect()
    }

    /// Applies a title read for `check` after revalidating that the same
    /// conversation still runs and still takes one.
    pub fn apply_claude_title(
        &mut self,
        check: &ClaudeTitleCheck,
        title: &str,
    ) -> Result<bool, CoreError> {
        let title = valid_title(title)?;
        let session = self
            .running_claude_agent_session(&check.session_id)
            .filter(|session| {
                session.runtime_epoch == check.runtime_epoch
                    && session.resume_ref.as_ref().is_some_and(|reference| {
                        reference.native_session_id == check.native_session_id
                    })
            })
            .ok_or(CoreError::CapabilityDenied)?;
        if !self.takes_provider_title(session) || session.name.as_deref() == Some(title) {
            return Ok(false);
        }
        self.store
            .rename_session(
                &self.write_authority,
                &check.session_id,
                Some(title.to_owned()),
                SessionNaming::Automatic,
            )
            .map_err(store_error)?;
        Ok(true)
    }

    /// MCP `set_session_title`: the Agent names its own Session for the work
    /// it does now. A title that is not the Agent's to change stays, and the
    /// answer says so instead of failing, so the Agent does not try again.
    pub fn set_session_title(&mut self, token: &str, title: &str) -> Result<Value, CoreError> {
        let principal = self.mcp_authorizer.authenticate(token)?;
        if principal.role() != &crate::session_launch::AgentMcpRole::Interactive {
            return Err(CoreError::CapabilityDenied);
        }
        let title = valid_title(title)?;
        let session = self
            .store
            .sessions()
            .iter()
            .find(|session| {
                session.id == principal.session_id()
                    && session.kind == SessionKind::Agent
                    && session.lifecycle_state == "running"
                    && session.runtime_epoch == principal.runtime_epoch()
            })
            .ok_or(CoreError::CapabilityDenied)?;
        if session.name_is_fixed() || self.shows_task_title(session) {
            return Ok(json!({ "status": "kept", "title": session.name }));
        }
        let status = if session.name.as_deref() == Some(title) {
            "unchanged"
        } else {
            "updated"
        };
        // Even an unchanged title is now the Agent's own choice, so a later
        // provider title no longer replaces it.
        if status == "updated" || session.naming != SessionNaming::AgentManaged {
            self.store
                .rename_session(
                    &self.write_authority,
                    principal.session_id(),
                    Some(title.to_owned()),
                    SessionNaming::AgentManaged,
                )
                .map_err(store_error)?;
        }
        self.session_titles
            .prompts_since_check
            .insert(principal.session_id().to_owned(), 0);
        Ok(json!({ "status": status, "title": title }))
    }

    /// Counts one submitted prompt and, when a check is due, returns the
    /// context that asks the Agent whether its title still fits. Only a
    /// Session whose Agent may change the title is ever asked. A fork usually
    /// starts other work than its source, so its first prompt is a check too.
    pub(crate) fn session_title_check_for_prompt(&mut self, session_id: &str) -> Option<String> {
        let session = self.running_claude_agent_session(session_id)?;
        let title = session.name.clone()?;
        let prompts_before = if crate::session_launch::holds_fork_name(session) {
            PROMPTS_PER_TITLE_CHECK - 1
        } else {
            0
        };
        if session.naming.is_fixed()
            || self
                .mcp_authorizer
                .role_for_session(session_id, session.runtime_epoch)
                .ok()?
                != crate::session_launch::AgentMcpRole::Interactive
        {
            return None;
        }
        let prompts = self
            .session_titles
            .prompts_since_check
            .entry(session_id.to_owned())
            .or_insert(prompts_before);
        *prompts += 1;
        if *prompts < PROMPTS_PER_TITLE_CHECK {
            return None;
        }
        *prompts = 0;
        termloop_invocation::session_title_check_context(&title).ok()
    }

    /// A Session that moved into a Task shows that Task's title, so a title
    /// derived for its earlier work gives way. A name the user gave stays.
    pub(crate) fn yield_session_title_to_task(&mut self, session_id: &str) {
        let yields = self
            .store
            .sessions()
            .iter()
            .find(|session| session.id == session_id)
            .is_some_and(|session| {
                !session.naming.is_fixed()
                    && session.name.is_some()
                    && self.task_holding_session_cwd(session).is_some()
            });
        if yields {
            let _ = self.store.rename_session(
                &self.write_authority,
                session_id,
                None,
                SessionNaming::Automatic,
            );
        }
    }

    fn takes_provider_title(&self, session: &SessionRecord) -> bool {
        session.naming == SessionNaming::Automatic && !self.shows_task_title(session)
    }

    /// Clients show a nameless Session in a Task's worktree under that Task's
    /// title, and any name would outrank it.
    fn shows_task_title(&self, session: &SessionRecord) -> bool {
        session.name.is_none() && self.task_holding_session_cwd(session).is_some()
    }
}

fn valid_title(title: &str) -> Result<&str, CoreError> {
    let title = title.trim();
    if title.is_empty()
        || title.chars().count() > crate::session_launch::SESSION_NAME_MAX_CHARS
        || title.chars().any(char::is_control)
    {
        return Err(CoreError::InvalidParams("title".into()));
    }
    Ok(title)
}

#[cfg(test)]
mod tests;
