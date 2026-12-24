//! What an agent that works with one repository may ask GitHub for.
//!
//! An agent names a method, a path below the repository, and a body. Both
//! what it reads and what it writes is an allowlist: an endpoint nobody
//! thought of is refused. The path is taken apart and put together again
//! before it is compared, so no encoding or `..` reaches GitHub that was not
//! looked at. The credential is attached here and is in no answer.

use std::time::Duration;

use serde_json::{Map, Value};

use super::{AppAccess, GitHubAppApiMethod, GitHubAppConnection, GitHubAppFailure};
use crate::GitHubRepository;

const PATH_MAX_BYTES: usize = 1_024;
const BODY_MAX_BYTES: usize = 128 * 1024;
/// What an agent reads of one answer.
const ANSWER_MAX_BYTES: usize = 48 * 1024;

/// What a request changes. Everything else about it is GitHub's to judge;
/// these are told apart because the caller has more to check first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentGitHubAction {
    Read,
    OpenPullRequest,
    EditPullRequest(u64),
    Review(u64),
    OpenIssue,
    /// Something of one pull request or issue that is not a comment: the issue
    /// itself, its labels, its assignees, or who is asked to review.
    Change(u64),
    Comment,
}

/// A request that may be made.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentGitHubRequest {
    method: GitHubAppApiMethod,
    /// Below the repository, with its query: `/pulls/7`.
    path: String,
    action: AgentGitHubAction,
    access: AppAccess,
    body: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentGitHubAnswer {
    pub status: u16,
    /// JSON without addresses of the API, or cut text of it.
    pub body: String,
    pub truncated: bool,
}

const NOT_POSSIBLE: &str = "This is not possible here. You can read pull requests, issues, commits, branches, files, releases, checks and workflow runs, and write pull requests, reviews, review requests, comments, labels, assignees and issues. Merging, auto-merge, refs, file contents, deleting, starting workflows, settings and access are never possible";

impl AgentGitHubRequest {
    /// Checks what an agent asks for about `repository`. `Err` says in plain
    /// words what is refused.
    pub fn parse(
        repository: &GitHubRepository,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Self, String> {
        let method = match method {
            "GET" => GitHubAppApiMethod::Get,
            "POST" => GitHubAppApiMethod::Post,
            "PATCH" => GitHubAppApiMethod::Patch,
            _ => return Err("The method is GET, POST or PATCH".into()),
        };
        if path.len() > PATH_MAX_BYTES {
            return Err("The path is too long".into());
        }
        let (path, query) = match path.split_once('?') {
            Some((path, query)) => (path, Some(query)),
            None => (path, None),
        };
        let segments = segments(repository, path)?;
        let parts = segments.iter().map(String::as_str).collect::<Vec<_>>();
        let mut full = parts.iter().fold(String::new(), |mut path, part| {
            path.push('/');
            path.push_str(&encoded(part));
            path
        });
        if method == GitHubAppApiMethod::Get {
            if body.is_some_and(|body| !body.is_null()) {
                return Err("A GET has no body".into());
            }
            let access = readable(&parts).ok_or(NOT_POSSIBLE)?;
            if let Some(query) = query.filter(|query| !query.is_empty()) {
                if !query.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric()
                        || matches!(
                            byte,
                            b'-' | b'_'
                                | b'.'
                                | b'~'
                                | b'='
                                | b'&'
                                | b'%'
                                | b'+'
                                | b','
                                | b':'
                                | b'/'
                        )
                }) {
                    return Err("The query has characters it cannot have".into());
                }
                full.push('?');
                full.push_str(query);
            }
            return Ok(Self {
                method,
                path: full,
                action: AgentGitHubAction::Read,
                access,
                body: None,
            });
        }
        if query.is_some() {
            return Err("Only a GET has a query".into());
        }
        let (action, access, fields) = writable(method, &parts).ok_or(NOT_POSSIBLE)?;
        let Some(Value::Object(body)) = body else {
            return Err("The body is a JSON object".into());
        };
        if let Some(field) = body.keys().find(|key| !fields.contains(&key.as_str())) {
            return Err(format!(
                "The field \"{}\" is not possible here; possible are {}",
                field.chars().take(40).collect::<String>(),
                fields.join(", ")
            ));
        }
        if serde_json::to_vec(body).map_or(true, |bytes| bytes.len() > BODY_MAX_BYTES) {
            return Err("The body is too long".into());
        }
        Ok(Self {
            method,
            path: full,
            action,
            access,
            body: Some(body.clone()),
        })
    }

    pub fn action(&self) -> AgentGitHubAction {
        self.action
    }

    pub fn text(&self, field: &str) -> Option<&str> {
        self.body.as_ref()?.get(field)?.as_str()
    }

    pub fn has(&self, field: &str) -> bool {
        self.body
            .as_ref()
            .is_some_and(|body| body.contains_key(field))
    }

    /// Every piece of text it would publish.
    pub fn texts(&self) -> Vec<&str> {
        fn collect<'a>(value: &'a Value, found: &mut Vec<&'a str>) {
            match value {
                Value::String(text) => found.push(text),
                Value::Array(items) => items.iter().for_each(|item| collect(item, found)),
                Value::Object(fields) => fields.values().for_each(|item| collect(item, found)),
                _ => {}
            }
        }
        let mut found = Vec::new();
        for value in self.body.iter().flat_map(|body| body.values()) {
            collect(value, &mut found);
        }
        found
    }

    /// The same review, about exactly this commit.
    pub fn pinned_to(mut self, commit: &str) -> Self {
        if let Some(body) = &mut self.body {
            body.insert("commit_id".into(), commit.into());
        }
        self
    }
}

