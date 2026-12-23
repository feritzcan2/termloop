//! What a new branch of the server's own needs besides its push: whether pull
//! requests may be opened, the repository's default branch, whether a branch
//! exists, and the pull request itself. Always as the App or with the owner's
//! stored token, never with the server's personal login.

use std::time::Duration;

use serde_json::{Value, json};

use super::{
    Acting, AppAccess, GitHubAppConnection, GitHubAppFailure, GitHubPermissionAccess,
    GitHubPermissionState, GitHubTokenPermission,
};
use crate::GitHubRepository;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPullRequest {
    pub title: String,
    pub body: String,
    /// A branch of the same repository.
    pub head_branch: String,
    pub base_branch: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenedPullRequest {
    pub number: u64,
    pub head_commit: String,
}

impl GitHubAppConnection {
    /// A missing permission is asked for again soon, like the one to push.
    pub fn may_open_pull_requests(
        &self,
        repository: &GitHubRepository,
        timeout: Duration,
    ) -> Result<bool, GitHubAppFailure> {
        if let Some(app) = self.app()? {
            self.ask_again_soon(&app, repository, |found| found.pull_requests_write);
        }
        match self.acting(repository, timeout)? {
            Acting::App(_, found) => Ok(found.pull_requests_write && !found.suspended),
            Acting::Token(token) => {
                token.usable(self.api.now_epoch_ms())?;
                match token.permission(
                    repository,
                    GitHubTokenPermission::PullRequests,
                    GitHubPermissionAccess::Write,
                ) {
                    GitHubPermissionState::Missing => Err(GitHubAppFailure::TokenRefused),
                    GitHubPermissionState::Works | GitHubPermissionState::Unknown => Ok(true),
                }
            }
            Acting::Nobody => Ok(false),
        }
    }

    pub fn default_branch(
        &self,
        repository: &GitHubRepository,
        timeout: Duration,
    ) -> Result<String, GitHubAppFailure> {
        let body = self.get_as_installation(
            repository,
            format!("/repos/{}/{}", repository.owner, repository.name),
            timeout,
        )?;
        body["default_branch"]
            .as_str()
            .filter(|branch| !branch.is_empty() && !branch.chars().any(char::is_control))
            .map(str::to_owned)
            .ok_or(GitHubAppFailure::Malformed)
    }

    /// The commit `branch` stands at, or `None` when there is no such
    /// branch. Only plain names, as the server gives its own.
    pub fn branch_commit(
        &self,
        repository: &GitHubRepository,
        branch: &str,
        timeout: Duration,
    ) -> Result<Option<String>, GitHubAppFailure> {
        plain_branch(branch)?;
        // The list of matching refs tells "no such branch" (an empty list)
        // apart from a repository the App may not see (404).
        let body = self.get_as_installation(
            repository,
            format!(
                "/repos/{}/{}/git/matching-refs/heads/{branch}",
                repository.owner, repository.name
            ),
            timeout,
        )?;
        let wanted = format!("refs/heads/{branch}");
        body.as_array()
            .ok_or(GitHubAppFailure::Malformed)?
            .iter()
            .find(|found| found["ref"] == wanted.as_str())
            .map(|found| commit(&found["object"]["sha"]))
            .transpose()
    }

    /// Opens one pull request inside `repository`.
    pub fn open_pull_request(
        &self,
        repository: &GitHubRepository,
        pull_request: &NewPullRequest,
        timeout: Duration,
    ) -> Result<OpenedPullRequest, GitHubAppFailure> {
        plain_branch(&pull_request.head_branch)?;
        let body = serde_json::to_vec(&json!({
            "title": pull_request.title,
            "body": pull_request.body,
            "head": pull_request.head_branch,
            "base": pull_request.base_branch,
            "maintainer_can_modify": false,
        }))
        .map_err(|_| GitHubAppFailure::Failed)?;
        let answer = self.ask_as_installation(
            repository,
            AppAccess::PullRequestOpen,
            format!("/repos/{}/{}/pulls", repository.owner, repository.name),
            Some(body),
            timeout,
        )?;
        opened(&answer, repository, pull_request).ok_or(GitHubAppFailure::Malformed)
    }

    /// The open pull request of the same branches, when there is one: how a
    /// request whose answer got lost is found again.
    pub fn find_pull_request(
        &self,
        repository: &GitHubRepository,
        pull_request: &NewPullRequest,
        timeout: Duration,
    ) -> Result<Option<OpenedPullRequest>, GitHubAppFailure> {
        plain_branch(&pull_request.head_branch)?;
        let body = self.get_as_installation(
            repository,
            format!(
                "/repos/{0}/{1}/pulls?state=open&head={0}:{2}",
                repository.owner, repository.name, pull_request.head_branch
            ),
            timeout,
        )?;
        Ok(body
            .as_array()
            .ok_or(GitHubAppFailure::Malformed)?
            .iter()
            .find_map(|found| opened(found, repository, pull_request)))
    }
}

/// `answer` as the pull request asked for, and nothing else.
fn opened(
    answer: &Value,
    repository: &GitHubRepository,
    wanted: &NewPullRequest,
) -> Option<OpenedPullRequest> {
    let name = format!("{}/{}", repository.owner, repository.name);
    let here = ["head", "base"].iter().all(|side| {
        answer[side]["repo"]["full_name"]
            .as_str()
            .is_some_and(|found| found.eq_ignore_ascii_case(&name))
    });
    (here
        && answer["state"] == "open"
        && answer["head"]["ref"] == wanted.head_branch.as_str()
        && answer["base"]["ref"] == wanted.base_branch.as_str())
    .then_some(())?;
    Some(OpenedPullRequest {
        number: answer["number"].as_u64().filter(|number| *number > 0)?,
        head_commit: commit(&answer["head"]["sha"]).ok()?,
    })
}

fn commit(value: &Value) -> Result<String, GitHubAppFailure> {
    value
        .as_str()
        .filter(|commit| {
            matches!(commit.len(), 40 | 64)
                && commit
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        })
        .map(str::to_owned)
        .ok_or(GitHubAppFailure::Malformed)
}

/// The name goes into a request's path as it is.
fn plain_branch(branch: &str) -> Result<(), GitHubAppFailure> {
    (!branch.is_empty()
        && branch
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'/')))
    .then_some(())
    .ok_or(GitHubAppFailure::Failed)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::super::test_support::{FakeGitHubAppApi, answer, test_app_registration};
    use super::super::{GitHubAppApiMethod, INSTALLATION_ABSENT_TTL_MS};
    use super::*;

    const TIMEOUT: Duration = Duration::from_secs(5);

    fn wanted() -> NewPullRequest {
        NewPullRequest {
            title: "Add a page".into(),
            body: "Asked for by Ada".into(),
            head_branch: "termloop/1a-add-a-page".into(),
            base_branch: "develop".into(),
        }
    }

    fn pull_request() -> Value {
        json!({
            "number": 12, "state": "open",
            "head": { "ref": "termloop/1a-add-a-page", "sha": "b".repeat(40), "repo": { "full_name": "Acme/widgets" } },
            "base": { "ref": "develop", "repo": { "full_name": "acme/widgets" } },
        })
    }

    #[test]
    fn a_pull_request_is_opened_as_the_app_with_only_that_permission() {
        let permission = Arc::new(Mutex::new("read"));
        let created = Arc::new(Mutex::new((201, pull_request())));
        let (may, reply) = (permission.clone(), created.clone());
        let api = FakeGitHubAppApi::new(move |request| match request.path.as_str() {
            "/repos/acme/widgets/installation" => answer(
                200,
                json!({ "id": 77, "suspended_at": null, "permissions": {
                    "contents": "write", "pull_requests": *may.lock().unwrap(),
                } }),
            ),
            "/app/installations/77/access_tokens" => answer(
                201,
                json!({ "token": "ghs_test-token", "expires_at": "2026-12-22T13:00:00Z" }),
            ),
            "/repos/acme/widgets" => answer(200, json!({ "default_branch": "main" })),
            "/repos/acme/widgets/git/matching-refs/heads/termloop/1a" => answer(
                200,
                json!([{ "ref": "refs/heads/termloop/1a-more", "object": { "sha": "c".repeat(40) } }]),
            ),
            "/repos/acme/widgets/git/matching-refs/heads/termloop/1a-more" => answer(
                200,
                json!([{ "ref": "refs/heads/termloop/1a-more", "object": { "sha": "c".repeat(40) } }]),
            ),
            "/repos/acme/widgets/pulls" => {
                let (status, body) = reply.lock().unwrap().clone();
                answer(status, body)
            }
            "/repos/acme/widgets/pulls?state=open&head=acme:termloop/1a-add-a-page" => {
                answer(200, json!([pull_request()]))
            }
            _ => answer(404, json!({ "message": "Not Found" })),
        });
        let app = GitHubAppConnection::with_api(api.clone());
        let repository = GitHubRepository {
            owner: "acme".into(),
            name: "widgets".into(),
        };
        assert!(!app.may_open_pull_requests(&repository, TIMEOUT).unwrap());
        assert!(
            app.open_pull_request(&repository, &wanted(), TIMEOUT)
                .is_err(),
            "nobody opens it in the App's place"
        );
        app.connect(&test_app_registration(4_242)).unwrap();
        assert!(!app.may_open_pull_requests(&repository, TIMEOUT).unwrap());
        *permission.lock().unwrap() = "write";
        api.advance(INSTALLATION_ABSENT_TTL_MS);
        assert!(app.may_open_pull_requests(&repository, TIMEOUT).unwrap());

        assert_eq!(app.default_branch(&repository, TIMEOUT).unwrap(), "main");
        let at = |branch: &str| app.branch_commit(&repository, branch, TIMEOUT);
        assert_eq!(at("termloop/1a").unwrap(), None);
        assert_eq!(at("termloop/1a-more").unwrap(), Some("c".repeat(40)));
        assert!(at("termloop/1a?x").is_err());

        let expected = OpenedPullRequest {
            number: 12,
            head_commit: "b".repeat(40),
        };
        assert_eq!(
            app.open_pull_request(&repository, &wanted(), TIMEOUT)
                .unwrap(),
            expected
        );
        let seen = api.seen();
        let posted = seen.last().unwrap();
        assert_eq!(posted.method, GitHubAppApiMethod::Post);
        assert_eq!(posted.body["head"], "termloop/1a-add-a-page");
        assert_eq!(posted.body["maintainer_can_modify"], false);
        assert!(!posted.path.contains("ghs_"));
        assert!(!posted.body.to_string().contains("ghs_"));
        let minted = &seen[seen.len() - 2];
        assert_eq!(
            minted.body,
            json!({ "repositories": ["widgets"], "permissions": { "pull_requests": "write" } })
        );

        *created.lock().unwrap() = (422, json!({ "message": "Validation Failed" }));
        assert_eq!(
            app.open_pull_request(&repository, &wanted(), TIMEOUT),
            Err(GitHubAppFailure::Refused)
        );
        assert_eq!(
            app.find_pull_request(&repository, &wanted(), TIMEOUT)
                .unwrap(),
            Some(expected)
        );
        let mut elsewhere = pull_request();
        elsewhere["base"]["ref"] = json!("main");
        *created.lock().unwrap() = (201, elsewhere);
        assert!(
            app.open_pull_request(&repository, &wanted(), TIMEOUT)
                .is_err()
        );
    }
}
