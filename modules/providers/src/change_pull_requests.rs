//! What a pull request is made of, for recognising one change in two pull
//! requests: its commits, the commits its merge left on the base branch, and
//! its size, plus the diff of a pull request or a commit.
//!
//! Commit messages are other people's text. Only what recognising needs is
//! taken from them here: the first line, the commits a cherry-pick trailer
//! names, and whether the commit says it reverts another.

use super::*;
use crate::github_app::AppAccess;

/// Most pull requests one facts request asks about.
pub const MAX_CHANGE_FACTS_PULL_REQUESTS: usize = 5;
/// Most commits read of one pull request, and of its merge's history.
pub const MAX_CHANGE_COMMITS: usize = 50;
/// Larger changes are not compared by code: GitHub does not send their diff.
pub const MAX_CHANGE_DIFF_LINES: u64 = 10_000;
pub const MAX_CHANGE_DIFF_FILES: u64 = 200;

const PICKED_PREFIX: &str = "(cherry picked from commit ";
const MAX_PICKED_FROM: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeCommit {
    pub oid: String,
    pub headline: String,
    /// When it was authored; a rebase merge and a cherry-pick keep this.
    pub authored_at: String,
    pub parent_count: u64,
    /// The commits its cherry-pick trailers name.
    pub picked_from: Vec<String>,
    /// It says that it takes back another commit.
    pub reverts: bool,
}

/// One pull request as the host reports it now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangePullRequestFacts {
    pub number: u64,
    pub title: String,
    pub base_branch: String,
    pub head_branch: String,
    pub head_oid: String,
    pub additions: u64,
    pub deletions: u64,
    pub changed_files: u64,
    /// Oldest first; at most [`MAX_CHANGE_COMMITS`].
    pub commits: Vec<ChangeCommit>,
    pub all_commits_read: bool,
    /// The merge result and what is behind it on the base branch, newest
    /// first. Empty until the pull request merged.
    pub merged: Vec<ChangeCommit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ChangeDiffOf {
    PullRequest(u64),
    Commit(String),
}

/// `(headline, commits its trailers name, whether it reverts)`. A trailer
/// counts only on a line of its own, exactly as `git cherry-pick -x` writes
/// it with a full commit id.
pub fn change_commit_message(message: &str) -> (String, Vec<String>, bool) {
    let headline = message
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(200)
        .collect();
    let mut picked_from = Vec::new();
    let mut reverts = false;
    for line in message.lines().map(str::trim) {
        if let Some(oid) = line
            .strip_prefix(PICKED_PREFIX)
            .and_then(|rest| rest.strip_suffix(')'))
            .and_then(full_oid)
            && picked_from.len() < MAX_PICKED_FROM
            && !picked_from.contains(&oid)
        {
            picked_from.push(oid);
        }
        reverts |= line.starts_with("This reverts commit ");
    }
    (headline, picked_from, reverts)
}

fn full_oid(value: &str) -> Option<String> {
    (matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| value.to_ascii_lowercase())
}

impl GitHubClient {
    /// The facts of each of `numbers`, in request order. `None` for one the
    /// host does not know or describes incompletely.
    pub fn change_pull_request_facts(
        &self,
        repository: &GitHubRepository,
        numbers: &[u64],
        timeout: Duration,
    ) -> Result<Vec<Option<ChangePullRequestFacts>>, ProviderFailure> {
        let body = facts_body(repository, numbers)?;
        let (client, timeout) = self.acting_on(
            repository,
            AppAccess::PullRequestRead,
            timeout.min(Duration::from_secs(8)),
        )?;
        client.check_suppression()?;
        client.ensure_discovered(timeout)?;
        let outcome = client.run_graphql_for_owner(&repository.owner, timeout, body)?;
        if outcome.stdout_truncated || outcome.stderr_truncated {
            return Err(ProviderFailure::OutputLimit);
        }
        let parsed = parse_facts(numbers, &outcome.stdout);
        let result = match classify_termination(&outcome.termination, &outcome.stderr) {
            Ok(()) => parsed,
            // `gh` exits non-zero when one number is unknown, but still
            // prints the document.
            Err(failure) => parsed.map_err(|parsed| match parsed {
                ProviderFailure::MalformedResponse => failure,
                parsed => parsed,
            }),
        };
        if let Err(failure) = &result {
            client.record_suppression(*failure, None);
        }
        result
    }

