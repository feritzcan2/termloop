//! What pushing a commit as the App or with the owner's stored token needs:
//! the permission to, the name it commits under, the pull request as GitHub
//! has it now, and the credential of one push. Nothing here ever falls back to
//! the server's personal login: without the App and a stored token each of
//! them fails.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::Value;
use termloop_platform::{MonotonicDeadline, SecureSecret};
use zeroize::Zeroizing;

use super::{
    Acting, AppAccess, GITHUB_APP_REQUEST_TIMEOUT, GitHubAppApiMethod, GitHubAppApiRequest,
    GitHubAppApiResponse, GitHubAppConnection, GitHubAppFailure, GitHubPermissionAccess,
    GitHubPermissionState, GitHubTokenPermission, INSTALLATION_ABSENT_TTL_MS, Installation,
    ReadyApp, RepositoryToken, repository_key, transport_failure,
};
use crate::GitHubRepository;

/// Whether the App or a stored token may push to a repository. A stored token
/// that surely may not is a failure of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitHubAppContentsAccess {
    NoApp,
    NotInstalled,
    Suspended,
    /// Installed without "Contents: Read and write", or its owner has not
    /// accepted it yet.
    ReadOnly,
    Write,
}

/// Who commits with a stored token: an agent, and nobody GitHub knows, so no
/// commit is ever shown as the token owner's own work.
const AGENT_NAME: &str = "TermLoop agent";
const AGENT_EMAIL: &str = "agent@termloop.invalid";

/// The App's bot, as GitHub writes it on commits made on github.com, or the
/// agent identity of a stored token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubAppBotAuthor {
    pub name: String,
    pub email: String,
}

/// One pull request as GitHub has it right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LivePullRequest {
    /// Open and not merged.
    pub open: bool,
    pub head_commit: String,
    pub head_branch: String,
    pub base_branch: String,
    pub default_branch: String,
    /// Its head branch is in the repository asked about, not in a fork.
    pub same_repository: bool,
}

impl GitHubAppConnection {
    /// Whether the App may push to `repository`. A missing permission is
    /// asked for again soon, so raising it on GitHub takes effect soon.
    pub fn contents_access(
        &self,
        repository: &GitHubRepository,
        timeout: Duration,
    ) -> Result<GitHubAppContentsAccess, GitHubAppFailure> {
        let app = self.app()?;
        if let Some(app) = &app {
            self.ask_again_soon(app, repository, |found| found.contents_write);
        }
        match self.acting(repository, timeout)? {
            Acting::App(_, found) => Ok(if found.suspended {
                GitHubAppContentsAccess::Suspended
            } else if found.contents_write {
                GitHubAppContentsAccess::Write
            } else {
                GitHubAppContentsAccess::ReadOnly
            }),
            Acting::Token(token) => {
                token.usable(self.api.now_epoch_ms())?;
                match token.permission(
                    repository,
                    GitHubTokenPermission::Contents,
                    GitHubPermissionAccess::Write,
                ) {
                    GitHubPermissionState::Missing => Err(GitHubAppFailure::TokenRefused),
                    GitHubPermissionState::Works | GitHubPermissionState::Unknown => {
                        Ok(GitHubAppContentsAccess::Write)
                    }
                }
            }
            Acting::Nobody if app.is_some() => Ok(GitHubAppContentsAccess::NotInstalled),
            Acting::Nobody => Ok(GitHubAppContentsAccess::NoApp),
        }
    }

    /// Forgets an installation that lacked something a while ago.
    pub(super) fn ask_again_soon(
        &self,
        app: &ReadyApp,
        repository: &GitHubRepository,
        suffices: impl Fn(Installation) -> bool,
    ) {
        let now = self.api.now_epoch_ms();
        let key = repository_key(repository);
        let mut cache = app.cache();
        if cache.installations.get(&key).is_some_and(|known| {
            known.found.is_some_and(|found| !suffices(found))
                && now.saturating_sub(known.asked_at_epoch_ms) >= INSTALLATION_ABSENT_TTL_MS
        }) {
            cache.installations.remove(&key);
        }
    }

