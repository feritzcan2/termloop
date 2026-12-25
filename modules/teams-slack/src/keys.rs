//! The two keys of the company's Slack App and the workspace they belong to.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use termloop_platform::SecureSecret;
use zeroize::{Zeroize, Zeroizing};

const STORED_VERSION: u32 = 1;
const KEY_MAX_BYTES: usize = 512;

/// Never printed.
#[derive(Clone)]
pub struct SlackKeys {
    pub(super) bot: Arc<SecureSecret>,
    pub(super) app: Arc<SecureSecret>,
}

impl std::fmt::Debug for SlackKeys {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("SlackKeys(<redacted>)")
    }
}

/// Which of the keys does not look like one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlackKeysMalformed {
    BotToken,
    AppToken,
}

fn key(value: &[u8], prefix: &[u8]) -> Option<Arc<SecureSecret>> {
    // Copied with a stray line end or space around it more often than not.
    let value = value.trim_ascii();
    (value.len() > prefix.len()
        && value.len() <= KEY_MAX_BYTES
        && value.starts_with(prefix)
        && value.iter().all(u8::is_ascii_graphic))
    .then(|| SecureSecret::new(value.to_vec()).map(Arc::new))
    .flatten()
}

impl SlackKeys {
    pub fn new(bot: &[u8], app: &[u8]) -> Result<Self, SlackKeysMalformed> {
        Ok(Self {
            bot: key(bot, b"xoxb-").ok_or(SlackKeysMalformed::BotToken)?,
            app: key(app, b"xapp-").ok_or(SlackKeysMalformed::AppToken)?,
        })
    }

    /// The App an app-level key belongs to. Slack writes it into the key,
    /// `xapp-1-A0123-…`; it does not promise to, so `None` is no fault.
    pub fn app_of_app_key(&self) -> Option<&str> {
        let id = std::str::from_utf8(self.app.expose())
            .ok()?
            .split('-')
            .nth(2)?;
        (id.len() > 1
            && id.starts_with('A')
            && id
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit()))
        .then_some(id)
    }
}

/// The public facts of the connected workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SlackWorkspace {
    pub id: String,
    pub name: String,
    pub bot_user_id: String,
    pub bot_name: String,
    pub connected_at_epoch_ms: u64,
}

/// What the private file holds.
#[derive(Debug, Clone)]
pub struct SlackStored {
    pub keys: SlackKeys,
    pub workspace: SlackWorkspace,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct StoredDocument {
    version: u32,
    bot_token: String,
    app_token: String,
    workspace: SlackWorkspace,
}

impl Drop for StoredDocument {
    fn drop(&mut self) {
        self.bot_token.zeroize();
        self.app_token.zeroize();
    }
}

impl SlackStored {
    pub fn to_private_document(&self) -> Option<Zeroizing<Vec<u8>>> {
        let text = |secret: &SecureSecret| String::from_utf8(secret.expose().to_vec()).ok();
        serde_json::to_vec(&StoredDocument {
            version: STORED_VERSION,
            bot_token: text(&self.keys.bot)?,
            app_token: text(&self.keys.app)?,
            workspace: self.workspace.clone(),
        })
        .ok()
        .map(Zeroizing::new)
    }

    pub fn from_private_document(bytes: &[u8]) -> Option<Self> {
        let stored: StoredDocument = serde_json::from_slice(bytes).ok()?;
        if stored.version != STORED_VERSION {
            return None;
        }
        Some(Self {
            keys: SlackKeys::new(stored.bot_token.as_bytes(), stored.app_token.as_bytes()).ok()?,
            workspace: stored.workspace.clone(),
        })
    }
}
