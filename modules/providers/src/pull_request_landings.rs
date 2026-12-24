//! What happened to pull requests after they left the open listing, and
//! whether one commit is contained in another.
//!
//! One GraphQL request asks, per tracked base branch, for its most recently
//! updated merged pull requests (bounded, no history walk) and, per pull
//! request number a caller follows, for that pull request's current state.
//! Branch names and numbers are variables, never query text. The caller
//! decides which merged pull requests matter; this module only normalizes
//! the facts.
//!
//! Containment of one commit in another is asked through GitHub's REST
//! compare endpoint, because GraphQL can only compare from a ref. Its path
//! carries only a validated owner, repository, and two full commit ids.

use super::tracked_branch_pull_requests::PullRequestOpener;
use super::*;
use crate::github_app::AppAccess;

/// Most merged pull requests one listing returns per tracked base branch.
pub const MAX_MERGED_PULL_REQUESTS_PER_BRANCH: usize = 20;
/// Most followed pull request numbers one request asks about.
pub const MAX_FOLLOWED_PULL_REQUESTS: usize = 20;

/// A merged pull request as the host reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedPullRequest {
    pub number: u64,
    pub base_branch: String,
    pub head_branch: String,
    /// GitHub's `isCrossRepository`: the head branch lives in a fork.
    pub cross_repository: bool,
    /// `owner/name` of the head repository; empty when it was deleted.
    pub head_repository: String,
    /// The merge result on the base branch: the merge commit, the squash
    /// commit, or the last rebased commit. Full lowercase hex.
    pub merge_commit_oid: String,
    /// The head commit at merge time. Full lowercase hex.
    pub head_oid: String,
    pub merged_at_epoch_ms: u64,
    pub opened_by: Option<PullRequestOpener>,
}

/// The current state of one followed pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FollowedPullRequestState {
    Open,
    Merged(MergedPullRequest),
    ClosedUnmerged,
    /// The host returned no such pull request, or one with an incomplete
    /// merge record; nothing is concluded from it.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackedBranchMerges {
    /// Merged pull requests into the tracked base branches.
    pub merged: Vec<MergedPullRequest>,
    /// One entry per followed number, in request order.
    pub followed: Vec<(u64, FollowedPullRequestState)>,
}

/// GitHub's answer to "how does `head` relate to `base`".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitComparison {
    /// `head` descends from `base`: `base` is contained in `head`.
    Ahead,
    Identical,
    /// `base` descends from `head`.
    Behind,
    Diverged,
}

impl CommitComparison {
    /// Whether `base` is contained in `head`.
    pub fn contains_base(self) -> bool {
        matches!(self, Self::Ahead | Self::Identical)
    }
}

impl GitHubClient {
    /// Recently merged pull requests into `base_branches` and the current
    /// state of each of `numbers`, in one request.
    pub fn list_tracked_branch_merges(
        &self,
        repository: &GitHubRepository,
        base_branches: &[String],
        numbers: &[u64],
        timeout: Duration,
    ) -> Result<TrackedBranchMerges, ProviderFailure> {
        let body = merges_body(repository, base_branches, numbers)?;
        let (client, timeout) = self.acting_on(
            repository,
            AppAccess::PullRequestRead,
            timeout.min(Duration::from_secs(8)),
        )?;
        client.check_suppression()?;
        let result = client
            .ensure_discovered(timeout)
            .map_err(|failure| (failure, None))
            .and_then(|()| {
                client
                    .run_graphql_for_owner(&repository.owner, timeout, body)
                    .map_err(|failure| (failure, None))
            })
            .and_then(|outcome| {
                if outcome.stdout_truncated || outcome.stderr_truncated {
                    return Err((ProviderFailure::OutputLimit, None));
                }
                let parse = || {
                    parse_merges_response(
                        base_branches.len(),
                        numbers,
                        &outcome.stdout,
                        termloop_platform::current_epoch_ms(),
                    )
                };
                match classify_termination(&outcome.termination, &outcome.stderr) {
                    Ok(()) => parse(),
                    // `gh` exits non-zero when any alias errors, such as a
                    // followed number GitHub no longer resolves, but still
                    // prints the document; only a whole-request error fails.
                    Err(failure) => match outcome.termination {
                        CommandTermination::Exited { .. } => {
                            parse().map_err(|(parsed, retry)| match parsed {
                                ProviderFailure::MalformedResponse => (failure, None),
                                _ => (parsed, retry),
                            })
                        }
                        _ => Err((failure, None)),
                    },
                }
            });
        if let Err((failure, retry_after)) = &result {
            client.record_suppression(*failure, *retry_after);
        }
        result.map_err(|(failure, _)| failure)
    }

