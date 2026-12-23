//! The server's own GitHub App: where its identity and private key are kept,
//! and which App the daemon's GitHub client acts as.
//!
//! The App is one private document in the daemon's state directory, apart
//! from the state document: secrets never enter durable state, a snapshot,
//! or a log. A stored document that cannot be used is never treated as "no
//! App": that would quietly put a person's name on the App's writes.

pub(crate) mod git_access;
mod repository_list;
mod setup;
mod stored_tokens;

pub use repository_list::GitHubRepositoryListPlan;
pub(crate) use setup::GitHubAppSetup;
pub use setup::{
    GITHUB_APP_STATE_TTL_MS, GitHubAppCompletion, GitHubAppRefusal, GitHubAppRemoval,
    GitHubAppStatusPlan,
};

pub use stored_tokens::{
    GITHUB_TOKENS_DIRECTORY, GitHubTokenAddition, GitHubTokenChoice, GitHubTokenChoiceCancellation,
    GitHubTokenDiscovery, GitHubTokenRecheck, GitHubTokenRefusal, GitHubTokenRemoval,
    GitHubTokenStore, GitHubTokenStoreError, PendingTokenChoices,
};

use std::path::{Path, PathBuf};

use termloop_providers::GitHubAppRegistration;

use crate::CoreRuntime;

/// Under the state directory; its directory and file are private to the
/// daemon's OS user.
pub const GITHUB_APP_DIRECTORY: &str = "github-app";
const GITHUB_APP_FILE: &str = "app.json";
const DOCUMENT_MAX_BYTES: usize = 64 * 1024;

/// Reads and writes the one stored App. Blocking file access.
#[derive(Debug, Clone)]
pub struct GitHubAppStore {
    directory: PathBuf,
}

/// The document exists but could not be read or written. Deliberately says
/// nothing about its content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the stored GitHub App could not be read or written")]
pub struct GitHubAppStoreError;

impl GitHubAppStore {
    pub fn new(state_directory: &Path) -> Self {
        Self {
            directory: state_directory.join(GITHUB_APP_DIRECTORY),
        }
    }

    fn file(&self) -> PathBuf {
        self.directory.join(GITHUB_APP_FILE)
    }

    pub fn load(&self) -> Result<Option<GitHubAppRegistration>, GitHubAppStoreError> {
        let bytes =
            termloop_platform::read_bounded_file_if_present(&self.file(), DOCUMENT_MAX_BYTES)
                .map_err(|_| GitHubAppStoreError)?
                .map(zeroize::Zeroizing::new);
        match bytes {
            None => Ok(None),
            Some(bytes) => GitHubAppRegistration::from_private_document(&bytes)
                .map(Some)
                .ok_or(GitHubAppStoreError),
        }
    }

    pub fn save(&self, registration: &GitHubAppRegistration) -> Result<(), GitHubAppStoreError> {
        let document = registration
            .to_private_document()
            .ok_or(GitHubAppStoreError)?;
        termloop_platform::ensure_private_directory(&self.directory)
            .and_then(|()| termloop_platform::atomic_replace_private_file(&self.file(), &document))
            .map_err(|_| GitHubAppStoreError)
    }

    pub fn remove(&self) -> Result<(), GitHubAppStoreError> {
        termloop_platform::remove_file_if_present(&self.file())
            .map(|_| ())
            .map_err(|_| GitHubAppStoreError)
    }
}

impl CoreRuntime {
    /// Makes the GitHub client act as the App stored under
    /// `state_directory`, if there is one. Call it once that client exists,
    /// before anything uses it. `Err` when an App is stored but unusable:
    /// GitHub work that would be the App's then fails until it is removed.
    pub fn configure_github_app(
        &mut self,
        state_directory: &Path,
    ) -> Result<(), GitHubAppStoreError> {
        let Some(github) = &self.github_client else {
            return Ok(());
        };
        let store = GitHubAppStore::new(state_directory);
        let loaded = store.load();
        self.github_app.store = Some(store);
        let connected = match &loaded {
            Ok(None) => return Ok(()),
            Ok(Some(registration)) => github.app().connect(registration).is_ok(),
            Err(_) => false,
        };
        if !connected {
            github.app().mark_unusable();
            return Err(GitHubAppStoreError);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