/// The path below the repository, each part decoded once. Refused is what
/// would mean something else to GitHub than it says here.
fn segments(repository: &GitHubRepository, path: &str) -> Result<Vec<String>, String> {
    let odd = || "The path has parts it cannot have".to_owned();
    let path = path.strip_prefix('/').unwrap_or(path);
    let mut parts = path.split('/').map(str::to_owned).collect::<Vec<_>>();
    if parts.first().is_some_and(|first| first == "repos") {
        let here = parts.len() >= 3
            && parts[1].eq_ignore_ascii_case(&repository.owner)
            && parts[2].eq_ignore_ascii_case(&repository.name);
        if !here {
            return Err("Only this Project's repository can be reached".into());
        }
        parts.drain(..3);
    }
    if parts.len() == 1 && parts[0].is_empty() {
        parts.clear();
    }
    parts
        .iter()
        .map(|part| {
            let part = decoded(part).ok_or_else(odd)?;
            let odd_part = matches!(part.as_str(), "" | "." | "..")
                || part.chars().any(|character| {
                    character.is_control()
                        || matches!(character, '/' | '\\' | '%' | '?' | '#' | ';')
                });
            if odd_part { Err(odd()) } else { Ok(part) }
        })
        .collect()
}

fn decoded(part: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(part.len());
    let mut rest = part.bytes();
    while let Some(byte) = rest.next() {
        if byte == b'%' {
            let digit = |byte: Option<u8>| (byte? as char).to_digit(16);
            let (high, low) = (digit(rest.next())?, digit(rest.next())?);
            bytes.push(u8::try_from(high * 16 + low).ok()?);
        } else {
            bytes.push(byte);
        }
    }
    String::from_utf8(bytes).ok()
}

fn encoded(part: &str) -> String {
    let mut text = String::with_capacity(part.len());
    for byte in part.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            text.push(byte as char);
        } else {
            text.push_str(&format!("%{byte:02X}"));
        }
    }
    text
}