    /// How `head` relates to `base` in `repository`. Any answer other than
    /// GitHub's four known statuses is a typed failure, never "not
    /// contained".
    pub fn compare_commits(
        &self,
        repository: &GitHubRepository,
        base: &str,
        head: &str,
        timeout: Duration,
    ) -> Result<CommitComparison, ProviderFailure> {
        let endpoint = compare_endpoint(repository, base, head)?;
        let (client, timeout) = self.acting_on(
            repository,
            AppAccess::CommitCompare,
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
                    endpoint.as_str(),
                    "-f",
                    "per_page=1",
                    "--jq",
                    ".status",
                ])
            })
            .inspect_err(|&failure| client.record_suppression(failure, None))?;
        if let Err(failure) = classify_termination(&outcome.termination, &outcome.stderr) {
            client.record_suppression(failure, None);
            return Err(failure);
        }
        if outcome.stdout_truncated || outcome.stderr_truncated {
            return Err(ProviderFailure::OutputLimit);
        }
        parse_comparison(&outcome.stdout)
    }
}

/// `repos/<owner>/<name>/compare/<base>...<head>`, only for a valid owner and
/// repository and two full lowercase commit ids.
fn compare_endpoint(
    repository: &GitHubRepository,
    base: &str,
    head: &str,
) -> Result<String, ProviderFailure> {
    let full_oid = |oid: &str| {
        matches!(oid.len(), 40 | 64)
            && oid
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    };
    if !valid_slug(&repository.owner)
        || !valid_slug(&repository.name)
        || !full_oid(base)
        || !full_oid(head)
    {
        return Err(ProviderFailure::ProviderFailure);
    }
    Ok(format!(
        "repos/{}/{}/compare/{base}...{head}",
        repository.owner, repository.name
    ))
}

fn parse_comparison(stdout: &[u8]) -> Result<CommitComparison, ProviderFailure> {
    match std::str::from_utf8(stdout)
        .map_err(|_| ProviderFailure::MalformedResponse)?
        .trim()
    {
        "ahead" => Ok(CommitComparison::Ahead),
        "identical" => Ok(CommitComparison::Identical),
        "behind" => Ok(CommitComparison::Behind),
        "diverged" => Ok(CommitComparison::Diverged),
        _ => Err(ProviderFailure::MalformedResponse),
    }
}

fn merges_body(
    repository: &GitHubRepository,
    base_branches: &[String],
    numbers: &[u64],
) -> Result<Vec<u8>, ProviderFailure> {
    if !valid_slug(&repository.owner)
        || !valid_slug(&repository.name)
        || base_branches.is_empty()
        || base_branches.len() > MAX_TRACKED_BASE_BRANCHES
        || !base_branches
            .iter()
            .all(|branch| valid_tracked_base_branch(branch))
        || numbers.len() > MAX_FOLLOWED_PULL_REQUESTS
        || numbers
            .iter()
            .any(|&number| number == 0 || number > i32::MAX as u64)
    {
        return Err(ProviderFailure::ProviderFailure);
    }
    let first = MAX_MERGED_PULL_REQUESTS_PER_BRANCH;
    let declarations = (0..base_branches.len())
        .map(|index| format!(",$b{index}:String!"))
        .chain((0..numbers.len()).map(|index| format!(",$n{index}:Int!")))
        .collect::<String>();
    let aliases = (0..base_branches.len())
        .map(|index| {
            format!(
                "m{index}:pullRequests(states:MERGED,baseRefName:$b{index},first:{first},orderBy:{{field:UPDATED_AT,direction:DESC}}){{nodes{{...TermLoopMergedPullRequest}}}}"
            )
        })
        .chain((0..numbers.len()).map(|index| {
            format!("n{index}:pullRequest(number:$n{index}){{...TermLoopMergedPullRequest}}")
        }))
        .collect::<String>();
    let query = format!(
        "query TermLoopTrackedBranchMerges($owner:String!,$name:String!{declarations}){{repository(owner:$owner,name:$name){{{aliases}}} rateLimit{{remaining resetAt}}}} fragment TermLoopMergedPullRequest on PullRequest{{number state merged isCrossRepository baseRefName headRefName headRefOid headRepository{{nameWithOwner}} mergeCommit{{oid}} mergedAt createdAt author{{__typename login}}}}"
    );
    let mut variables = serde_json::Map::new();
    variables.insert("owner".into(), json!(repository.owner));
    variables.insert("name".into(), json!(repository.name));
    for (index, branch) in base_branches.iter().enumerate() {
        variables.insert(format!("b{index}"), json!(branch));
    }
    for (index, number) in numbers.iter().enumerate() {
        variables.insert(format!("n{index}"), json!(number));
    }
    serde_json::to_vec(&json!({ "query": query, "variables": variables }))
        .map_err(|_| ProviderFailure::ProviderFailure)
}