    /// `<user id>+<slug>[bot]@users.noreply.github.com`: the bot account's
    /// own id, which is another number than the App's.
    pub fn bot_author(
        &self,
        repository: &GitHubRepository,
        timeout: Duration,
    ) -> Result<GitHubAppBotAuthor, GitHubAppFailure> {
        let app = match self.acting(repository, timeout)? {
            Acting::App(app, _) => app,
            Acting::Token(_) => {
                return Ok(GitHubAppBotAuthor {
                    name: AGENT_NAME.into(),
                    email: AGENT_EMAIL.into(),
                });
            }
            Acting::Nobody => return Err(GitHubAppFailure::Refused),
        };
        let login = format!("{}[bot]", app.identity.slug);
        let known = app.cache().bot_user_id;
        let id = match known {
            Some(id) => id,
            None => {
                let body = self.get_as_installation(
                    repository,
                    format!("/users/{}%5Bbot%5D", app.identity.slug),
                    timeout,
                )?;
                let id = body["id"]
                    .as_u64()
                    .filter(|id| {
                        *id > 0
                            && body["type"] == "Bot"
                            && body["login"]
                                .as_str()
                                .is_some_and(|found| found.eq_ignore_ascii_case(&login))
                    })
                    .ok_or(GitHubAppFailure::Malformed)?;
                app.cache().bot_user_id = Some(id);
                id
            }
        };
        Ok(GitHubAppBotAuthor {
            email: format!("{id}+{login}@users.noreply.github.com"),
            name: login,
        })
    }

    /// Never answered from a cache.
    pub fn live_pull_request(
        &self,
        repository: &GitHubRepository,
        number: u64,
        timeout: Duration,
    ) -> Result<LivePullRequest, GitHubAppFailure> {
        let body = self.get_as_installation(
            repository,
            format!(
                "/repos/{}/{}/pulls/{number}",
                repository.owner, repository.name
            ),
            timeout,
        )?;
        let text = |value: &Value| {
            value
                .as_str()
                .filter(|text| !text.is_empty() && !text.chars().any(char::is_control))
                .map(str::to_owned)
                .ok_or(GitHubAppFailure::Malformed)
        };
        if body["number"].as_u64() != Some(number) {
            return Err(GitHubAppFailure::Malformed);
        }
        let wanted = format!("{}/{}", repository.owner, repository.name);
        // A deleted fork has no head repository at all.
        let same_repository = ["head", "base"].iter().all(|side| {
            body[side]["repo"]["full_name"]
                .as_str()
                .is_some_and(|name| name.eq_ignore_ascii_case(&wanted))
        });
        Ok(LivePullRequest {
            open: body["state"] == "open" && body["merged"] == false,
            head_commit: text(&body["head"]["sha"])?,
            head_branch: text(&body["head"]["ref"])?,
            base_branch: text(&body["base"]["ref"])?,
            default_branch: text(&body["base"]["repo"]["default_branch"])?,
            same_repository,
        })
    }

    /// The `Authorization` value of a Git push to `repository`: `basic` over
    /// the App's short-lived token that may only write this repository's
    /// contents, or over the owner's stored token.
    pub fn push_authorization(
        &self,
        repository: &GitHubRepository,
        timeout: Duration,
    ) -> Result<SecureSecret, GitHubAppFailure> {
        self.git_authorization(repository, AppAccess::ContentsWrite, timeout)?
            .ok_or(GitHubAppFailure::Refused)
    }

    /// The `Authorization` value of a Git clone or fetch of `repository`.
    /// `None`: nobody but the OS user's own Git credential helpers acts there.
    /// Blocking; never call under the core lock.
    pub fn fetch_authorization(
        &self,
        repository: &GitHubRepository,
        timeout: Duration,
    ) -> Result<Option<SecureSecret>, GitHubAppFailure> {
        self.git_authorization(repository, AppAccess::CommitCompare, timeout)
    }

    fn git_authorization(
        &self,
        repository: &GitHubRepository,
        access: AppAccess,
        timeout: Duration,
    ) -> Result<Option<SecureSecret>, GitHubAppFailure> {
        let Some(token) = self.repository_token(repository, access, timeout)? else {
            return Ok(None);
        };
        let mut plain = Zeroizing::new(b"x-access-token:".to_vec());
        plain.extend_from_slice(token.secret().expose());
        let encoded = Zeroizing::new(STANDARD.encode(plain.as_slice()));
        SecureSecret::new(format!("basic {}", encoded.as_str()).into_bytes())
            .map(Some)
            .ok_or(GitHubAppFailure::Malformed)
    }

    /// The last push's token is not used again.
    pub fn forget_push_authorization(&self, repository: &GitHubRepository) {
        if let Ok(Some(app)) = self.app() {
            app.cache()
                .tokens
                .remove(&(repository_key(repository), AppAccess::ContentsWrite));
        }
    }