fn readable(parts: &[&str]) -> Option<AppAccess> {
    match parts {
        []
        | [
            "pulls" | "compare" | "contents" | "releases" | "tags" | "readme",
            ..,
        ] => Some(AppAccess::PullRequestRead),
        [
            "git",
            "commits" | "trees" | "blobs" | "ref" | "matching-refs",
            ..,
        ] => Some(AppAccess::PullRequestRead),
        // The rules of a branch are settings.
        ["branches", names @ ..] if !names.contains(&"protection") => {
            Some(AppAccess::PullRequestRead)
        }
        ["commits", rest @ ..]
            if rest.last().is_some_and(|last| {
                matches!(*last, "status" | "statuses" | "check-runs" | "check-suites")
            }) =>
        {
            Some(AppAccess::CommitChecksRead)
        }
        ["commits", ..] => Some(AppAccess::PullRequestRead),
        ["check-runs" | "check-suites", ..] | ["actions", "runs" | "jobs" | "workflows", ..] => {
            Some(AppAccess::CommitChecksRead)
        }
        ["issues" | "labels" | "milestones" | "assignees", ..] => Some(AppAccess::IssueRead),
        _ => None,
    }
}

type Writable = (AgentGitHubAction, AppAccess, &'static [&'static str]);

fn writable(method: GitHubAppApiMethod, parts: &[&str]) -> Option<Writable> {
    use AgentGitHubAction::{Change, Comment, EditPullRequest, OpenIssue, OpenPullRequest, Review};
    use AppAccess::{IssueWrite, PullRequestOpen};
    const ISSUE: &[&str] = &["title", "body", "labels", "assignees", "milestone"];
    const EDITED_ISSUE: &[&str] = &[
        "title",
        "body",
        "labels",
        "assignees",
        "milestone",
        "state",
        "state_reason",
    ];
    let number = |text: &str| {
        text.bytes()
            .all(|byte| byte.is_ascii_digit())
            .then(|| text.parse::<u64>().ok())
            .flatten()
            .filter(|number| *number > 0)
    };
    Some(match (method, parts) {
        (GitHubAppApiMethod::Post, ["pulls"]) => (
            OpenPullRequest,
            PullRequestOpen,
            &["title", "body", "head", "base"],
        ),
        (GitHubAppApiMethod::Patch, ["pulls", pull]) => (
            EditPullRequest(number(pull)?),
            PullRequestOpen,
            &["title", "body", "base", "state"],
        ),
        (GitHubAppApiMethod::Post, ["pulls", pull, "reviews"]) => (
            Review(number(pull)?),
            PullRequestOpen,
            &["event", "body", "comments"],
        ),
        (GitHubAppApiMethod::Post, ["pulls", pull, "requested_reviewers"]) => (
            Change(number(pull)?),
            PullRequestOpen,
            &["reviewers", "team_reviewers"],
        ),
        (GitHubAppApiMethod::Post, ["pulls", pull, "comments"]) => {
            number(pull)?;
            (
                Comment,
                PullRequestOpen,
                &[
                    "body",
                    "commit_id",
                    "path",
                    "line",
                    "side",
                    "start_line",
                    "start_side",
                    "subject_type",
                ],
            )
        }
        (GitHubAppApiMethod::Post, ["pulls", pull, "comments", comment, "replies"]) => {
            number(pull)?;
            number(comment)?;
            (Comment, PullRequestOpen, &["body"])
        }
        (GitHubAppApiMethod::Post, ["issues"]) => (OpenIssue, IssueWrite, ISSUE),
        (GitHubAppApiMethod::Patch, ["issues", issue]) => {
            (Change(number(issue)?), IssueWrite, EDITED_ISSUE)
        }
        (GitHubAppApiMethod::Post, ["issues", issue, "comments"]) => {
            number(issue)?;
            (Comment, IssueWrite, &["body"])
        }
        (GitHubAppApiMethod::Post, ["issues", issue, "labels"]) => {
            (Change(number(issue)?), IssueWrite, &["labels"])
        }
        (GitHubAppApiMethod::Post, ["issues", issue, "assignees"]) => {
            (Change(number(issue)?), IssueWrite, &["assignees"])
        }
        _ => return None,
    })
}