    /// The unified diff of a pull request or a commit, or `None` when GitHub
    /// has none to send or it is too large to compare.
    pub fn change_diff(
        &self,
        repository: &GitHubRepository,
        of: &ChangeDiffOf,
        timeout: Duration,
    ) -> Result<Option<Vec<u8>>, ProviderFailure> {
        if !valid_slug(&repository.owner) || !valid_slug(&repository.name) {
            return Err(ProviderFailure::ProviderFailure);
        }
        let endpoint = match of {
            ChangeDiffOf::PullRequest(number) => {
                format!(
                    "repos/{}/{}/pulls/{number}",
                    repository.owner, repository.name
                )
            }
            ChangeDiffOf::Commit(oid) => {
                let oid = full_oid(oid).ok_or(ProviderFailure::ProviderFailure)?;
                format!(
                    "repos/{}/{}/commits/{oid}",
                    repository.owner, repository.name
                )
            }
        };
        let (client, timeout) = self.acting_on(
            repository,
            AppAccess::PullRequestRead,
            timeout.min(Duration::from_secs(8)),
        )?;
        client.check_suppression()?;
        client.ensure_discovered(timeout)?;
        let outcome = client
            .run_for_owner(&repository.owner, timeout, |request| {
                request.args([
                    "api",
                    "--hostname",
                    GITHUB_HOST,
                    "--method",
                    "GET",
                    "-H",
                    "Accept: application/vnd.github.diff",
                    endpoint.as_str(),
                ])
            })
            .inspect_err(|&failure| client.record_suppression(failure, None))?;
        if outcome.stdout_truncated {
            return Ok(None);
        }
        if let Err(failure) = classify_termination(&outcome.termination, &outcome.stderr) {
            let stderr = String::from_utf8_lossy(&outcome.stderr);
            // GitHub refuses a diff over its own limits with these.
            if stderr.contains("HTTP 406") || stderr.contains("HTTP 422") {
                return Ok(None);
            }
            client.record_suppression(failure, None);
            return Err(failure);
        }
        Ok(Some(outcome.stdout))
    }
}

fn facts_body(repository: &GitHubRepository, numbers: &[u64]) -> Result<Vec<u8>, ProviderFailure> {
    if !valid_slug(&repository.owner)
        || !valid_slug(&repository.name)
        || numbers.is_empty()
        || numbers.len() > MAX_CHANGE_FACTS_PULL_REQUESTS
        || numbers
            .iter()
            .any(|&number| number == 0 || number > i32::MAX as u64)
    {
        return Err(ProviderFailure::ProviderFailure);
    }
    let declarations = (0..numbers.len())
        .map(|index| format!(",$n{index}:Int!"))
        .collect::<String>();
    let aliases = (0..numbers.len())
        .map(|index| format!("n{index}:pullRequest(number:$n{index}){{...TermLoopChange}}"))
        .collect::<String>();
    let commit = "oid message authoredDate parents{totalCount}";
    let query = format!(
        "query TermLoopChangePullRequests($owner:String!,$name:String!{declarations}){{repository(owner:$owner,name:$name){{{aliases}}} rateLimit{{remaining resetAt}}}} fragment TermLoopChange on PullRequest{{number title baseRefName headRefName headRefOid additions deletions changedFiles commits(first:{MAX_CHANGE_COMMITS}){{totalCount nodes{{commit{{{commit}}}}}}} mergeCommit{{history(first:{MAX_CHANGE_COMMITS}){{nodes{{{commit}}}}}}}}}"
    );
    let mut variables = serde_json::Map::new();
    variables.insert("owner".into(), json!(repository.owner));
    variables.insert("name".into(), json!(repository.name));
    for (index, number) in numbers.iter().enumerate() {
        variables.insert(format!("n{index}"), json!(number));
    }
    serde_json::to_vec(&json!({ "query": query, "variables": variables }))
        .map_err(|_| ProviderFailure::ProviderFailure)
}

fn parse_facts(
    numbers: &[u64],
    bytes: &[u8],
) -> Result<Vec<Option<ChangePullRequestFacts>>, ProviderFailure> {
    let root: Value =
        serde_json::from_slice(bytes).map_err(|_| ProviderFailure::MalformedResponse)?;
    let data = root
        .get("data")
        .filter(|value| value.is_object())
        .ok_or(ProviderFailure::MalformedResponse)?;
    if data.pointer("/rateLimit/remaining").and_then(Value::as_u64) == Some(0) {
        return Err(ProviderFailure::RateLimited);
    }
    // Only "there is no such pull request" is an answer about one number;
    // anything else GitHub could not say fails the whole request.
    let errors = root.get("errors").and_then(Value::as_array).map(|errors| {
        Value::Array(
            errors
                .iter()
                .filter(|error| {
                    error.get("type").and_then(Value::as_str) != Some("NOT_FOUND")
                        || error.pointer("/path/1").is_none()
                })
                .cloned()
                .collect(),
        )
    });
    if let Some(failure) = classify_graphql_errors(errors.as_ref(), "repository") {
        return Err(failure);
    }
    let repository = data
        .get("repository")
        .filter(|value| value.is_object())
        .ok_or(ProviderFailure::ProviderFailure)?;
    Ok(numbers
        .iter()
        .enumerate()
        .map(|(index, &number)| {
            repository
                .get(format!("n{index}"))
                .and_then(normalize_facts)
                .filter(|facts| facts.number == number)
        })
        .collect())
}