    pub(super) fn get_as_installation(
        &self,
        repository: &GitHubRepository,
        path: String,
        timeout: Duration,
    ) -> Result<Value, GitHubAppFailure> {
        self.ask_as_installation(repository, AppAccess::PullRequestRead, path, None, timeout)
    }

    /// One request with a token of `access`; a body makes it a POST. The
    /// token travels in the request's `Authorization` header.
    pub(super) fn ask_as_installation(
        &self,
        repository: &GitHubRepository,
        access: AppAccess,
        path: String,
        body: Option<Vec<u8>>,
        timeout: Duration,
    ) -> Result<Value, GitHubAppFailure> {
        let expected = if body.is_some() { 201 } else { 200 };
        let (token, response) =
            self.answer_as_installation(repository, access, path, body, timeout)?;
        if response.status != expected {
            return Err(token.status_failure(response.status));
        }
        serde_json::from_slice(&response.body).map_err(|_| GitHubAppFailure::Malformed)
    }

    /// The same request with whatever GitHub answered.
    pub(super) fn answer_as_installation(
        &self,
        repository: &GitHubRepository,
        access: AppAccess,
        path: String,
        body: Option<Vec<u8>>,
        timeout: Duration,
    ) -> Result<(RepositoryToken, GitHubAppApiResponse), GitHubAppFailure> {
        let method = match body {
            None => GitHubAppApiMethod::Get,
            Some(_) => GitHubAppApiMethod::Post,
        };
        self.send_as_installation(repository, access, method, path, body, timeout)
    }