impl GitHubAppConnection {
    /// Makes a checked request as the App or with the owner's stored token,
    /// never with the server's personal login. Blocking; never call under
    /// the core lock.
    pub fn agent_request(
        &self,
        repository: &GitHubRepository,
        request: &AgentGitHubRequest,
        timeout: Duration,
    ) -> Result<AgentGitHubAnswer, GitHubAppFailure> {
        let body = request
            .body
            .as_ref()
            .map(serde_json::to_vec)
            .transpose()
            .map_err(|_| GitHubAppFailure::Failed)?;
        let (token, response) = self.send_as_installation(
            repository,
            request.access,
            request.method,
            format!(
                "/repos/{}/{}{}",
                repository.owner, repository.name, request.path
            ),
            body,
            timeout,
        )?;
        let mut text = match serde_json::from_slice::<Value>(&response.body) {
            Ok(value) => slim(value).to_string(),
            Err(_) => String::from_utf8_lossy(&response.body).into_owned(),
        };
        // It is in no answer of GitHub; should it ever be, it stops here.
        if let Ok(secret) = std::str::from_utf8(token.secret().expose())
            && !secret.is_empty()
        {
            text = text.replace(secret, "[removed]");
        }
        let truncated = text.len() > ANSWER_MAX_BYTES;
        if truncated {
            let end = (0..=ANSWER_MAX_BYTES)
                .rev()
                .find(|end| text.is_char_boundary(*end))
                .unwrap_or(0);
            text.truncate(end);
        }
        Ok(AgentGitHubAnswer {
            status: response.status,
            body: text,
            truncated,
        })
    }
}

