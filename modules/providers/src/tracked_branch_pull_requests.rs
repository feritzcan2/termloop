//! Open pull requests whose base branch is one of a few tracked branches.
//!
//! One GraphQL request asks the repository for each tracked base branch's open
//! pull requests (each branch is its own alias and variable, so a branch name
//! never becomes query text). Every pull request carries the facts a caller
//! needs to decide whether its author may start work: whether it comes from a
//! fork and the author's association with the repository. This module only
//! reports those facts; the decision belongs to the caller.

use super::repository_pull_requests::author_label;
use super::*;
use crate::github_app::AppAccess;

/// Most tracked base branches one request asks about.
pub const MAX_TRACKED_BASE_BRANCHES: usize = 10;
/// Most pull requests one listing returns across all tracked branches.
pub const MAX_TRACKED_BRANCH_PULL_REQUESTS: usize = 50;
const BRANCH_NAME_MAX_BYTES: usize = 255;

/// GitHub's `CommentAuthorAssociation` for a pull request's author.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PullRequestAuthorAssociation {
    Owner,
    Member,
    Collaborator,
    Contributor,
    FirstTimeContributor,
    FirstTimer,
    Mannequin,
    None,
    /// A value this build does not know; never treated as trusted.
    Unknown,
}

impl PullRequestAuthorAssociation {
    /// Whether the repository itself vouches for this account.
    pub fn is_trusted(self) -> bool {
        matches!(self, Self::Owner | Self::Member | Self::Collaborator)
    }

    pub(crate) fn parse(value: &str) -> Self {
        match value {
            "OWNER" => Self::Owner,
            "MEMBER" => Self::Member,
            "COLLABORATOR" => Self::Collaborator,
            "CONTRIBUTOR" => Self::Contributor,
            "FIRST_TIME_CONTRIBUTOR" => Self::FirstTimeContributor,
            "FIRST_TIMER" => Self::FirstTimer,
            "MANNEQUIN" => Self::Mannequin,
            "NONE" => Self::None,
            _ => Self::Unknown,
        }
    }
}

/// Who opened a pull request, and when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestOpener {
    pub login: String,
    pub bot: bool,
    pub opened_at_epoch_ms: Option<u64>,
}

