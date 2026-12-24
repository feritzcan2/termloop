//! Where branches stand now: the newest commit of each and its commit time,
//! in one GraphQL request. Branch names are variables, never query text.

use super::*;
use crate::github_app::AppAccess;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchHead {
    pub branch: String,
    /// Full lowercase hex.
    pub oid: String,
    pub committed_at_epoch_ms: u64,
}

impl GitHubClient {
    /// The heads of `branches`, in their order. One that does not exist is
    /// left out.
    pub fn branch_heads(
        &self,
        repository: &GitHubRepository,
        branches: &[String],
        timeout: Duration,
    ) -> Result<Vec<BranchHead>, ProviderFailure> {
        let body = heads_body(repository, branches)?;
        let (client, timeout) = self.acting_on(
            repository,
            AppAccess::CommitCompare,
            timeout.min(Duration::from_secs(8)),
        )?;
        client.check_suppression()?;
        let result = client
            .ensure_discovered(timeout)
            .and_then(|()| client.run_graphql_for_owner(&repository.owner, timeout, body))
            .map_err(|failure| (failure, None))
            .and_then(|outcome| {
                if outcome.stdout_truncated || outcome.stderr_truncated {
                    return Err((ProviderFailure::OutputLimit, None));
                }
                classify_termination(&outcome.termination, &outcome.stderr)
                    .map_err(|failure| (failure, None))?;
                parse_heads(
                    branches,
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

fn heads_body(
    repository: &GitHubRepository,
    branches: &[String],
) -> Result<Vec<u8>, ProviderFailure> {
    if !valid_slug(&repository.owner)
        || !valid_slug(&repository.name)
        || branches.is_empty()
        || branches.len() > MAX_TRACKED_BASE_BRANCHES
        || !branches
            .iter()
            .all(|branch| valid_tracked_base_branch(branch))
    {
        return Err(ProviderFailure::ProviderFailure);
    }
    let declarations = (0..branches.len())
        .map(|index| format!(",$b{index}:String!"))
        .collect::<String>();
    let aliases = (0..branches.len())
        .map(|index| {
            format!(
                "h{index}:ref(qualifiedName:$b{index}){{target{{... on Commit{{oid committedDate}}}}}}"
            )
        })
        .collect::<String>();
    let query = format!(
        "query TermLoopBranchHeads($owner:String!,$name:String!{declarations}){{repository(owner:$owner,name:$name){{{aliases}}} rateLimit{{remaining resetAt}}}}"
    );
    let mut variables = serde_json::Map::new();
    variables.insert("owner".into(), json!(repository.owner));
    variables.insert("name".into(), json!(repository.name));
    for (index, branch) in branches.iter().enumerate() {
        variables.insert(format!("b{index}"), json!(format!("refs/heads/{branch}")));
    }
    serde_json::to_vec(&json!({ "query": query, "variables": variables }))
        .map_err(|_| ProviderFailure::ProviderFailure)
}

fn parse_heads(
    branches: &[String],
    bytes: &[u8],
    now: u64,
) -> Result<Vec<BranchHead>, (ProviderFailure, Option<u64>)> {
    let malformed = (ProviderFailure::MalformedResponse, None);
    let root: Value = serde_json::from_slice(bytes).map_err(|_| malformed)?;
    let data = root
        .get("data")
        .filter(|value| value.is_object())
        .ok_or(malformed)?;
    if let Some(retry_after) = pull_request_landings::spent_rate_limit(data, now) {
        return Err((ProviderFailure::RateLimited, retry_after));
    }
    if let Some(failure) = classify_graphql_errors(root.get("errors"), "repository") {
        return Err((failure, None));
    }
    let repository = data
        .get("repository")
        .filter(|value| value.is_object())
        .ok_or((ProviderFailure::ProviderFailure, None))?;
    let mut heads = Vec::new();
    for (index, branch) in branches.iter().enumerate() {
        let head = repository.get(format!("h{index}")).ok_or(malformed)?;
        if head.is_null() {
            continue;
        }
        let oid = head
            .pointer("/target/oid")
            .and_then(Value::as_str)
            .filter(|oid| {
                matches!(oid.len(), 40 | 64) && oid.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
            .ok_or(malformed)?;
        let committed_at_epoch_ms = head
            .pointer("/target/committedDate")
            .and_then(Value::as_str)
            .and_then(parse_rfc3339_epoch_ms)
            .ok_or(malformed)?;
        heads.push(BranchHead {
            branch: branch.clone(),
            oid: oid.to_ascii_lowercase(),
            committed_at_epoch_ms,
        });
    }
    Ok(heads)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "2222222222222222222222222222222222222222";

    fn answer(repository: Value, remaining: u64) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "data": {
                "repository": repository,
                "rateLimit": { "remaining": remaining, "resetAt": "1970-01-01T00:00:01Z" }
            }
        }))
        .unwrap()
    }

    #[test]
    fn body_passes_branches_as_variables_only() {
        let repository = GitHubRepository {
            owner: "acme".into(),
            name: "widget".into(),
        };
        let body: Value =
            serde_json::from_slice(&heads_body(&repository, &["release/live".into()]).unwrap())
                .unwrap();
        assert!(!body["query"].as_str().unwrap().contains("live"));
        assert_eq!(body["variables"]["b0"], "refs/heads/release/live");
        assert!(heads_body(&repository, &[]).is_err());
        assert!(heads_body(&repository, &["-x".into()]).is_err());
    }

    #[test]
    fn heads_are_read_in_order_and_a_missing_branch_is_left_out() {
        let branches = ["main".to_owned(), "gone".to_owned()];
        let head = json!({"target": {"oid": HEAD, "committedDate": "1970-01-01T00:00:05Z"}});
        assert_eq!(
            parse_heads(&branches, &answer(json!({"h0": head, "h1": null}), 9), 0).unwrap(),
            [BranchHead {
                branch: "main".into(),
                oid: HEAD.into(),
                committed_at_epoch_ms: 5_000,
            }]
        );
        for wrong in [
            json!({"h0": head}),
            json!({"h0": {"target": {}}, "h1": null}),
        ] {
            assert_eq!(
                parse_heads(&branches, &answer(wrong, 9), 0),
                Err((ProviderFailure::MalformedResponse, None))
            );
        }
        assert_eq!(
            parse_heads(&branches, &answer(Value::Null, 0), 1_000),
            Err((ProviderFailure::RateLimited, Some(61_000)))
        );
    }
}