fn parse_merges_response(
    branch_count: usize,
    numbers: &[u64],
    bytes: &[u8],
    now: u64,
) -> Result<TrackedBranchMerges, (ProviderFailure, Option<u64>)> {
    let malformed = (ProviderFailure::MalformedResponse, None);
    let root: Value = serde_json::from_slice(bytes).map_err(|_| malformed)?;
    let data = root
        .get("data")
        .filter(|value| value.is_object())
        .ok_or(malformed)?;
    if let Some(retry_after) = spent_rate_limit(data, now) {
        return Err((ProviderFailure::RateLimited, retry_after));
    }
    // An error on one followed number leaves that number unknown; any other
    // error fails the whole answer.
    let whole_request_errors = root.get("errors").and_then(Value::as_array).map(|errors| {
        Value::Array(
            errors
                .iter()
                .filter(|error| {
                    error
                        .pointer("/path/1")
                        .and_then(Value::as_str)
                        .is_none_or(|alias| !alias.starts_with('n'))
                })
                .cloned()
                .collect(),
        )
    });
    if let Some(failure) = classify_graphql_errors(whole_request_errors.as_ref(), "repository") {
        return Err((failure, None));
    }
    let repository = data
        .get("repository")
        .filter(|value| value.is_object())
        .ok_or((ProviderFailure::ProviderFailure, None))?;
    let mut merged = Vec::new();
    for index in 0..branch_count {
        let nodes = repository
            .pointer(&format!("/m{index}/nodes"))
            .and_then(Value::as_array)
            .ok_or(malformed)?;
        for node in nodes.iter().take(MAX_MERGED_PULL_REQUESTS_PER_BRANCH) {
            if let Some(pull_request) = normalize_merged(node)
                && !merged
                    .iter()
                    .any(|known: &MergedPullRequest| known.number == pull_request.number)
            {
                merged.push(pull_request);
            }
        }
    }
    let followed = numbers
        .iter()
        .enumerate()
        .map(|(index, &number)| {
            let state = match repository.get(format!("n{index}")) {
                Some(node) if node.get("number").and_then(Value::as_u64) == Some(number) => {
                    followed_state(node)
                }
                _ => FollowedPullRequestState::Unknown,
            };
            (number, state)
        })
        .collect();
    Ok(TrackedBranchMerges { merged, followed })
}

/// `Some` when no request is left, with when to ask again if GitHub said so.
pub(crate) fn spent_rate_limit(data: &Value, now: u64) -> Option<Option<u64>> {
    (data.pointer("/rateLimit/remaining").and_then(Value::as_u64) == Some(0)).then(|| {
        data.pointer("/rateLimit/resetAt")
            .and_then(Value::as_str)
            .and_then(parse_rfc3339_epoch_ms)
            .map(|reset| {
                now.saturating_add(reset.saturating_sub(now).clamp(60_000, 30 * 60 * 1_000))
            })
    })
}

