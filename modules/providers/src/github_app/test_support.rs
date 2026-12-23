//! A GitHub App and a GitHub that exist only in a test: a key generated on
//! the spot, and an App API answered from a script.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use aws_lc_rs::encoding::AsDer as _;
use aws_lc_rs::rsa::{KeyPair, KeySize};
use aws_lc_rs::signature::KeyPair as _;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use termloop_platform::SecureSecret;
use zeroize::Zeroizing;

use super::{
    GitHubAppApi, GitHubAppApiFailure, GitHubAppApiMethod, GitHubAppApiRequest,
    GitHubAppApiResponse, GitHubAppIdentity, GitHubAppRegistration,
};

pub const TEST_APP_ID: u64 = 4_242;
/// 2026-12-22T12:00:00Z.
pub const TEST_NOW_EPOCH_MS: u64 = 1_797_940_800_000;

pub struct TestAppKey {
    /// PKCS#1, as GitHub issues it.
    pub pem: String,
    pub pkcs8_pem: String,
    pub public_key: Vec<u8>,
}

fn pem(label: &str, der: &[u8]) -> String {
    let encoded = STANDARD.encode(der);
    let lines = encoded
        .as_bytes()
        .chunks(64)
        .map(|line| std::str::from_utf8(line).expect("base64"))
        .collect::<Vec<_>>()
        .join("\n");
    format!("-----BEGIN {label}-----\n{lines}\n-----END {label}-----\n")
}

/// One key per test process: generating one is slow.
pub fn test_app_key() -> &'static TestAppKey {
    static KEY: OnceLock<TestAppKey> = OnceLock::new();
    KEY.get_or_init(|| {
        /// The PKCS#8 header before a 2048-bit PKCS#1 key.
        const PKCS8_PREFIX_BYTES: usize = 26;
        let key = KeyPair::generate(KeySize::Rsa2048).expect("test key");
        let pkcs8 = key.as_der().expect("test key document");
        TestAppKey {
            pem: pem("RSA PRIVATE KEY", &pkcs8.as_ref()[PKCS8_PREFIX_BYTES..]),
            pkcs8_pem: pem("PRIVATE KEY", pkcs8.as_ref()),
            public_key: key.public_key().as_ref().to_vec(),
        }
    })
}

pub fn test_app_registration(app_id: u64) -> GitHubAppRegistration {
    GitHubAppRegistration::new(
        GitHubAppIdentity {
            app_id,
            slug: "termloop-teams-acme".into(),
            name: "TermLoop Teams Acme".into(),
            owner_login: "acme".into(),
            html_url: "https://github.com/apps/termloop-teams-acme".into(),
            client_id: Some("Iv23test".into()),
        },
        SecureSecret::new(test_app_key().pem.clone().into_bytes()).expect("key"),
        SecureSecret::new(b"webhook-secret-value".to_vec()),
    )
    .expect("test registration")
}

/// What a request was, with its bearer and body in the open for assertions.
#[derive(Debug, Clone, PartialEq)]
pub struct SeenRequest {
    pub method: GitHubAppApiMethod,
    pub path: String,
    pub bearer: Option<String>,
    pub body: Value,
}

type Answer =
    dyn Fn(&SeenRequest) -> Result<GitHubAppApiResponse, GitHubAppApiFailure> + Send + Sync;

pub struct FakeGitHubAppApi {
    answer: Box<Answer>,
    seen: Mutex<Vec<SeenRequest>>,
    now: Mutex<u64>,
}

pub fn answer(status: u16, body: Value) -> Result<GitHubAppApiResponse, GitHubAppApiFailure> {
    Ok(GitHubAppApiResponse {
        status,
        rate_limited: status == 429,
        retry_after_seconds: None,
        oauth_scopes: None,
        token_expiration: None,
        body: Zeroizing::new(body.to_string().into_bytes()),
    })
}

/// An access token that exists only in a test.
pub const TEST_ACCESS_TOKEN: &str = "github_pat_invented-token-value";

/// GitHub as the access token of the account `ada` (id 501) sees it: the
/// private repository `acme/widgets`, and nobody's App.
pub fn answer_to_ada(request: &SeenRequest) -> Result<GitHubAppApiResponse, GitHubAppApiFailure> {
    match request.path.as_str() {
        "/user" => answer(200, json!({ "login": "ada", "id": 501 })),
        "/users/acme" => answer(200, json!({ "login": "acme", "id": 9 })),
        "/repos/acme/widgets" => answer(
            200,
            json!({
                "full_name": "acme/widgets", "private": true, "archived": false,
                "default_branch": "main", "permissions": { "push": true, "pull": true },
            }),
        ),
        "/repos/acme/widgets/commits?per_page=1" => answer(200, json!([{ "sha": "a".repeat(40) }])),
        path if path.starts_with("/repos/acme/widgets/") => answer(200, json!([])),
        _ => answer(404, json!({ "message": "Not Found" })),
    }
}

impl FakeGitHubAppApi {
    pub fn new(
        answer: impl Fn(&SeenRequest) -> Result<GitHubAppApiResponse, GitHubAppApiFailure>
        + Send
        + Sync
        + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            answer: Box::new(answer),
            seen: Mutex::default(),
            now: Mutex::new(TEST_NOW_EPOCH_MS),
        })
    }

    /// Installed on every repository of the owner `acme`, nowhere else.
    pub fn installed_on_acme() -> Arc<Self> {
        Self::new(|request| {
            if request.path.starts_with("/repos/acme/") {
                answer(200, json!({ "id": 77, "suspended_at": null }))
            } else if request.path == "/app/installations/77/access_tokens" {
                answer(
                    201,
                    json!({ "token": "ghs_test-token", "expires_at": "2026-12-22T13:00:00Z" }),
                )
            } else {
                answer(404, json!({ "message": "Not Found" }))
            }
        })
    }

    pub fn seen(&self) -> Vec<SeenRequest> {
        self.seen.lock().expect("seen").clone()
    }

    pub fn advance(&self, milliseconds: u64) {
        *self.now.lock().expect("clock") += milliseconds;
    }
}

impl GitHubAppApi for FakeGitHubAppApi {
    fn send(
        &self,
        request: &GitHubAppApiRequest,
        _timeout: Duration,
    ) -> Result<GitHubAppApiResponse, GitHubAppApiFailure> {
        let seen = SeenRequest {
            method: request.method,
            path: request.path.clone(),
            bearer: request
                .bearer
                .as_ref()
                .map(|bearer| String::from_utf8_lossy(bearer.expose()).into_owned()),
            body: request
                .body
                .as_deref()
                .and_then(|body| serde_json::from_slice(body).ok())
                .unwrap_or(Value::Null),
        };
        self.seen.lock().expect("seen").push(seen.clone());
        (self.answer)(&seen)
    }

    fn now_epoch_ms(&self) -> u64 {
        *self.now.lock().expect("clock")
    }
}
