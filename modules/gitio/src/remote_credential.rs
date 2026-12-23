//! The one credential a clone or fetch from github.com may be given, in place
//! of the OS user's own Git credential helpers.

use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use termloop_platform::{CommandOutcome, SecureSecret};

use crate::command::injected_git_config;
use crate::{GitError, GitOperation, GitRunner};

/// Access to one github.com repository. It reaches Git only through the
/// environment of the one command that talks to GitHub, and while it is given
/// no credential helper, prompt, hook, or other transport is used: a refused
/// credential fails and never becomes somebody else's.
#[derive(Clone)]
pub struct GitHubReadCredential {
    location: String,
    /// The whole `Authorization` header value.
    authorization: Arc<SecureSecret>,
}

impl std::fmt::Debug for GitHubReadCredential {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("GitHubReadCredential(<redacted>)")
    }
}

impl GitHubReadCredential {
    pub fn new(
        owner: &str,
        repository: &str,
        authorization: SecureSecret,
    ) -> Result<Self, GitError> {
        let header = std::str::from_utf8(authorization.expose()).unwrap_or_default();
        if header.is_empty() || header.bytes().any(|byte| byte.is_ascii_control()) {
            return Err(GitError::ParseFailed {
                operation: GitOperation::FetchRemoteBranch,
            });
        }
        Ok(Self {
            location: github_location(owner, repository, GitOperation::FetchRemoteBranch)?,
            authorization: Arc::new(authorization),
        })
    }

    pub(crate) fn location(&self) -> OsString {
        OsString::from(&self.location)
    }

    fn environment(&self) -> Vec<(OsString, OsString)> {
        let mut header = OsString::from("AUTHORIZATION: ");
        header.push(std::str::from_utf8(self.authorization.expose()).unwrap_or_default());
        let config = injected_git_config(termloop_platform::host_requires_long_path_opt_in())
            .into_iter()
            .map(|(key, value)| (key.into(), value.into()))
            .chain([
                // An empty value drops every helper configured before it.
                ("credential.helper".into(), OsString::new()),
                (
                    "core.hooksPath".into(),
                    termloop_platform::null_device_path().as_os_str().to_owned(),
                ),
                ("http.followRedirects".into(), "false".into()),
                ("http.sslVerify".into(), "true".into()),
                (HEADER_KEY.into(), OsString::new()),
                (HEADER_KEY.into(), header),
            ])
            .collect::<Vec<(OsString, OsString)>>();
        let mut environment: Vec<(OsString, OsString)> = vec![
            ("GIT_ALLOW_PROTOCOL".into(), "https".into()),
            // Set but empty: neither Git's nor SSH's helper is asked.
            ("GIT_ASKPASS".into(), OsString::new()),
            ("GIT_CONFIG_COUNT".into(), config.len().to_string().into()),
        ];
        for (index, (key, value)) in config.into_iter().enumerate() {
            environment.push((format!("GIT_CONFIG_KEY_{index}").into(), key));
            environment.push((format!("GIT_CONFIG_VALUE_{index}").into(), value));
        }
        environment
    }
}

const HEADER_KEY: &str = "http.https://github.com/.extraHeader";

/// `https://github.com/<owner>/<repository>.git` for plain names only.
pub(crate) fn github_location(
    owner: &str,
    repository: &str,
    operation: GitOperation,
) -> Result<String, GitError> {
    let plain = |value: &str| {
        !value.is_empty()
            && !value.starts_with(['.', '-'])
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    };
    if !plain(owner) || !plain(repository) {
        return Err(GitError::ParseFailed { operation });
    }
    Ok(format!("https://github.com/{owner}/{repository}.git"))
}

impl GitRunner {
    /// This runner, cloning and fetching from github.com with `credential`
    /// only. Everything else it runs never sees it.
    pub fn with_read_credential(mut self, credential: Option<GitHubReadCredential>) -> Self {
        self.read_credential = credential;
        self
    }

    pub fn has_read_credential(&self) -> bool {
        self.read_credential.is_some()
    }

    /// Runs one clone or fetch with `credential`.
    pub(crate) fn execute_with_credential(
        &self,
        operation: GitOperation,
        cwd: &Path,
        args: Vec<OsString>,
        credential: &GitHubReadCredential,
        timeout: Duration,
    ) -> Result<CommandOutcome, GitError> {
        self.execute_prepared(
            operation,
            cwd,
            args,
            credential.environment(),
            &["GIT_CURL_VERBOSE", "GIT_SSL_NO_VERIFY"],
            None,
            timeout,
        )
    }
}

#[cfg(test)]
mod tests;
