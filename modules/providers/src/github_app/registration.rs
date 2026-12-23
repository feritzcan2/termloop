//! One GitHub App: what may be shown of it, and what never may.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use termloop_platform::SecureSecret;
use zeroize::{Zeroize, Zeroizing};

use super::jwt::AppSigner;

const STORED_VERSION: u32 = 1;
const NAME_MAX_CHARS: usize = 100;
const SLUG_MAX_BYTES: usize = 100;
const CLIENT_ID_MAX_BYTES: usize = 100;
const OWNER_LOGIN_MAX_BYTES: usize = 100;
const URL_MAX_BYTES: usize = 300;
const GITHUB_URL_PREFIX: &str = "https://github.com/";

/// The public facts of the App. Names come from GitHub: untrusted text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubAppIdentity {
    pub app_id: u64,
    pub slug: String,
    pub name: String,
    pub owner_login: String,
    pub html_url: String,
    pub client_id: Option<String>,
}

impl GitHubAppIdentity {
    /// Where a repository owner installs the App.
    pub fn install_url(&self) -> String {
        format!("{GITHUB_URL_PREFIX}apps/{}/installations/new", self.slug)
    }

    fn is_valid(&self) -> bool {
        self.app_id > 0
            && !self.slug.is_empty()
            && self.slug.len() <= SLUG_MAX_BYTES
            && self
                .slug
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
            && !self.name.trim().is_empty()
            && self.name.chars().count() <= NAME_MAX_CHARS
            && !self.name.chars().any(char::is_control)
            && valid_owner_login(&self.owner_login)
            && self.html_url.starts_with(GITHUB_URL_PREFIX)
            && self.html_url.len() <= URL_MAX_BYTES
            && self.html_url.bytes().all(|byte| byte.is_ascii_graphic())
            && self.client_id.as_deref().is_none_or(|id| {
                !id.is_empty()
                    && id.len() <= CLIENT_ID_MAX_BYTES
                    && id.bytes().all(|byte| byte.is_ascii_graphic())
            })
    }
}

/// Managed users' logins also hold an underscore.
pub(super) fn valid_owner_login(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= OWNER_LOGIN_MAX_BYTES
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// The App with its secrets. Only its identity is ever printed.
#[derive(Clone)]
pub struct GitHubAppRegistration {
    identity: GitHubAppIdentity,
    private_key: Arc<SecureSecret>,
    webhook_secret: Option<Arc<SecureSecret>>,
}

impl std::fmt::Debug for GitHubAppRegistration {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GitHubAppRegistration")
            .field("identity", &self.identity)
            .finish_non_exhaustive()
    }
}

/// The document core keeps in the daemon's private state.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct StoredRegistration {
    version: u32,
    app_id: u64,
    slug: String,
    name: String,
    owner_login: String,
    html_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client_id: Option<String>,
    private_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    webhook_secret: Option<String>,
}

impl Drop for StoredRegistration {
    fn drop(&mut self) {
        self.private_key.zeroize();
        self.webhook_secret.zeroize();
    }
}

impl GitHubAppRegistration {
    /// `None` unless every public fact is well-formed and the key can sign.
    pub fn new(
        identity: GitHubAppIdentity,
        private_key_pem: SecureSecret,
        webhook_secret: Option<SecureSecret>,
    ) -> Option<Self> {
        (identity.is_valid() && AppSigner::from_pem(private_key_pem.expose()).is_some()).then(
            || Self {
                identity,
                private_key: Arc::new(private_key_pem),
                webhook_secret: webhook_secret.map(Arc::new),
            },
        )
    }

    pub fn identity(&self) -> &GitHubAppIdentity {
        &self.identity
    }

    pub(super) fn private_key(&self) -> &SecureSecret {
        &self.private_key
    }

    /// The private-state document. It holds the secrets: only for a file the
    /// daemon's OS user alone can read.
    pub fn to_private_document(&self) -> Option<Zeroizing<Vec<u8>>> {
        let text = |secret: &SecureSecret| String::from_utf8(secret.expose().to_vec()).ok();
        let stored = StoredRegistration {
            version: STORED_VERSION,
            app_id: self.identity.app_id,
            slug: self.identity.slug.clone(),
            name: self.identity.name.clone(),
            owner_login: self.identity.owner_login.clone(),
            html_url: self.identity.html_url.clone(),
            client_id: self.identity.client_id.clone(),
            private_key: text(&self.private_key)?,
            webhook_secret: match &self.webhook_secret {
                Some(secret) => Some(text(secret)?),
                None => None,
            },
        };
        serde_json::to_vec(&stored).ok().map(Zeroizing::new)
    }

    pub fn from_private_document(bytes: &[u8]) -> Option<Self> {
        let mut stored: StoredRegistration = serde_json::from_slice(bytes).ok()?;
        if stored.version != STORED_VERSION {
            return None;
        }
        let private_key = SecureSecret::new(std::mem::take(&mut stored.private_key).into_bytes())?;
        let webhook_secret = stored
            .webhook_secret
            .take()
            .and_then(|secret| SecureSecret::new(secret.into_bytes()));
        Self::new(
            GitHubAppIdentity {
                app_id: stored.app_id,
                slug: std::mem::take(&mut stored.slug),
                name: std::mem::take(&mut stored.name),
                owner_login: std::mem::take(&mut stored.owner_login),
                html_url: std::mem::take(&mut stored.html_url),
                client_id: stored.client_id.take(),
            },
            private_key,
            webhook_secret,
        )
    }
}