    pub(super) fn send_as_installation(
        &self,
        repository: &GitHubRepository,
        access: AppAccess,
        method: GitHubAppApiMethod,
        path: String,
        body: Option<Vec<u8>>,
        timeout: Duration,
    ) -> Result<(RepositoryToken, GitHubAppApiResponse), GitHubAppFailure> {
        let deadline = MonotonicDeadline::after(timeout).map_err(|_| GitHubAppFailure::Timeout)?;
        let token = self
            .repository_token(repository, access, timeout)?
            .ok_or(GitHubAppFailure::Refused)?;
        let remaining = deadline.remaining().ok_or(GitHubAppFailure::Timeout)?;
        let response = self
            .api
            .send(
                &GitHubAppApiRequest {
                    method,
                    path,
                    bearer: SecureSecret::new(token.secret().expose().to_vec()),
                    body,
                },
                remaining.min(GITHUB_APP_REQUEST_TIMEOUT),
            )
            .map_err(transport_failure)?;
        if response.rate_limited {
            return Err(GitHubAppFailure::RateLimited);
        }
        match response.status {
            401 => token.forget(),
            403 if response
                .message()
                .is_some_and(|message| message.starts_with("Resource not accessible")) =>
            {
                token.refused();
            }
            200 | 201 => token.worked(),
            _ => {}
        }
        Ok((token, response))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use serde_json::json;

    use super::super::test_support::{FakeGitHubAppApi, answer, test_app_registration};
    use super::*;

    const TIMEOUT: Duration = Duration::from_secs(5);

    fn repository() -> GitHubRepository {
        GitHubRepository {
            owner: "acme".into(),
            name: "widgets".into(),
        }
    }

    fn pull_request() -> Value {
        json!({
            "number": 7, "state": "open", "merged": false,
            "head": { "sha": "a".repeat(40), "ref": "feature/7", "repo": { "full_name": "Acme/Widgets" } },
            "base": { "ref": "develop", "repo": { "full_name": "acme/widgets", "default_branch": "main" } },
        })
    }

    struct GitHub {
        connection: GitHubAppConnection,
        api: Arc<FakeGitHubAppApi>,
        contents: Arc<Mutex<&'static str>>,
        pull_request: Arc<Mutex<Value>>,
    }

    fn github() -> GitHub {
        let contents = Arc::new(Mutex::new("read"));
        let pull_request = Arc::new(Mutex::new(pull_request()));
        let (permission, pull) = (contents.clone(), pull_request.clone());
        let api = FakeGitHubAppApi::new(move |request| match request.path.as_str() {
            "/repos/acme/widgets/installation" => answer(
                200,
                json!({ "id": 77, "suspended_at": null, "permissions": { "contents": *permission.lock().unwrap() } }),
            ),
            "/app/installations/77/access_tokens" => answer(
                201,
                json!({ "token": "ghs_test-token", "expires_at": "2026-12-22T13:00:00Z" }),
            ),
            "/users/termloop-teams-acme%5Bbot%5D" => answer(
                200,
                json!({ "id": 991, "type": "Bot", "login": "termloop-teams-acme[bot]" }),
            ),
            "/repos/acme/widgets/pulls/7" => answer(200, pull.lock().unwrap().clone()),
            _ => answer(404, json!({ "message": "Not Found" })),
        });
        let connection = GitHubAppConnection::with_api(api.clone());
        connection.connect(&test_app_registration(4_242)).unwrap();
        GitHub {
            connection,
            api,
            contents,
            pull_request,
        }
    }

    #[test]
    fn a_missing_permission_is_noticed_and_its_grant_too() {
        let github = github();
        let access = || {
            github
                .connection
                .contents_access(&repository(), TIMEOUT)
                .unwrap()
        };
        assert_eq!(access(), GitHubAppContentsAccess::ReadOnly);
        *github.contents.lock().unwrap() = "write";
        assert_eq!(access(), GitHubAppContentsAccess::ReadOnly);
        github.api.advance(INSTALLATION_ABSENT_TTL_MS);
        assert_eq!(access(), GitHubAppContentsAccess::Write);
        let elsewhere = GitHubRepository {
            owner: "other".into(),
            name: "repo".into(),
        };
        assert_eq!(
            github
                .connection
                .contents_access(&elsewhere, TIMEOUT)
                .unwrap(),
            GitHubAppContentsAccess::NotInstalled
        );
        github.connection.disconnect();
        assert_eq!(access(), GitHubAppContentsAccess::NoApp);
        for failed in [
            github
                .connection
                .push_authorization(&repository(), TIMEOUT)
                .is_err(),
            github
                .connection
                .bot_author(&repository(), TIMEOUT)
                .is_err(),
            github
                .connection
                .live_pull_request(&repository(), 7, TIMEOUT)
                .is_err(),
        ] {
            assert!(failed, "nobody else acts in the App's place");
        }
        github.connection.mark_unusable();
        assert!(
            github
                .connection
                .contents_access(&repository(), TIMEOUT)
                .is_err()
        );
    }

    #[test]
    fn commits_carry_the_bot_accounts_own_id() {
        let github = github();
        for _ in 0..2 {
            let author = github
                .connection
                .bot_author(&repository(), TIMEOUT)
                .unwrap();
            assert_eq!(author.name, "termloop-teams-acme[bot]");
            assert_eq!(
                author.email,
                "991+termloop-teams-acme[bot]@users.noreply.github.com"
            );
        }
        let asked = github.api.seen();
        assert_eq!(
            asked
                .iter()
                .filter(|request| request.path.starts_with("/users/"))
                .count(),
            1
        );
    }

    #[test]
    fn the_push_credential_may_only_write_one_repositorys_contents() {
        let github = github();
        let authorization = github
            .connection
            .push_authorization(&repository(), TIMEOUT)
            .unwrap();
        let encoded = STANDARD.encode("x-access-token:ghs_test-token");
        assert_eq!(
            authorization.expose(),
            format!("basic {encoded}").as_bytes()
        );
        let minted = github.api.seen().pop().unwrap();
        assert_eq!(
            minted.body,
            json!({ "repositories": ["widgets"], "permissions": { "contents": "write" } })
        );
    }

    #[test]
    fn the_pull_request_is_read_live_and_strictly() {
        let github = github();
        let read = || {
            github
                .connection
                .live_pull_request(&repository(), 7, TIMEOUT)
        };
        assert_eq!(
            read().unwrap(),
            LivePullRequest {
                open: true,
                head_commit: "a".repeat(40),
                head_branch: "feature/7".into(),
                base_branch: "develop".into(),
                default_branch: "main".into(),
                same_repository: true,
            }
        );
        let change = |path: &str, value: Value| {
            *github
                .pull_request
                .lock()
                .unwrap()
                .pointer_mut(path)
                .unwrap() = value;
        };
        change("/head/repo", json!({ "full_name": "fork/widgets" }));
        assert!(!read().unwrap().same_repository);
        change("/head/repo", Value::Null);
        assert!(!read().unwrap().same_repository);
        change("/state", json!("closed"));
        assert!(!read().unwrap().open);
        change("/state", json!("open"));
        change("/merged", Value::Null);
        assert!(!read().unwrap().open);
        change("/head/ref", Value::Null);
        assert!(read().is_err());
    }
}
