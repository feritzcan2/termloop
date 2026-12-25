//! One request to Slack's Web API and what its answer means.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use reqwest::Client;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue, RETRY_AFTER};
use serde_json::Value;
use termloop_platform::SecureSecret;
use zeroize::Zeroizing;

use super::percent::encode_path_segment;

const API_BASE: &str = "https://slack.com/api";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// A page of messages is by far the largest answer.
const RESPONSE_MAX_BYTES: usize = 4 * 1024 * 1024;
const RETRY_AFTER_DEFAULT_SECONDS: u64 = 30;
const RETRY_AFTER_MAX_SECONDS: u64 = 3_600;

/// Why Slack did not do something. Never holds what Slack answered, except
/// the name of a scope.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SlackFailure {
    #[error("Slack does not accept the key")]
    Rejected,
    /// With the scope Slack named, if it did.
    #[error("the Slack App lacks a scope")]
    ScopeMissing(Option<String>),
    #[error("Slack is limiting requests")]
    RateLimited { retry_after: Duration },
    /// Nothing was sent.
    #[error("Slack could not be reached")]
    Unreachable,
    /// It may have been done: Slack got the request, but no answer came back.
    #[error("Slack's answer is unknown")]
    Unclear,
    /// The bot is not in this channel, or there is no such channel.
    #[error("the bot cannot use this Slack channel")]
    ChannelClosed,
    /// The person, message or thread does not exist.
    #[error("Slack does not know it")]
    NotFound,
    #[error("Slack refused the request")]
    Refused,
}

impl SlackFailure {
    /// Whether the same request may work later without anybody's help.
    pub fn is_passing(&self) -> bool {
        matches!(
            self,
            Self::RateLimited { .. } | Self::Unreachable | Self::Unclear
        )
    }
}

/// Slack's Web API. Cheap to clone; holds no key.
#[derive(Clone)]
pub struct SlackApi {
    base: Arc<str>,
    client: Arc<OnceLock<Client>>,
    /// Only a test's own server on this machine is reached without TLS.
    local: bool,
}

impl Default for SlackApi {
    fn default() -> Self {
        Self {
            base: API_BASE.into(),
            client: Arc::default(),
            local: false,
        }
    }
}

pub(super) struct Answer {
    pub body: Value,
    pub headers: HeaderMap,
}

impl SlackApi {
    /// A fake Slack on this machine, `http://127.0.0.1:port`.
    #[cfg(any(test, feature = "test-support"))]
    pub fn local(base: &str) -> Self {
        assert!(base.starts_with("http://127.0.0.1:"));
        Self {
            base: base.into(),
            local: true,
            ..Self::default()
        }
    }

    pub(super) fn is_local(&self) -> bool {
        self.local
    }

    fn client(&self) -> Result<&Client, SlackFailure> {
        if self.client.get().is_none() {
            let client = Client::builder()
                .https_only(!self.local)
                .redirect(reqwest::redirect::Policy::none())
                .timeout(REQUEST_TIMEOUT)
                .user_agent("TermLoop-Teams/1")
                .build()
                .map_err(|_| SlackFailure::Unreachable)?;
            let _ = self.client.set(client);
        }
        self.client.get().ok_or(SlackFailure::Unreachable)
    }

    pub(super) async fn call(
        &self,
        key: &SecureSecret,
        method: &str,
        fields: &[(&str, &str)],
    ) -> Result<Answer, SlackFailure> {
        let mut bearer = Zeroizing::new(b"Bearer ".to_vec());
        bearer.extend_from_slice(key.expose());
        let mut bearer = HeaderValue::from_bytes(&bearer).map_err(|_| SlackFailure::Rejected)?;
        bearer.set_sensitive(true);
        let form = fields
            .iter()
            .map(|(name, value)| format!("{name}={}", encode_path_segment(value)))
            .collect::<Vec<_>>()
            .join("&");
        // A `reqwest::Error` names the URL, so it is only ever classified.
        let mut response = self
            .client()?
            .post(format!("{}/{method}", self.base))
            .header(AUTHORIZATION, bearer)
            .header(
                CONTENT_TYPE,
                "application/x-www-form-urlencoded; charset=utf-8",
            )
            .body(form)
            .send()
            .await
            .map_err(|error| {
                if error.is_connect() || error.is_builder() {
                    SlackFailure::Unreachable
                } else {
                    SlackFailure::Unclear
                }
            })?;
        let status = response.status();
        let headers = response.headers().clone();
        if status.as_u16() == 429 {
            return Err(rate_limited(&headers));
        }
        if !status.is_success() {
            return Err(SlackFailure::Unclear);
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| SlackFailure::Unclear)? {
            if body.len() + chunk.len() > RESPONSE_MAX_BYTES {
                return Err(SlackFailure::Unclear);
            }
            body.extend_from_slice(&chunk);
        }
        let body: Value = serde_json::from_slice(&body).map_err(|_| SlackFailure::Unclear)?;
        if body["ok"] == true {
            Ok(Answer { body, headers })
        } else {
            Err(refusal(&body, &headers))
        }
    }
}

fn rate_limited(headers: &HeaderMap) -> SlackFailure {
    let seconds = headers
        .get(RETRY_AFTER)
        .and_then(|value| value.to_str().ok()?.trim().parse::<u64>().ok())
        .unwrap_or(RETRY_AFTER_DEFAULT_SECONDS)
        .clamp(1, RETRY_AFTER_MAX_SECONDS);
    SlackFailure::RateLimited {
        retry_after: Duration::from_secs(seconds),
    }
}

fn refusal(body: &Value, headers: &HeaderMap) -> SlackFailure {
    match body["error"].as_str().unwrap_or_default() {
        "invalid_auth"
        | "not_authed"
        | "account_inactive"
        | "token_revoked"
        | "token_expired"
        | "not_allowed_token_type"
        | "org_login_required"
        | "team_access_not_granted" => SlackFailure::Rejected,
        "missing_scope" => {
            SlackFailure::ScopeMissing(body["needed"].as_str().and_then(first_scope))
        }
        "ratelimited" | "rate_limited" => rate_limited(headers),
        "internal_error" | "fatal_error" | "service_unavailable" | "request_timeout" => {
            SlackFailure::Unclear
        }
        "channel_not_found"
        | "not_in_channel"
        | "is_archived"
        | "method_not_supported_for_channel_type" => SlackFailure::ChannelClosed,
        "user_not_found" | "user_not_visible" | "users_not_found" | "bot_not_found"
        | "thread_not_found" | "message_not_found" => SlackFailure::NotFound,
        _ => SlackFailure::Refused,
    }
}

/// Slack names several scopes of which any would do, separated by commas.
fn first_scope(needed: &str) -> Option<String> {
    let scope = needed.split(',').next()?.trim();
    ((1..=64).contains(&scope.len())
        && scope
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || matches!(byte, b':' | b'_' | b'.' | b'-')))
    .then(|| scope.to_owned())
}