fn followed_state(node: &Value) -> FollowedPullRequestState {
    match (
        node.get("state").and_then(Value::as_str),
        node.get("merged").and_then(Value::as_bool),
    ) {
        (Some("OPEN"), _) => FollowedPullRequestState::Open,
        (Some("MERGED"), _) | (_, Some(true)) => normalize_merged(node).map_or(
            FollowedPullRequestState::Unknown,
            FollowedPullRequestState::Merged,
        ),
        (Some("CLOSED"), Some(false)) => FollowedPullRequestState::ClosedUnmerged,
        _ => FollowedPullRequestState::Unknown,
    }
}

/// `None` unless every fact a landing relies on is present and well formed.
pub(crate) fn normalize_merged(node: &Value) -> Option<MergedPullRequest> {
    if node.get("merged").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let oid = |value: Option<&Value>| {
        value
            .and_then(Value::as_str)
            .filter(|oid| {
                matches!(oid.len(), 40 | 64) && oid.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
            .map(str::to_ascii_lowercase)
    };
    let branch = |value: Option<&Value>| {
        value
            .and_then(Value::as_str)
            .filter(|branch| valid_tracked_base_branch(branch))
            .map(str::to_owned)
    };
    let head_repository = match node.pointer("/headRepository/nameWithOwner") {
        Some(Value::String(value)) => parse_name_with_owner(value)
            .map(|repository| format!("{}/{}", repository.owner, repository.name))?,
        Some(Value::Null) | None => String::new(),
        Some(_) => return None,
    };
    Some(MergedPullRequest {
        number: node.get("number")?.as_u64().filter(|number| *number > 0)?,
        base_branch: branch(node.get("baseRefName"))?,
        head_branch: branch(node.get("headRefName"))?,
        cross_repository: node.get("isCrossRepository")?.as_bool()?,
        head_repository,
        merge_commit_oid: oid(node.pointer("/mergeCommit/oid"))?,
        head_oid: oid(node.get("headRefOid"))?,
        merged_at_epoch_ms: parse_rfc3339_epoch_ms(node.get("mergedAt")?.as_str()?)?,
        opened_by: PullRequestOpener::parse(node),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MERGE: &str = "1111111111111111111111111111111111111111";
    const HEAD: &str = "2222222222222222222222222222222222222222";

    fn repository() -> GitHubRepository {
        GitHubRepository {
            owner: "acme".into(),
            name: "widget".into(),
        }
    }

    fn merged_node(number: u64, base: &str, head: &str) -> Value {
        json!({
            "number": number,
            "state": "MERGED",
            "merged": true,
            "isCrossRepository": false,
            "baseRefName": base,
            "headRefName": head,
            "headRefOid": HEAD.to_uppercase(),
            "headRepository": { "nameWithOwner": "acme/widget" },
            "mergeCommit": { "oid": MERGE },
            "mergedAt": "2026-12-01T10:00:00Z"
        })
    }

    #[test]
    fn body_passes_branches_and_numbers_as_variables_only() {
        let body: Value = serde_json::from_slice(
            &merges_body(&repository(), &["development".into()], &[17, 18]).unwrap(),
        )
        .unwrap();
        let query = body["query"].as_str().unwrap();
        assert!(!query.contains("development"));
        assert!(!query.contains("acme"));
        assert!(!query.contains("17"));
        assert!(query.contains("m0:pullRequests(states:MERGED,baseRefName:$b0,first:20"));
        assert!(query.contains("n1:pullRequest(number:$n1)"));
        assert_eq!(body["variables"]["b0"], "development");
        assert_eq!(body["variables"]["n1"], 18);
        assert!(merges_body(&repository(), &[], &[]).is_err());
        assert!(merges_body(&repository(), &["main".into()], &[0]).is_err());
        let many = vec![1; MAX_FOLLOWED_PULL_REQUESTS + 1];
        assert!(merges_body(&repository(), &["main".into()], &many).is_err());
    }

    #[test]
    fn compare_path_takes_only_a_valid_repository_and_full_commits() {
        assert_eq!(
            compare_endpoint(&repository(), MERGE, HEAD).unwrap(),
            format!("repos/acme/widget/compare/{MERGE}...{HEAD}")
        );
        for (base, head) in [
            (&MERGE[..39], HEAD),
            (MERGE, "main"),
            (&"A".repeat(40)[..], HEAD),
            (MERGE, "../../evil"),
        ] {
            assert!(compare_endpoint(&repository(), base, head).is_err());
        }
        let bad = GitHubRepository {
            owner: "acme/x".into(),
            name: "widget".into(),
        };
        assert!(compare_endpoint(&bad, MERGE, HEAD).is_err());
    }

    #[test]
    fn comparison_maps_only_the_four_known_statuses() {
        assert_eq!(parse_comparison(b"ahead\n"), Ok(CommitComparison::Ahead));
        assert_eq!(
            parse_comparison(b"identical"),
            Ok(CommitComparison::Identical)
        );
        assert_eq!(parse_comparison(b"behind\n"), Ok(CommitComparison::Behind));
        assert_eq!(
            parse_comparison(b"diverged"),
            Ok(CommitComparison::Diverged)
        );
        assert!(CommitComparison::Ahead.contains_base());
        assert!(CommitComparison::Identical.contains_base());
        assert!(!CommitComparison::Behind.contains_base());
        assert!(!CommitComparison::Diverged.contains_base());
        for unknown in [&b""[..], b"null", b"AHEAD-ish", b"\xff"] {
            assert_eq!(
                parse_comparison(unknown),
                Err(ProviderFailure::MalformedResponse)
            );
        }
    }

    #[test]
    fn response_normalizes_merges_and_followed_states() {
        let mut incomplete = merged_node(5, "development", "feature/5");
        incomplete["mergeCommit"] = Value::Null;
        let bytes = serde_json::to_vec(&json!({
            "data": {
                "repository": {
                    "m0": { "nodes": [merged_node(3, "master", "development"), incomplete] },
                    "n0": merged_node(7, "development", "feature/7"),
                    "n1": { "number": 8, "state": "CLOSED", "merged": false },
                    "n2": { "number": 9, "state": "OPEN", "merged": false },
                    "n3": null
                },
                "rateLimit": { "remaining": 10, "resetAt": "2026-12-01T11:00:00Z" }
            },
            "errors": [{ "type": "NOT_FOUND", "path": ["repository", "n3"] }]
        }))
        .unwrap();
        let merges = parse_merges_response(1, &[7, 8, 9, 10], &bytes, 0).unwrap();
        assert_eq!(merges.merged.len(), 1);
        let carrier = &merges.merged[0];
        assert_eq!(carrier.number, 3);
        assert_eq!(carrier.head_branch, "development");
        assert_eq!(carrier.head_oid, HEAD);
        assert_eq!(carrier.merge_commit_oid, MERGE);
        assert_eq!(carrier.head_repository, "acme/widget");
        assert!(matches!(
            &merges.followed[0],
            (7, FollowedPullRequestState::Merged(pull_request)) if pull_request.base_branch == "development"
        ));
        assert_eq!(
            merges.followed[1..],
            [
                (8, FollowedPullRequestState::ClosedUnmerged),
                (9, FollowedPullRequestState::Open),
                (10, FollowedPullRequestState::Unknown),
            ]
        );
    }

    #[test]
    fn rate_limit_errors_and_missing_aliases_are_typed_failures() {
        let limited = serde_json::to_vec(&json!({
            "data": {
                "repository": null,
                "rateLimit": { "remaining": 0, "resetAt": "1970-01-01T00:00:01Z" }
            }
        }))
        .unwrap();
        assert_eq!(
            parse_merges_response(1, &[], &limited, 1_000).unwrap_err(),
            (ProviderFailure::RateLimited, Some(61_000))
        );
        let missing_alias = serde_json::to_vec(&json!({ "data": { "repository": {} } })).unwrap();
        let forbidden = serde_json::to_vec(&json!({
            "data": { "repository": null },
            "errors": [{ "type": "FORBIDDEN", "path": ["repository"] }]
        }))
        .unwrap();
        assert_eq!(
            parse_merges_response(1, &[], &forbidden, 0).unwrap_err(),
            (ProviderFailure::Unauthorized, None)
        );
        assert_eq!(
            parse_merges_response(1, &[], &missing_alias, 0)
                .unwrap_err()
                .0,
            ProviderFailure::MalformedResponse
        );
    }
}
