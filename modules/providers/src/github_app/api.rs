//! The few requests a GitHub App makes as itself. `gh` cannot make them: it
//! sends its token as `token`, and GitHub takes an App's JWT only as
//! `Bearer`, which `gh` would need in argv.

use std::io::Read as _;
use std::sync::OnceLock;
use std::time::Duration;

use reqwest::StatusCode;
use reqwest::blocking::Client;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderValue, RETRY_AFTER};
use serde_json::Value;
use termloop_platform::SecureSecret;
use zeroize::Zeroizing;

const API_BASE: &str = "https://api.github.com";
const API_VERSION: &str = "2022-11-28";
/// A page of repositories is by far the largest answer.
const RESPONSE_MAX_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitHubAppApiMethod {
    Get,
    Post,
    Patch,
}

/// One request below `https://api.github.com`. `path` may hold a one-time
/// code, so `Debug` shows neither it, the bearer, nor the body.
pub struct GitHubAppApiRequest {
    pub method: GitHubAppApiMethod,
    pub path: String,
    pub bearer: Option<SecureSecret>,
    pub body: Option<Vec<u8>>,
}

impl std::fmt::Debug for GitHubAppApiRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GitHubAppApiRequest")
            .field("method", &self.method)
            .finish_non_exhaustive()
    }
}

/// GitHub's answer. The body may hold a token or a private key.
pub struct GitHubAppApiResponse {
    pub status: u16,
    pub rate_limited: bool,
    pub retry_after_seconds: Option<u64>,
    /// The scopes of a classic access token; GitHub sends none for any other.
    pub oauth_scopes: Option<String>,
    /// When the access token used expires, in GitHub's words.
    pub token_expiration: Option<String>,
    pub body: Zeroizing<Vec<u8>>,
}

impl GitHubAppApiResponse {
    /// GitHub's own `message` of an error answer, only ever compared.
    pub(super) fn message(&self) -> Option<String> {
        serde_json::from_slice::<Value>(&self.body)
            .ok()?
            .get("message")?
            .as_str()
            .map(str::to_owned)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitHubAppApiFailure {
    Timeout,
    Offline,
    Unreadable,
}

/// GitHub's App API and the clock its answers are judged by.
pub trait GitHubAppApi: Send + Sync {
    /// Blocking; never call under the core lock.
    fn send(
        &self,
        request: &GitHubAppApiRequest,
        timeout: Duration,
    ) -> Result<GitHubAppApiResponse, GitHubAppApiFailure>;

    fn now_epoch_ms(&self) -> u64 {
        termloop_platform::current_epoch_ms()
    }
}

/// The real API: HTTPS only, no redirects, bounded answers.
#[derive(Default)]
pub(super) struct HttpsGitHubAppApi {
    client: OnceLock<Client>,
}

impl HttpsGitHubAppApi {
    fn client(&self) -> Result<&Client, GitHubAppApiFailure> {
        if self.client.get().is_none() {
            let client = Client::builder()
                .https_only(true)
                .redirect(reqwest::redirect::Policy::none())
                .user_agent("TermLoop-Teams/1")
                .build()
                .map_err(|_| GitHubAppApiFailure::Offline)?;
            let _ = self.client.set(client);
        }
        self.client.get().ok_or(GitHubAppApiFailure::Offline)
    }
}

// A `reqwest::Error` names the URL, so it is only ever classified.
fn failure(error: &reqwest::Error) -> GitHubAppApiFailure {
    if error.is_timeout() {
        GitHubAppApiFailure::Timeout
    } else {
        GitHubAppApiFailure::Offline
    }
}

impl GitHubAppApi for HttpsGitHubAppApi {
    fn send(
        &self,
        request: &GitHubAppApiRequest,
        timeout: Duration,
    ) -> Result<GitHubAppApiResponse, GitHubAppApiFailure> {
        let client = self.client()?;
        let url = format!("{API_BASE}{}", request.path);
        let mut builder = match request.method {
            GitHubAppApiMethod::Get => client.get(url),
            GitHubAppApiMethod::Post => client.post(url),
            GitHubAppApiMethod::Patch => client.patch(url),
        }
        .timeout(timeout)
        .header(ACCEPT, "application/vnd.github+json")
        .header("X-GitHub-Api-Version", API_VERSION);
        if let Some(bearer) = &request.bearer {
            let mut value = Zeroizing::new(b"Bearer ".to_vec());
            value.extend_from_slice(bearer.expose());
            let mut header =
                HeaderValue::from_bytes(&value).map_err(|_| GitHubAppApiFailure::Unreadable)?;
            header.set_sensitive(true);
            builder = builder.header(AUTHORIZATION, header);
        }
        if let Some(body) = &request.body {
            builder = builder
                .header(CONTENT_TYPE, "application/json")
                .body(body.clone());
        }
        let response = builder.send().map_err(|error| failure(&error))?;
        let status = response.status();
        let text = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(|value| value.trim().to_owned())
        };
        let header = |name: &str| text(name).and_then(|value| value.parse::<u64>().ok());
        let oauth_scopes = text("x-oauth-scopes");
        let token_expiration = text("github-authentication-token-expiration");
        let retry_after_seconds = header(RETRY_AFTER.as_str());
        let rate_limited = status == StatusCode::TOO_MANY_REQUESTS
            || (status == StatusCode::FORBIDDEN
                && (retry_after_seconds.is_some() || header("x-ratelimit-remaining") == Some(0)));
        let mut body = Zeroizing::new(Vec::new());
        response
            .take(RESPONSE_MAX_BYTES + 1)
            .read_to_end(&mut body)
            .map_err(|_| GitHubAppApiFailure::Offline)?;
        if body.len() as u64 > RESPONSE_MAX_BYTES {
            return Err(GitHubAppApiFailure::Unreadable);
        }
        Ok(GitHubAppApiResponse {
            status: status.as_u16(),
            rate_limited,
            retry_after_seconds,
            oauth_scopes,
            token_expiration,
            body,
        })
    }
}