fn normalize_facts(node: &Value) -> Option<ChangePullRequestFacts> {
    let text = |name: &str| node.get(name).and_then(Value::as_str);
    let count = |name: &str| node.get(name).and_then(Value::as_u64);
    let commits = node.pointer("/commits/nodes")?.as_array()?;
    let commits = commits
        .iter()
        .map(|node| normalize_commit(node.get("commit")?))
        .collect::<Option<Vec<_>>>()?;
    let merged = match node.pointer("/mergeCommit/history/nodes") {
        Some(nodes) => nodes
            .as_array()?
            .iter()
            .map(normalize_commit)
            .collect::<Option<Vec<_>>>()?,
        None => Vec::new(),
    };
    Some(ChangePullRequestFacts {
        number: count("number")?,
        title: text("title")?.to_owned(),
        base_branch: text("baseRefName")
            .filter(|branch| valid_tracked_base_branch(branch))?
            .to_owned(),
        head_branch: text("headRefName")?.to_owned(),
        head_oid: full_oid(text("headRefOid")?)?,
        additions: count("additions")?,
        deletions: count("deletions")?,
        changed_files: count("changedFiles")?,
        all_commits_read: node.pointer("/commits/totalCount")?.as_u64()? == commits.len() as u64,
        commits,
        merged,
    })
}

fn normalize_commit(node: &Value) -> Option<ChangeCommit> {
    let (headline, picked_from, reverts) = change_commit_message(node.get("message")?.as_str()?);
    Some(ChangeCommit {
        oid: full_oid(node.get("oid")?.as_str()?)?,
        headline,
        authored_at: node.get("authoredDate")?.as_str()?.to_owned(),
        parent_count: node.pointer("/parents/totalCount")?.as_u64()?,
        picked_from,
        reverts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    #[test]
    fn a_trailer_counts_only_as_git_writes_it() {
        let (headline, picked, reverts) = change_commit_message(&format!(
            "Fix login\n\nBecause.\n\n(cherry picked from commit {A})\n(cherry picked from commit {B})"
        ));
        assert_eq!(headline, "Fix login");
        assert_eq!(picked, [A, B]);
        assert!(!reverts);
        for not_one in [
            format!("Fix\n\nSee (cherry picked from commit {A}) for more"),
            "Fix\n\n(cherry picked from commit aaaaaaa)".to_owned(),
            format!("Fix\n\n(cherry picked from commit {A}..)"),
        ] {
            assert!(change_commit_message(&not_one).1.is_empty(), "{not_one}");
        }
        assert!(change_commit_message(&format!("Revert \"x\"\n\nThis reverts commit {A}.")).2);
    }

    #[test]
    fn facts_are_asked_with_variables_and_read_whole_or_not_at_all() {
        let repository = GitHubRepository {
            owner: "acme".into(),
            name: "widget".into(),
        };
        let body: Value =
            serde_json::from_slice(&facts_body(&repository, &[7, 12]).unwrap()).unwrap();
        assert_eq!(body["variables"]["n1"], 12);
        assert!(!body["query"].as_str().unwrap().contains("acme"));
        assert!(facts_body(&repository, &[]).is_err());
        assert!(facts_body(&repository, &[0]).is_err());

        let commit = |oid: &str| {
            json!({"oid": oid, "message": "Fix", "authoredDate": "2026-01-01T00:00:00Z",
                "parents": {"totalCount": 1}})
        };
        let node = json!({"number": 7, "title": "PAY-79 fix", "baseRefName": "development",
            "headRefName": "pay-79", "headRefOid": A, "additions": 1, "deletions": 0,
            "changedFiles": 1,
            "commits": {"totalCount": 2, "nodes": [{"commit": commit(A)}]},
            "mergeCommit": {"history": {"nodes": [commit(B)]}}});
        let answer = json!({
            "data": {"rateLimit": {"remaining": 9}, "repository": {"n0": node, "n1": null}},
            "errors": [{"type": "NOT_FOUND", "path": ["repository", "n1"], "message": "x"}],
        });
        let facts = parse_facts(&[7, 12], &serde_json::to_vec(&answer).unwrap()).unwrap();
        let first = facts[0].as_ref().unwrap();
        assert!(!first.all_commits_read);
        assert_eq!(first.merged[0].oid, B);
        assert!(facts[1].is_none());

        // Anything but "no such pull request" is a failure, never an answer.
        let mut failed = answer.clone();
        failed["errors"][0]["type"] = json!("SERVICE_UNAVAILABLE");
        assert!(parse_facts(&[7, 12], &serde_json::to_vec(&failed).unwrap()).is_err());
        let mut spent = answer;
        spent["data"]["rateLimit"]["remaining"] = json!(0);
        assert_eq!(
            parse_facts(&[7, 12], &serde_json::to_vec(&spent).unwrap()),
            Err(ProviderFailure::RateLimited)
        );
    }
}