/// An answer without what an agent cannot use and that fills most of it: the
/// API's own addresses, and whole accounts and repositories. A repository
/// can carry a token to clone it, and a file's address one to read it.
fn slim(value: Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.into_iter().map(slim).collect()),
        Value::Object(fields) => {
            if fields.contains_key("avatar_url")
                && let Some(login) = fields.get("login")
            {
                return login.clone();
            }
            Value::Object(
                fields
                    .into_iter()
                    .filter(|(key, value)| {
                        !value.is_null()
                            && !matches!(key.as_str(), "_links" | "node_id" | "url")
                            && (key == "html_url" || !key.ends_with("_url"))
                            && !key.contains("token")
                            && !key.contains("secret")
                    })
                    .map(|(key, value)| match value.get("full_name") {
                        Some(name) if key == "repo" || key == "repository" => (key, name.clone()),
                        _ => (key, slim(value)),
                    })
                    .collect(),
            )
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::test_support::{FakeGitHubAppApi, answer, test_app_registration};
    use super::*;

    const TIMEOUT: Duration = Duration::from_secs(5);

    fn repository() -> GitHubRepository {
        GitHubRepository::from_slug("acme/widgets").unwrap()
    }

    fn parse(method: &str, path: &str, body: Value) -> Result<AgentGitHubRequest, String> {
        AgentGitHubRequest::parse(&repository(), method, path, Some(&body))
    }

    #[test]
    fn reads_are_possible_except_secrets_keys_hooks_and_settings() {
        for (path, sent) in [
            ("/pulls/7", "/pulls/7"),
            (
                "pulls/7/reviews?per_page=100",
                "/pulls/7/reviews?per_page=100",
            ),
            ("/repos/ACME/widgets/pulls", "/pulls"),
            ("", ""),
            ("/", ""),
            ("/compare/main...develop", "/compare/main...develop"),
            (
                "/contents/src/%5Bid%5D.ts?ref=main",
                "/contents/src/%5Bid%5D.ts?ref=main",
            ),
            ("/commits/abc/check-runs", "/commits/abc/check-runs"),
            ("/actions/runs/5/jobs", "/actions/runs/5/jobs"),
            ("/issues/7/comments", "/issues/7/comments"),
            ("/branches/release/1", "/branches/release/1"),
        ] {
            let request = parse("GET", path, Value::Null).unwrap();
            assert_eq!(request.path, sent, "{path}");
            assert_eq!(request.action(), AgentGitHubAction::Read);
        }
        for path in [
            "/actions/secrets",
            "/actions/secrets/public-key",
            "/actions/variables",
            "/actions/permissions",
            "/actions/runners",
            "/dependabot/secrets",
            "/secret-scanning/alerts",
            "/environments/live/secrets",
            "/keys",
            "/hooks",
            "/hooks/1/deliveries",
            "/branches/main/protection",
            "/rulesets",
            "/collaborators",
            "/invitations",
            "/codespaces",
            // The same by another way.
            "/pulls/../hooks",
            "/pulls/%2e%2e/hooks",
            "/pulls/.%2E/hooks",
            "/pulls%2F..%2Fhooks",
            "/pulls/%252e%252e/hooks",
            "/pulls/..%5Chooks",
            "/pulls\\..\\hooks",
            "/actions/%73ecrets",
            "//hooks",
            "/pulls//7",
            "/pulls/7#x",
            "/pulls/7;x",
            "/pulls/%",
            "/pulls/%zz",
            "/pulls/\n",
            "/repos/acme/other/pulls",
            "/repos/acme",
            "/repos/acme/widgets/../other/pulls",
            "/repos/acme%2Fwidgets/pulls",
            "/pulls?x=\r\nX-Evil: 1",
            "https://example.com/pulls",
        ] {
            assert!(parse("GET", path, Value::Null).is_err(), "{path}");
        }
        assert!(parse("GET", "/pulls", json!({"a": 1})).is_err());
    }

    #[test]
    fn writes_are_the_few_of_a_pull_request_and_an_issue() {
        for (method, path, body, action) in [
            (
                "POST",
                "/pulls",
                json!({"title": "a", "head": "b", "base": "main"}),
                AgentGitHubAction::OpenPullRequest,
            ),
            (
                "PATCH",
                "/pulls/7",
                json!({"title": "b"}),
                AgentGitHubAction::EditPullRequest(7),
            ),
            (
                "POST",
                "/pulls/7/reviews",
                json!({"event": "APPROVE"}),
                AgentGitHubAction::Review(7),
            ),
            (
                "POST",
                "/pulls/7/requested_reviewers",
                json!({"reviewers": ["dana"]}),
                AgentGitHubAction::Change(7),
            ),
            (
                "POST",
                "/issues/7/comments",
                json!({"body": "x"}),
                AgentGitHubAction::Comment,
            ),
            (
                "POST",
                "/issues/7/labels",
                json!({"labels": ["ready"]}),
                AgentGitHubAction::Change(7),
            ),
            (
                "PATCH",
                "/issues/7",
                json!({"state": "closed"}),
                AgentGitHubAction::Change(7),
            ),
        ] {
            assert_eq!(
                parse(method, path, body).unwrap().action(),
                action,
                "{path}"
            );
        }
        for (method, path, body) in [
            ("PUT", "/pulls/7/merge", json!({})),
            ("POST", "/pulls/7/merge", json!({})),
            ("PATCH", "/pulls/7/merge", json!({})),
            ("PUT", "/pulls/7/update-branch", json!({})),
            ("POST", "/pulls/7/auto-merge", json!({})),
            ("POST", "/merges", json!({"base": "main", "head": "x"})),
            ("POST", "/merge-upstream", json!({})),
            ("POST", "/git/refs", json!({"ref": "refs/heads/x"})),
            ("PATCH", "/git/refs/heads/main", json!({"force": true})),
            ("POST", "/git/commits", json!({})),
            ("PUT", "/contents/a.txt", json!({})),
            ("POST", "/contents/a.txt", json!({})),
            ("DELETE", "/issues/comments/1", json!({})),
            ("DELETE", "/pulls/7/requested_reviewers", json!({})),
            ("PATCH", "/issues/comments/1", json!({"body": "x"})),
            (
                "POST",
                "/actions/workflows/1/dispatches",
                json!({"ref": "main"}),
            ),
            ("POST", "/dispatches", json!({"event_type": "x"})),
            ("POST", "/actions/runs/1/rerun", json!({})),
            ("POST", "/statuses/abc", json!({"state": "success"})),
            ("POST", "/check-runs", json!({})),
            ("PATCH", "", json!({"private": false})),
            ("POST", "/hooks", json!({})),
            ("POST", "/keys", json!({})),
            ("POST", "/releases", json!({})),
            ("POST", "/forks", json!({})),
            ("POST", "/graphql", json!({"query": "mutation {}"})),
            ("POST", "/repos/acme/widgets/../../../graphql", json!({})),
            ("POST", "/pulls/7/../../git/refs", json!({})),
            ("POST", "/pulls/7/%6derge", json!({})),
            ("POST", "/pulls/7%2Fmerge", json!({})),
            ("PATCH", "/pulls/0", json!({"title": "x"})),
            ("PATCH", "/pulls/+7", json!({"title": "x"})),
            ("POST", "/pulls?x=1", json!({"title": "x"})),
            ("post", "/pulls", json!({"title": "x"})),
            // Fields that decide more than they seem to.
            ("PATCH", "/pulls/7", json!({"maintainer_can_modify": true})),
            (
                "POST",
                "/pulls/7/reviews",
                json!({"event": "APPROVE", "commit_id": "x"}),
            ),
            (
                "POST",
                "/pulls",
                json!({"title": "x", "head_repo": "other"}),
            ),
            ("POST", "/issues/7/comments", json!("text")),
        ] {
            assert!(parse(method, path, body).is_err(), "{method} {path}");
        }
        let long = json!({"body": "x".repeat(BODY_MAX_BYTES)});
        assert!(parse("POST", "/issues/7/comments", long).is_err());
    }

    #[test]
    fn the_app_asks_and_no_answer_holds_its_token() {
        let api = FakeGitHubAppApi::new(|request| match request.path.as_str() {
            "/repos/acme/widgets/installation" => {
                answer(200, json!({ "id": 77, "suspended_at": null }))
            }
            "/app/installations/77/access_tokens" => answer(
                201,
                json!({ "token": "ghs_test-token", "expires_at": "2026-12-22T13:00:00Z" }),
            ),
            "/repos/acme/widgets/pulls/7/reviews" => answer(
                200,
                json!({ "id": 5, "state": "APPROVED", "body": "ghs_test-token",
                    "user": { "login": "team[bot]", "avatar_url": "https://x" } }),
            ),
            "/repos/acme/widgets" => answer(
                200,
                json!({ "default_branch": "main", "temp_clone_token": "AAA",
                    "html_url": "https://github.com/acme/widgets", "hooks_url": "https://x" }),
            ),
            "/repos/acme/widgets/issues" => answer(
                403,
                json!({ "message": "Resource not accessible by integration" }),
            ),
            _ => answer(200, json!({ "content": "x".repeat(ANSWER_MAX_BYTES * 2) })),
        });
        let connection = GitHubAppConnection::with_api(api.clone());
        connection.connect(&test_app_registration(1)).unwrap();
        let ask = |method: &str, path: &str, body: Value| {
            let request = parse(method, path, body).unwrap();
            connection
                .agent_request(&repository(), &request, TIMEOUT)
                .unwrap()
        };
        let head = "a".repeat(40);
        let review = parse("POST", "/pulls/7/reviews", json!({"event": "APPROVE"}))
            .unwrap()
            .pinned_to(&head);
        let answered = connection
            .agent_request(&repository(), &review, TIMEOUT)
            .unwrap();
        assert_eq!(answered.status, 200);
        assert_eq!(
            serde_json::from_str::<Value>(&answered.body).unwrap(),
            json!({ "id": 5, "state": "APPROVED", "body": "[removed]", "user": "team[bot]" })
        );
        let sent = api.seen().pop().unwrap();
        assert_eq!(sent.bearer.as_deref(), Some("ghs_test-token"));
        assert_eq!(sent.body, json!({ "event": "APPROVE", "commit_id": head }));

        assert_eq!(
            serde_json::from_str::<Value>(&ask("GET", "", Value::Null).body).unwrap(),
            json!({ "default_branch": "main", "html_url": "https://github.com/acme/widgets" })
        );
        // What GitHub refuses is an answer for the agent.
        let refused = ask("POST", "/issues", json!({"title": "x"}));
        assert_eq!(refused.status, 403);
        assert!(refused.body.contains("not accessible"));
        let long = ask("GET", "/contents/long.txt", Value::Null);
        assert!(long.truncated && long.body.len() <= ANSWER_MAX_BYTES);
        // Nobody acts here with the server's own login.
        let nobody = GitHubAppConnection::with_api(api);
        assert_eq!(
            nobody.agent_request(&repository(), &review, TIMEOUT),
            Err(GitHubAppFailure::Refused)
        );
    }
}
