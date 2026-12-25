//! The one private document that holds the passwords of package registries.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use super::{RegistryCredential, RegistryHost};

const STORED_VERSION: u32 = 1;

/// What a registry last said to a stored password.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RegistryAcceptance {
    /// It was not asked yet.
    Unchecked,
    Accepted,
    Rejected,
}

#[derive(Debug, Clone)]
pub struct StoredRegistry {
    pub credential: RegistryCredential,
    pub acceptance: RegistryAcceptance,
    /// Since when it is accepted, rejected, or unchecked.
    pub since_epoch_ms: u64,
    pub given_at_epoch_ms: u64,
}

pub type StoredRegistries = BTreeMap<RegistryHost, StoredRegistry>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Document {
    version: u32,
    registries: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Entry {
    host: RegistryHost,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    user_name: Option<String>,
    password: String,
    acceptance: RegistryAcceptance,
    since_epoch_ms: u64,
    given_at_epoch_ms: u64,
}

impl Drop for Entry {
    fn drop(&mut self) {
        self.password.zeroize();
    }
}

pub fn to_document(stored: &StoredRegistries) -> Option<Zeroizing<Vec<u8>>> {
    let registries = stored
        .iter()
        .map(|(host, registry)| {
            Some(Entry {
                host: host.clone(),
                user_name: registry.credential.user.clone(),
                password: String::from_utf8(registry.credential.password.expose().to_vec()).ok()?,
                acceptance: registry.acceptance,
                since_epoch_ms: registry.since_epoch_ms,
                given_at_epoch_ms: registry.given_at_epoch_ms,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    serde_json::to_vec(&Document {
        version: STORED_VERSION,
        registries,
    })
    .ok()
    .map(Zeroizing::new)
}

pub fn from_document(bytes: &[u8]) -> Option<StoredRegistries> {
    let document: Document = serde_json::from_slice(bytes).ok()?;
    if document.version != STORED_VERSION {
        return None;
    }
    document
        .registries
        .iter()
        .map(|entry| {
            let credential =
                RegistryCredential::new(entry.user_name.as_deref(), entry.password.as_bytes())
                    .ok()?;
            Some((
                entry.host.clone(),
                StoredRegistry {
                    credential,
                    acceptance: entry.acceptance,
                    since_epoch_ms: entry.since_epoch_ms,
                    given_at_epoch_ms: entry.given_at_epoch_ms,
                },
            ))
        })
        .collect()
}