impl PullRequestOpener {
    /// `None` when the account is gone or the answer does not name it.
    pub(crate) fn parse(node: &Value) -> Option<Self> {
        Some(Self {
            login: node
                .pointer("/author/login")
                .and_then(Value::as_str)
                .and_then(author_label)?,
            bot: node.pointer("/author/__typename").and_then(Value::as_str) == Some("Bot"),
            opened_at_epoch_ms: node
                .get("createdAt")
                .and_then(Value::as_str)
                .and_then(parse_rfc3339_epoch_ms),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackedBranchPullRequest {
    pub summary: PullRequestSummary,
    /// GitHub's `isCrossRepository`: the head branch lives in another
    /// repository (a fork).
    pub cross_repository: bool,
    pub author_association: PullRequestAuthorAssociation,
    pub opened_by: Option<PullRequestOpener>,
    /// The head commit, lowercase hex, when GitHub reported a valid one.
    pub head_oid: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackedBranchPullRequestList {
    pub pull_requests: Vec<TrackedBranchPullRequest>,
    /// More pull requests exist than were returned, or a returned one was
    /// incomplete and left out.
    pub truncated: bool,
}

impl GitHubClient {
    /// Lists the open pull requests of `repository` whose base branch is one
    /// of `base_branches`, newest update first.
    pub fn list_tracked_branch_pull_requests(
        &self,
        repository: &GitHubRepository,
        base_branches: &[String],
        timeout: Duration,
    ) -> Result<TrackedBranchPullRequestList, ProviderFailure> {
        let body = tracked_branch_body(repository, base_branches)?;
        let (client, timeout) = self.acting_on(
            repository,
            AppAccess::PullRequestList,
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
                classify_termination(&outcome.termination, &outcome.stderr)
                    .map_err(|failure| (failure, None))?;
                if outcome.stdout_truncated || outcome.stderr_truncated {
                    return Err((ProviderFailure::OutputLimit, None));
                }
                parse_tracked_branch_response(
                    repository,
                    base_branches.len(),
                    &outcome.stdout,
                    termloop_platform::current_epoch_ms(),
                )
            });
        if let Err((failure, retry_after)) = &result {
            client.record_suppression(*failure, *retry_after);
        }
        result.map_err(|(failure, _)| failure)
    }
}

pub fn valid_tracked_base_branch(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= BRANCH_NAME_MAX_BYTES
        && !value.starts_with('-')
        && !value.chars().any(|character| character.is_control())
}

fn tracked_branch_body(
    repository: &GitHubRepository,
    base_branches: &[String],
) -> Result<Vec<u8>, ProviderFailure> {
    if !valid_slug(&repository.owner)
        || !valid_slug(&repository.name)
        || base_branches.is_empty()
        || base_branches.len() > MAX_TRACKED_BASE_BRANCHES
        || !base_branches
            .iter()
            .all(|branch| valid_tracked_base_branch(branch))
    {
        return Err(ProviderFailure::ProviderFailure);
    }
    let first = MAX_TRACKED_BRANCH_PULL_REQUESTS;
    let declarations = (0..base_branches.len())
        .map(|index| format!(",$b{index}:String!"))
        .collect::<String>();
    let aliases = (0..base_branches.len())
        .map(|index| {
            format!(
                "b{index}:pullRequests(states:OPEN,baseRefName:$b{index},first:{first},orderBy:{{field:UPDATED_AT,direction:DESC}}){{pageInfo{{hasNextPage}} nodes{{...TermLoopTrackedPullRequest}}}}"
            )
        })
        .collect::<String>();
    let query = format!(
        "query TermLoopTrackedBranchPullRequests($owner:String!,$name:String!{declarations}){{repository(owner:$owner,name:$name){{{aliases}}} rateLimit{{remaining resetAt}}}} fragment TermLoopTrackedPullRequest on PullRequest{{number title state isDraft isCrossRepository authorAssociation baseRefName headRefName headRefOid headRepository{{nameWithOwner}} author{{__typename login}} mergeCommit{{oid}} createdAt updatedAt mergeable reviewDecision commits(last:1){{nodes{{commit{{statusCheckRollup{{state}}}}}}}}}}"
    );
    let mut variables = serde_json::Map::new();
    variables.insert("owner".into(), json!(repository.owner));
    variables.insert("name".into(), json!(repository.name));
    for (index, branch) in base_branches.iter().enumerate() {
        variables.insert(format!("b{index}"), json!(branch));
    }
    serde_json::to_vec(&json!({ "query": query, "variables": variables }))
        .map_err(|_| ProviderFailure::ProviderFailure)
}

fn parse_tracked_branch_response(
    repository: &GitHubRepository,
    branch_count: usize,
    bytes: &[u8],
    now: u64,
) -> Result<TrackedBranchPullRequestList, (ProviderFailure, Option<u64>)> {
    let malformed = (ProviderFailure::MalformedResponse, None);
    let root: Value = serde_json::from_slice(bytes).map_err(|_| malformed)?;
    let data = root
        .get("data")
        .filter(|value| value.is_object())
        .ok_or(malformed)?;
    if data.pointer("/rateLimit/remaining").and_then(Value::as_u64) == Some(0) {
        let retry_after = data
            .pointer("/rateLimit/resetAt")
            .and_then(Value::as_str)
            .and_then(parse_rfc3339_epoch_ms)
            .map(|reset| {
                now.saturating_add(reset.saturating_sub(now).clamp(60_000, 30 * 60 * 1_000))
            });
        return Err((ProviderFailure::RateLimited, retry_after));
    }
    if let Some(failure) = classify_graphql_errors(root.get("errors"), "repository") {
        return Err((failure, None));
    }
    let repository_node = data
        .get("repository")
        .filter(|value| value.is_object())
        .ok_or((ProviderFailure::ProviderFailure, None))?;
    let mut truncated = false;
    let mut pull_requests = Vec::<TrackedBranchPullRequest>::new();
    for index in 0..branch_count {
        let connection = repository_node.get(format!("b{index}")).ok_or(malformed)?;
        let nodes = connection
            .get("nodes")
            .and_then(Value::as_array)
            .ok_or(malformed)?;
        truncated |= connection
            .pointer("/pageInfo/hasNextPage")
            .and_then(Value::as_bool)
            .unwrap_or(true)
            || nodes.len() > MAX_TRACKED_BRANCH_PULL_REQUESTS;
        for node in nodes.iter().take(MAX_TRACKED_BRANCH_PULL_REQUESTS) {
            match normalize_tracked_node(repository, node) {
                Some(pull_request) => {
                    if !pull_requests
                        .iter()
                        .any(|known| known.summary.number == pull_request.summary.number)
                    {
                        pull_requests.push(pull_request);
                    }
                }
                None => truncated = true,
            }
        }
    }
    pull_requests.sort_by(|left, right| {
        right
            .summary
            .updated_at_epoch_ms
            .cmp(&left.summary.updated_at_epoch_ms)
            .then_with(|| right.summary.number.cmp(&left.summary.number))
    });
    if pull_requests.len() > MAX_TRACKED_BRANCH_PULL_REQUESTS {
        truncated = true;
        pull_requests.truncate(MAX_TRACKED_BRANCH_PULL_REQUESTS);
    }
    Ok(TrackedBranchPullRequestList {
        pull_requests,
        truncated,
    })
}

/// `None` when a fact the caller relies on is missing or malformed; such a
/// pull request is never guessed into a candidate.
fn normalize_tracked_node(
    repository: &GitHubRepository,
    node: &Value,
) -> Option<TrackedBranchPullRequest> {
    let head_branch = bounded_text(node.get("headRefName")?.as_str()?, BRANCH_NAME_MAX_BYTES);
    // A deleted head repository leaves no owner; it stays a listed pull
    // request with an empty head owner so the caller can reject it.
    let (head_owner, head_name) = match node.pointer("/headRepository/nameWithOwner") {
        Some(Value::String(value)) => value.split_once('/')?,
        Some(Value::Null) | None => ("", ""),
        Some(_) => return None,
    };
    let cross_repository = node.get("isCrossRepository")?.as_bool()?;
    let author_association =
        PullRequestAuthorAssociation::parse(node.get("authorAssociation")?.as_str()?);
    let summary =
        normalize_matching_summary(node, repository, &head_branch, head_owner, head_name)?;
    let head_oid = node
        .get("headRefOid")
        .and_then(Value::as_str)
        .filter(|oid| matches!(oid.len(), 40 | 64) && oid.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_ascii_lowercase);
    Some(TrackedBranchPullRequest {
        summary,
        cross_repository,
        author_association,
        opened_by: PullRequestOpener::parse(node),
        head_oid,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repository() -> GitHubRepository {
        GitHubRepository {
            owner: "acme".into(),
            name: "widget".into(),
        }
    }

    fn node(number: u64, base: &str, association: &str, head_repository: Value) -> Value {
        json!({
            "number": number,
            "title": format!("PR {number}"),
            "state": "OPEN",
            "isDraft": false,
            "isCrossRepository": head_repository != json!({ "nameWithOwner": "acme/widget" }),
            "authorAssociation": association,
            "baseRefName": base,
            "headRefName": format!("feature/{number}"),
            "headRefOid": "ABCDEF0123456789abcdef0123456789ABCDEF01",
            "headRepository": head_repository,
            "author": { "__typename": "User", "login": "octo-cat" },
            "createdAt": "2026-01-02T00:00:00Z",
            "mergeCommit": null,
            "updatedAt": format!("2026-10-2{}T10:00:00Z", number % 10),
            "mergeable": "MERGEABLE",
            "reviewDecision": "REVIEW_REQUIRED",
            "commits": { "nodes": [{ "commit": { "statusCheckRollup": { "state": "SUCCESS" } } }] }
        })
    }

    fn same_repository() -> Value {
        json!({ "nameWithOwner": "acme/widget" })
    }

    fn response(branches: Vec<(Vec<Value>, bool)>) -> Vec<u8> {
        let mut repository = serde_json::Map::new();
        for (index, (nodes, has_next_page)) in branches.into_iter().enumerate() {
            repository.insert(
                format!("b{index}"),
                json!({ "pageInfo": { "hasNextPage": has_next_page }, "nodes": nodes }),
            );
        }
        serde_json::to_vec(&json!({
            "data": {
                "repository": repository,
                "rateLimit": { "remaining": 4000, "resetAt": "2026-10-21T11:00:00Z" }
            }
        }))
        .unwrap()
    }

    #[test]
    fn body_passes_every_branch_and_the_repository_as_variables_only() {
        let body: Value = serde_json::from_slice(
            &tracked_branch_body(&repository(), &["main".into(), "release/2\"x".into()]).unwrap(),
        )
        .unwrap();
        let query = body["query"].as_str().unwrap();
        assert!(!query.contains("acme"));
        assert!(!query.contains("release"));
        assert!(query.contains("b0:pullRequests(states:OPEN,baseRefName:$b0"));
        assert!(query.contains("b1:pullRequests(states:OPEN,baseRefName:$b1"));
        assert!(query.contains("isCrossRepository authorAssociation"));
        assert_eq!(body["variables"]["owner"], "acme");
        assert_eq!(body["variables"]["b1"], "release/2\"x");
    }

    #[test]
    fn body_rejects_missing_too_many_or_unsafe_branches() {
        assert!(tracked_branch_body(&repository(), &[]).is_err());
        let many = (0..=MAX_TRACKED_BASE_BRANCHES)
            .map(|index| format!("b{index}"))
            .collect::<Vec<_>>();
        assert!(tracked_branch_body(&repository(), &many).is_err());
        assert!(tracked_branch_body(&repository(), &["bad\nname".into()]).is_err());
        assert!(tracked_branch_body(&repository(), &["--flag".into()]).is_err());
        let bad_repository = GitHubRepository {
            owner: "acme widget".into(),
            name: "x".into(),
        };
        assert!(tracked_branch_body(&bad_repository, &["main".into()]).is_err());
    }

    #[test]
    fn response_keeps_fork_and_association_facts_for_the_caller() {
        let list = parse_tracked_branch_response(
            &repository(),
            2,
            &response(vec![
                (
                    vec![
                        node(1, "main", "MEMBER", same_repository()),
                        node(
                            2,
                            "main",
                            "NONE",
                            json!({ "nameWithOwner": "stranger/widget" }),
                        ),
                    ],
                    false,
                ),
                (
                    vec![node(3, "develop", "SOMETHING_NEW", Value::Null)],
                    false,
                ),
            ]),
            0,
        )
        .unwrap();
        assert!(!list.truncated);
        let by_number = |number: u64| {
            list.pull_requests
                .iter()
                .find(|pull_request| pull_request.summary.number == number)
                .unwrap()
        };
        let member = by_number(1);
        assert!(!member.cross_repository);
        assert_eq!(
            member.author_association,
            PullRequestAuthorAssociation::Member
        );
        assert_eq!(member.summary.head_branch, "feature/1");
        assert_eq!(member.summary.base_branch, "main");
        assert_eq!(member.summary.url, "https://github.com/acme/widget/pull/1");
        assert_eq!(
            member.head_oid.as_deref(),
            Some("abcdef0123456789abcdef0123456789abcdef01")
        );
        assert_eq!(
            member.opened_by,
            Some(PullRequestOpener {
                login: "octo-cat".into(),
                bot: false,
                opened_at_epoch_ms: Some(1_767_312_000_000),
            })
        );
        let fork = by_number(2);
        assert!(fork.cross_repository);
        assert_eq!(fork.summary.head_repository_owner, "stranger");
        let deleted = by_number(3);
        assert_eq!(deleted.summary.head_repository_owner, "");
        assert_eq!(
            deleted.author_association,
            PullRequestAuthorAssociation::Unknown
        );
        // Newest update first.
        assert_eq!(list.pull_requests[0].summary.number, 3);
    }

    #[test]
    fn incomplete_nodes_and_more_pages_mark_truncation_without_guessing() {
        let mut missing_association = node(4, "main", "OWNER", same_repository());
        missing_association
            .as_object_mut()
            .unwrap()
            .remove("authorAssociation");
        let mut missing_fork_flag = node(5, "main", "OWNER", same_repository());
        missing_fork_flag["isCrossRepository"] = Value::Null;
        let list = parse_tracked_branch_response(
            &repository(),
            1,
            &response(vec![(vec![missing_association, missing_fork_flag], false)]),
            0,
        )
        .unwrap();
        assert!(list.truncated);
        assert!(list.pull_requests.is_empty());
        let list = parse_tracked_branch_response(
            &repository(),
            1,
            &response(vec![(
                vec![node(6, "main", "OWNER", same_repository())],
                true,
            )]),
            0,
        )
        .unwrap();
        assert!(list.truncated);
        assert_eq!(list.pull_requests.len(), 1);
    }

    #[test]
    fn missing_alias_rate_limit_and_errors_are_typed_failures() {
        assert_eq!(
            parse_tracked_branch_response(&repository(), 2, &response(vec![(vec![], false)]), 0)
                .unwrap_err()
                .0,
            ProviderFailure::MalformedResponse
        );
        let limited = serde_json::to_vec(&json!({
            "data": {
                "repository": null,
                "rateLimit": { "remaining": 0, "resetAt": "1970-01-01T00:00:01Z" }
            }
        }))
        .unwrap();
        assert_eq!(
            parse_tracked_branch_response(&repository(), 1, &limited, 1_000).unwrap_err(),
            (ProviderFailure::RateLimited, Some(61_000))
        );
        let forbidden = serde_json::to_vec(&json!({
            "data": { "repository": null },
            "errors": [{ "type": "FORBIDDEN", "path": ["repository"] }]
        }))
        .unwrap();
        assert_eq!(
            parse_tracked_branch_response(&repository(), 1, &forbidden, 0).unwrap_err(),
            (ProviderFailure::Unauthorized, None)
        );
        let missing = serde_json::to_vec(&json!({ "data": { "repository": null } })).unwrap();
        assert_eq!(
            parse_tracked_branch_response(&repository(), 1, &missing, 0).unwrap_err(),
            (ProviderFailure::ProviderFailure, None)
        );
    }

    #[test]
    fn an_opener_is_a_person_a_bot_or_not_known() {
        let bot = json!({"author": {"__typename": "Bot", "login": "octo-bot"}});
        assert_eq!(
            PullRequestOpener::parse(&bot),
            Some(PullRequestOpener {
                login: "octo-bot".into(),
                bot: true,
                opened_at_epoch_ms: None,
            })
        );
        // A deleted account.
        assert_eq!(PullRequestOpener::parse(&json!({"author": null})), None);
    }
}
